/**
 * Message Router
 *
 * Central routing layer — the new entry point replacing direct
 * orchestrator.handleMessage() calls from channel adapters.
 *
 * Classification order:
 *   1. Command (prefix match) → CommandHandler
 *   2. Task request (default)  → TaskManager.submit()
 */

import type { IncomingMessage } from "../channels/channel-messages.interface.js";
import { sendChannelNotice, type IChannelSender } from "../channels/channel-core.interface.js";
import type { TaskManager } from "./task-manager.js";
import { getTaskConversationKey } from "./types.js";
import { continuationFor } from "./pending-question.js";
import { CommandHandler } from "./command-handler.js";
import { detectCommand } from "./command-detector.js";
import { noteWaitingPerson } from "../agents/orchestrator-write-gate.js";
import { buildBatchedPrompt, buildBurstOrQueueNotice } from "./message-bursting.js";
import { getLogger } from "../utils/logger.js";

const QUEUE_NOTICE_COOLDOWN_MS = 15_000;
/**
 * Upper bound on tracked per-conversation queue-notice cooldowns. Without a cap
 * the map grew once per distinct conversation forever. Mirrors the bounded-Map
 * + oldest-drop idiom used for MAX_SESSIONS in orchestrator-session-manager.
 */
const MAX_QUEUE_NOTICE_COOLDOWNS = 500;

export interface MessageRouterOptions {
  readonly burstWindowMs: number;
  readonly maxBurstMessages: number;
  /**
   * Shared metrics collector.
   *
   * Every channel message reaches the agent through this router, so this is
   * the one place that sees them all. `Orchestrator.handleMessage` also records
   * a message, but the primary channel → task → agent-runner path never calls
   * it (it goes through `selectAgentRunner`), so the message counter — and the
   * Grafana panel reading it — sat at zero for real traffic.
   */
  readonly metrics?: import("../dashboard/metrics.js").MetricsCollector;
}

interface PendingTaskBatch {
  /** The conversation this burst belongs to (what active-task checks compare against). */
  readonly conversationKey: string;
  /** The map key: conversation + sender — one burst per sender (audit 12F4 / D61). */
  readonly batchKey: string;
  readonly userId: string;
  chatId: string;
  channelType: string;
  readonly messages: IncomingMessage[];
  timer: ReturnType<typeof setTimeout> | null;
}

export class MessageRouter {
  private notifiedChats: Set<string> | null = new Set<string>();
  private startupNoticeMarkdown?: string;
  private readonly pendingTaskBatches = new Map<string, PendingTaskBatch>();
  private readonly queueNoticeCooldowns = new Map<string, number>();
  private readonly burstWindowMs: number;
  private readonly maxBurstMessages: number;
  private readonly metrics?: MessageRouterOptions["metrics"];
  private startupNoticeTimer: ReturnType<typeof setTimeout> | null = null;
  private campaignManager?: import("../campaign/campaign-manager.js").CampaignManager;

  /** Late-set: the campaign layer is constructed after the router's deps. */
  setCampaignManager(manager: import("../campaign/campaign-manager.js").CampaignManager): void {
    this.campaignManager = manager;
  }

  dispose(): void {
    // Cancel the one-shot startup-notice reset timer so it can't keep `this`
    // (and its Maps) alive — or keep the Node event loop running — on a fast
    // shutdown that happens within the 60s window.
    if (this.startupNoticeTimer) {
      clearTimeout(this.startupNoticeTimer);
      this.startupNoticeTimer = null;
    }

    for (const [, batch] of this.pendingTaskBatches) {
      if (batch.timer) {
        clearTimeout(batch.timer);
      }
    }
    // Buffered (un-flushed) burst messages are intentionally DROPPED on dispose
    // rather than flushed. Flushing here would call taskManager.submit() during
    // shutdown — after the task pipeline / channel may already be torn down — so
    // the result could never be delivered and could throw mid-teardown. Dropping
    // is the lower-risk choice: dispose() only runs on shutdown, and any task
    // not yet flushed has not been acknowledged to the user.
    this.pendingTaskBatches.clear();
    this.queueNoticeCooldowns.clear();
  }

  constructor(
    private readonly taskManager: TaskManager,
    private readonly commandHandler: CommandHandler,
    private readonly channel: IChannelSender | undefined,
    startupNotices: string[] | undefined,
    options: MessageRouterOptions,
  ) {
    const notices = [...new Set((startupNotices ?? []).map((notice) => notice.trim()).filter(Boolean))];
    if (notices.length > 0) {
      this.startupNoticeMarkdown = [
        "*System Status*",
        "",
        ...notices.map((notice) => `- ${notice}`),
      ].join("\n");
    }

    this.burstWindowMs = options.burstWindowMs;
    this.maxBurstMessages = options.maxBurstMessages;
    this.metrics = options.metrics;

    // Auto-clear startup notice state after 60s — no need to track chats forever.
    // Store the handle so dispose() can cancel it; unref() so this one-shot timer
    // never keeps the Node process alive on its own.
    this.startupNoticeTimer = setTimeout(() => {
      this.notifiedChats = null;
      this.startupNoticeMarkdown = undefined;
      this.startupNoticeTimer = null;
    }, 60_000);
    this.startupNoticeTimer.unref?.();
  }

  /**
   * Route an incoming message to the appropriate handler.
   * This bypasses the session lock for commands so /status works during long tasks.
   */
  /**
   * The part of routing every inbound path must run BEFORE doing its own
   * thing: slash commands and campaign intake ("kampanya devam", a shared
   * GDD, the approval reply). Returns true when the message was consumed.
   *
   * Measured 2026-09-02 19:23: with MULTI_AGENT_ENABLED the CLI channel is
   * wired to the multi-agent handler in bootstrap.ts, which never called
   * route() — "kampanya devam" became an ordinary LLM task and the failed
   * campaign stayed parked. Every manual revive in the log had been a
   * self-revival; the command had never worked in that mode.
   */
  async preRoute(msg: IncomingMessage): Promise<boolean> {
    const text = msg.text ?? "";
    if (!text.trim()) return false;
    this.campaignManager?.followRequester(msg);
    const classification = detectCommand(text);
    if (classification.type === "command") {
      await this.route(msg);
      return true;
    }
    if (this.campaignManager) {
      try {
        if (await this.campaignManager.tryHandleIncoming(msg)) return true;
      } catch (err) {
        getLogger().warn("Campaign intake failed in preRoute; falling through", {
          chatId: msg.chatId,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    }
    // The multi-agent handler runs only this front, so "devam et" or "retry"
    // after a budget or provider stop was never probed there and became a
    // new ordinary task instead of resuming the checkpoint.
    return this.tryImplicitRecovery(msg);
  }

  async route(msg: IncomingMessage): Promise<void> {
    const logger = getLogger();
    const { chatId, text } = msg;

    if (!text.trim()) return;

    await this.sendStartupNotice(chatId);
    this.campaignManager?.followRequester(msg);

    const classification = detectCommand(text);

    if (classification.type === "command") {
      await this.flushPendingChat(getTaskConversationKey(chatId, msg.channelType, msg.conversationId));
      logger.debug("Message classified as command", {
        chatId,
        command: classification.command,
        args: classification.args,
      });

      await this.commandHandler.handle(chatId, classification.command, classification.args, msg.userId, msg.channelType);
      return;
    }

    // Campaign layer: GDD/idea intake and the approval gate. Runs before
    // implicit recovery and task submission — a campaign reply ("evet") or a
    // freshly shared GDD must never become an ordinary task.
    if (this.campaignManager) {
      try {
        if (await this.campaignManager.tryHandleIncoming(msg)) {
          await this.flushPendingChat(getTaskConversationKey(chatId, msg.channelType, msg.conversationId));
          return;
        }
      } catch (err) {
        // Intake must never break normal routing — log and fall through.
        logger.warn("Campaign intake failed; falling back to task submission", {
          chatId,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    }

    // Implicit recovery intent detection — only fires when there is a pending
    // checkpoint for this chat AND the user's message expresses a high-
    // confidence retry/resume/budget-update intent. Conservative on purpose:
    // a false positive here would route the user's actual request into a
    // stale checkpoint resume. The parser + checkpoint guard inside
    // `tryHandleImplicitRecovery` keep the trigger rate very low.
    //
    // Ordering note: flushPendingChat runs AFTER implicit recovery resolves
    // (inside the `handled` branch only) — flushing eagerly before the probe
    // would break the burst-batching invariant for normal task messages,
    // which is covered by the "batches consecutive follow-ups" tests.
    // Race with the resumed PAOR loop is already bounded by the per-session
    // lock in SessionManager and by `resumeInFlight` in Orchestrator.
    if (await this.tryImplicitRecovery(msg)) {
      await this.flushPendingChat(getTaskConversationKey(chatId, msg.channelType, msg.conversationId));
      return;
    }

    this.bufferTaskSubmission(msg);
  }

  /** The implicit-recovery probe; true when it consumed the message. */
  private async tryImplicitRecovery(msg: IncomingMessage): Promise<boolean> {
    // An attachment is content of its own: consuming the message would drop it.
    if (msg.attachments?.length) return false;
    const logger = getLogger();
    try {
      const handled = await this.commandHandler.tryHandleImplicitRecovery(
        msg.chatId,
        msg.text,
        msg.userId,
        msg.channelType,
      );
      if (handled) {
        logger.info("Message classified as implicit recovery intent", { chatId: msg.chatId });
      }
      return handled;
    } catch (err) {
      // Never let implicit recovery break normal routing — log and fall through.
      logger.warn("Implicit recovery probe failed; falling back to task submission", {
        chatId: msg.chatId,
        error: err instanceof Error ? err.message : String(err),
      });
      return false;
    }
  }

  private async sendStartupNotice(chatId: string): Promise<void> {
    if (!this.channel || !this.startupNoticeMarkdown || !this.notifiedChats || this.notifiedChats.has(chatId)) {
      return;
    }

    this.notifiedChats.add(chatId);

    try {
      await this.channel.sendMarkdown(chatId, this.startupNoticeMarkdown);
    } catch (error) {
      getLogger().warn("Failed to send startup capability notice", {
        chatId,
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  private bufferTaskSubmission(msg: IncomingMessage): void {
    const conversationKey = getTaskConversationKey(msg.chatId, msg.channelType, msg.conversationId);
    // ONE BURST PER SENDER. Two people typing in one room inside the burst
    // window were merged into one task attributed to whoever spoke last —
    // and requester-bound approvals then bound to that person (audit 12F4 /
    // D61, 2026-09-13). Serialization orders their work; it does not make
    // it one request.
    const batchKey = `${conversationKey}\u0000${msg.userId}`;
    const existing = this.pendingTaskBatches.get(batchKey);
    if (existing) {
      existing.chatId = msg.chatId;
      existing.channelType = msg.channelType;
      existing.messages.push(msg);
      if (existing.messages.length >= this.maxBurstMessages) {
        void this.flushPendingChat(batchKey);
        return;
      }
      this.scheduleFlush(existing);
      return;
    }

    const batch: PendingTaskBatch = {
      conversationKey,
      batchKey,
      userId: msg.userId,
      chatId: msg.chatId,
      channelType: msg.channelType,
      messages: [msg],
      timer: null,
    };
    this.pendingTaskBatches.set(batchKey, batch);
    this.scheduleFlush(batch);
  }

  private scheduleFlush(batch: PendingTaskBatch): void {
    if (batch.timer) {
      clearTimeout(batch.timer);
    }
    batch.timer = setTimeout(() => {
      void this.flushPendingChat(batch.batchKey);
    }, this.burstWindowMs);
  }

  /**
   * Flush one batch by its key, or — given a conversation key — every
   * sender's batch in that conversation (the command path and the
   * queued-behind-a-task path address the conversation, not a sender).
   */
  private async flushPendingChat(key: string): Promise<void> {
    if (!this.pendingTaskBatches.has(key)) {
      const siblings = [...this.pendingTaskBatches.keys()].filter((k) => k.startsWith(`${key}\u0000`));
      for (const k of siblings) await this.flushPendingChat(k);
      return;
    }
    const batch = this.pendingTaskBatches.get(key);
    if (!batch) {
      return;
    }
    const conversationKey = batch.conversationKey;

    this.pendingTaskBatches.delete(key);
    if (batch.timer) {
      clearTimeout(batch.timer);
    }

    const prompt = this.buildBatchedPrompt(batch.messages);
    const attachments = batch.messages.flatMap((message) => message.attachments ?? []);
    const userId = [...batch.messages]
      .reverse()
      .find((message) => message.userId.trim().length > 0)
      ?.userId;
    const conversationId = [...batch.messages]
      .reverse()
      .find((message) => typeof message.conversationId === "string" && message.conversationId.trim().length > 0)
      ?.conversationId;
    const logger = getLogger();

    // One message per submitted batch: a burst that the router coalesced is
    // one unit of work for the agent, which is what the counter should mean.
    this.metrics?.recordMessage();

    logger.info("Message submitted as task", {
      chatId: batch.chatId,
      channelType: batch.channelType,
      promptLength: prompt.length,
      burstCount: batch.messages.length,
    });

    const hasActiveConversationTask = this.hasActiveTaskForConversation(
      conversationKey,
      batch.chatId,
    );
    const answered = this.answeredQuestion({ ...batch, userId, conversationId }, prompt);
    const task = this.taskManager.submit(batch.chatId, batch.channelType, answered?.prompt ?? prompt, {
      attachments: attachments.length > 0 ? attachments : undefined,
      conversationId,
      userId,
      parentId: answered?.parentId,
    });
    noteWaitingPerson(task, { userId });

    await this.sendBurstOrQueueNotice(batch, hasActiveConversationTask);
  }

  /** A message that answers a waiting task continues it; a failed lookup never holds a message back. */
  private answeredQuestion(...args: [from: Parameters<typeof continuationFor>[1], reply: string]): ReturnType<typeof continuationFor> {
    try {
      return continuationFor(this.taskManager, ...args);
    } catch (error) {
      getLogger().warn("Could not look for a waiting question; submitting the message as a new task", { error: String(error) });
      return undefined;
    }
  }

  private buildBatchedPrompt(messages: IncomingMessage[]): string {
    return buildBatchedPrompt(messages);
  }

  private hasActiveTaskForConversation(conversationKey: string, chatId: string): boolean {
    return this.taskManager.listActiveTasks(chatId).some((task) =>
      getTaskConversationKey(task.chatId, task.channelType, task.conversationId) === conversationKey,
    );
  }

  private buildQueueNotice(messages: readonly IncomingMessage[], queuedBehindActiveTask: boolean): string | null {
    return buildBurstOrQueueNotice(messages, queuedBehindActiveTask);
  }

  private async sendBurstOrQueueNotice(
    batch: PendingTaskBatch,
    queuedBehindActiveTask: boolean,
  ): Promise<void> {
    if (!this.channel) {
      return;
    }

    if (queuedBehindActiveTask) {
      const now = Date.now();
      const cooldownUntil = this.queueNoticeCooldowns.get(batch.conversationKey) ?? 0;
      if (now < cooldownUntil) {
        return;
      }
      this.pruneQueueNoticeCooldowns(now);
      this.queueNoticeCooldowns.set(batch.conversationKey, now + QUEUE_NOTICE_COOLDOWN_MS);
    }

    const notice = this.buildQueueNotice(batch.messages, queuedBehindActiveTask);
    if (!notice) {
      return;
    }

    try {
      // Queue/burst notices are status, not an answer — surface them as a
      // distinct system pill (falls back to plain text on channels without it).
      await sendChannelNotice(this.channel, batch.chatId, notice);
    } catch (error) {
      getLogger().warn("Failed to send queue/burst notice", {
        chatId: batch.chatId,
        error: error instanceof Error ? error.message : String(error),
      });
    }
  }

  /**
   * Bound `queueNoticeCooldowns`: drop expired entries (already inert), then if
   * still at/over the cap evict oldest-first (Map preserves insertion order).
   * Called before inserting a new cooldown so the map can never grow unbounded.
   */
  private pruneQueueNoticeCooldowns(now: number): void {
    for (const [key, until] of this.queueNoticeCooldowns) {
      if (until <= now) {
        this.queueNoticeCooldowns.delete(key);
      }
    }
    while (this.queueNoticeCooldowns.size >= MAX_QUEUE_NOTICE_COOLDOWNS) {
      const oldestKey = this.queueNoticeCooldowns.keys().next().value;
      if (oldestKey === undefined) break;
      this.queueNoticeCooldowns.delete(oldestKey);
    }
  }
}
