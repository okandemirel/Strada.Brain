/**
 * Command Handler
 *
 * Executes parsed commands against the TaskManager and
 * formats responses for the channel.
 */

import type { IChannelSender } from "../channels/channel-core.interface.js";
import type { TaskCommand, Task, TaskId } from "./types.js";
import { TaskStatus, ACTIVE_STATUSES, GOAL_RUN_CHANNEL } from "./types.js";
import type { TaskManager } from "./task-manager.js";
import type { ProviderManager } from "../agents/providers/provider-manager.js";
import type { DMPolicy } from "../security/dm-policy.js";
import { projectScopeMatches } from "../learning/runtime-artifact-manager.js";
import type { RuntimeArtifactManager } from "../learning/runtime-artifact-manager.js";
import type { UserProfileStore } from "../memory/unified/user-profile-store.js";
import { resolveAutonomousModeWithDefault } from "../memory/unified/user-profile-store.js";
import type { SoulLoader } from "../agents/soul/index.js";
import type { ExecutionTrace, PhaseOutcome, PhaseScore, RoutingDecision } from "../agent-core/routing/routing-types.js";
import type { UnifiedBudgetManager } from "../budget/unified-budget-manager.js";
import type { TaskCheckpointStore, PendingTaskCheckpoint } from "./task-checkpoint-store.js";
import { parseRecoveryIntent } from "./orchestrator-intent-parser.js";
import type { IVault } from "../vault/vault.interface.js";
import type { VaultRegistry } from "../vault/vault-registry.js";
import { ShellExecTool } from "../agents/tools/shell-exec.js";
import { requestWriteConfirmation, noteWaitingPerson } from "../agents/orchestrator-write-gate.js";
import type { CampaignStatusSnapshot } from "../campaign/campaign-status.js";
import { formatCampaignStatus, formatGuardianStatus, formatMeasurement } from "../campaign/campaign-status.js";
import type { RealTreeGuardianSnapshot } from "../daemon/real-tree-guardian.js";
import type { BuiltAsSpecifiedReport } from "../agents/autonomy/built-as-specified.js";
import { commandPrivilege, decideInstanceAccess } from "../channels/web/instance-access.js";
import type {
  AccessDecision,
  InstanceFacts,
  InstanceResource,
  InstanceRole,
  InstanceSurface,
} from "../channels/web/instance-access.js";
import type { Config } from "../config/config-types.js";
import { getLoggerSafe } from "../utils/logger.js";

// ── Who may act on what, from chat (TSK-6) ───────────────────────────────────
//
// The web portal gates typed commands with the shared-instance model
// (src/channels/web/instance-access.ts) before they reach this handler, but
// Telegram, Discord, Slack and Teams dispatch straight here. The handler
// therefore applies the same model itself: a command that names a task acts
// only on the caller's own task, and every form the model calls owner-only
// (`commandPrivilege`: /daemon start, /autonomous on, /token, /routing preset,
// /persona delete, /campaign revive, /run …) is the instance owner's — as is
// each plain-language form that stands in for one ("I raised the budget to
// 100000k" for `/token`, "full autonomy please" for `/autonomous on`, "kampanya
// devam" for `/campaign revive`), which the layer that reads the sentence asks
// through `commandGate`.

/** Who typed the command. */
export interface ChatCaller {
  readonly chatId: string;
  readonly userId?: string;
  readonly channelType?: string;
}

/**
 * How one chat channel's callers stand in the shared-instance model.
 *
 *   gated  — the channel applies the model to every typed command before
 *            dispatch (web: `allowChatCommand`), or only the operator at this
 *            machine can type into it (cli). A channel that keeps its own
 *            identities still answers for them through `ChatStandingSource`:
 *            its gate sees only commands, and a plain-language line ("I raised
 *            the budget to 100000k") reaches the same power without one.
 *   roster — the channel admits callers by id. Exactly one listed id and no
 *            other way in is a single-identity instance owned by that id;
 *            anything else is shared. On a shared roster the owner is the
 *            operator named for the channel (`ownerIds`, from
 *            <CHANNEL>_OWNER_USER_IDS); with none named nobody is, and its
 *            instance powers are refused to everyone.
 */
export type ChatChannelAccess =
  | { readonly kind: "gated" }
  | {
    readonly kind: "roster";
    readonly userIds: readonly string[];
    readonly openMembership?: boolean;
    /** The operator's ids on this channel; they win over the single-id inference. */
    readonly ownerIds?: readonly string[];
  };

/** The model's facts about this instance as one caller's channel sees it, and the caller's role. */
export interface ChatInstanceStanding {
  readonly facts: InstanceFacts;
  readonly role: InstanceRole;
}

export interface ChatInstanceAuthority {
  standingOf(caller: ChatCaller): ChatInstanceStanding;
}

/**
 * The owner rule a chat command answers to, for a layer that reads its
 * plain-language form itself. Resolves true when it refused, and the caller
 * has been told why if the notice could be delivered; it never rejects for an
 * undelivered notice.
 */
export type ChatCommandGate = (caller: ChatCaller, command: TaskCommand, args: readonly string[]) => Promise<boolean>;

/**
 * A channel that issues its own identities (the web portal) and can say how a
 * caller stands; undefined for a caller it does not know.
 */
export interface ChatStandingSource {
  instanceStandingOf?(caller: ChatCaller): ChatInstanceStanding | undefined;
}

/**
 * With nothing wired (embedded use, unit tests) the handler keeps the
 * single-user behaviour it always had for instance powers: the caller is the
 * owner of an unshared instance. Another identity's task is refused either way.
 */
const SOLE_OWNER: ChatInstanceStanding = { facts: { shared: false }, role: "owner" };

export function chatInstanceAuthority(
  channels: Readonly<Partial<Record<string, ChatChannelAccess>>>,
  source?: ChatStandingSource,
): ChatInstanceAuthority {
  return {
    standingOf(caller) {
      const answered = source?.instanceStandingOf?.(caller);
      if (answered) return answered;
      const access = caller.channelType ? channels[caller.channelType] : undefined;
      // A route nobody described vouches for nobody.
      if (!access) return { facts: { shared: true }, role: "unidentified" };
      if (access.kind === "gated") return SOLE_OWNER;
      const distinct = (list: readonly string[]) => [...new Set(list.map((id) => id.trim()).filter(Boolean))];
      const ids = distinct(access.userIds);
      const sole = ids.length === 1 && access.openMembership !== true;
      // A shared roster has an owner only when one is named: without that,
      // tightening the gate refused the operator every owner-only form too.
      const named = distinct(access.ownerIds ?? []);
      const owners = named.length > 0 ? named : sole ? ids : [];
      const userId = caller.userId?.trim();
      return {
        facts: { shared: !sole, ...(owners.length === 1 ? { ownerProfileId: owners[0]! } : {}) },
        role: userId && owners.includes(userId) ? "owner" : "guest",
      };
    },
  };
}

/** Each chat channel's standing, from the allowlists the channels themselves enforce. */
export function chatChannelAccessFromConfig(
  config: Pick<Config, "telegram" | "discord" | "slack" | "teams">,
): Record<string, ChatChannelAccess> {
  return {
    web: { kind: "gated" },
    cli: { kind: "gated" },
    telegram: {
      kind: "roster",
      userIds: (config.telegram?.allowedUserIds ?? []).map(String),
      ownerIds: (config.telegram?.ownerUserIds ?? []).map(String),
    },
    discord: {
      kind: "roster",
      userIds: config.discord?.allowedUserIds ?? [],
      openMembership: (config.discord?.allowedRoleIds ?? []).length > 0,
      ownerIds: config.discord?.ownerUserIds ?? [],
    },
    slack: { kind: "roster", userIds: config.slack?.allowedUserIds ?? [], ownerIds: config.slack?.ownerUserIds ?? [] },
    teams: {
      kind: "roster",
      userIds: config.teams?.allowedUserIds ?? [],
      openMembership: config.teams?.allowOpenAccess === true,
      ownerIds: config.teams?.ownerUserIds ?? [],
    },
  };
}

/** The slice of CampaignManager the channels' status commands need. */
export interface CampaignStatusSource {
  describeStatus(chatId?: string): CampaignStatusSnapshot | undefined;
  /** Revive this chat's newest stopped campaign; the caller must own it. */
  reviveByCommand(chatId: string, userId: string): Promise<boolean>;
  /** Stop this chat's active campaign; the caller must own it. */
  cancelByCommand?(chatId: string, userId: string): Promise<boolean>;
  /** Let the campaign layer's sentences ask the rule its commands answer to; resolves true when refused. */
  setCommandGate?(gate: ChatCommandGate): void;
  /** `/campaign rows [milestone]`: the campaign's GDD rows; undefined when there is no campaign. */
  describeRows?(chatId: string, milestoneId?: string): string | undefined;
  /** Waive GDD rows (a row id, a label or a §section); the caller must own the campaign. Tells the chat itself. */
  waiveByCommand?(chatId: string, userId: string, target: string, reason: string): Promise<boolean>;
  /** `/campaign rejudge [id]`: replay the scope judge, changing nothing; undefined when there is no campaign. */
  rejudgeByCommand?(chatId: string, campaignId?: string): string | undefined;
}

/** `/campaign` subcommands, English and Turkish. A waiver is an instance power in COMMAND_PRIVILEGE too. */
const CAMPAIGN_ROWS_SUBS = new Set(["rows", "satirlar", "satırlar"]);
const CAMPAIGN_WAIVE_SUBS = new Set(["waive", "muaf", "feragat"]);
const CAMPAIGN_REJUDGE_SUBS = new Set(["rejudge", "yargila", "yargıla"]);

/** The slice of RealTreeGuardian the channels' status commands need. */
export interface GuardianStatusSource {
  snapshot(): RealTreeGuardianSnapshot;
}

export type DeliveryMeasurer = (projectRoot: string) => BuiltAsSpecifiedReport;

/** Structural interface for ProviderRouter to avoid circular dependency */
interface ProviderRouterRef {
  getPreset(): string;
  setPreset(p: string): void;
  getRecentDecisions(n: number, identityKey?: string): RoutingDecision[];
  getRecentExecutionTraces?(n: number, identityKey?: string): ExecutionTrace[];
  getRecentPhaseOutcomes?(n: number, identityKey?: string): PhaseOutcome[];
  getPhaseScoreboard?(n: number, identityKey?: string): PhaseScore[];
}

/** Structural interface for HeartbeatLoop to avoid circular dependency */
interface HeartbeatLoopRef {
  start(): void;
  stop(): void;
  isRunning(): boolean;
  getDaemonStatus(): { running: boolean; intervalMs: number; triggerCount: number; lastTick: Date | null };
  getSecurityPolicy?(): { setAutonomousOverride(enabled: boolean, expiresAt?: number): void } | undefined;
}

/**
 * Structural interface for Orchestrator to avoid circular dependency.
 * Only the checkpoint-resume entry point is used from the command handler.
 *
 * `userId` is forwarded so the orchestrator can guard against cross-user
 * resume in multi-user channels (the checkpoint owner must match the
 * caller). Kept optional for callers that do not have a resolved user
 * identity and for back-compat with legacy (NULL-userId) checkpoints.
 */
interface OrchestratorRef {
  continueFromCheckpoint(
    chatId: string,
    options?: { taskId?: string; userId?: string },
  ): Promise<{
    status: "resumed" | "not_found" | "error";
    reason?: string;
    checkpoint?: PendingTaskCheckpoint;
  }>;
  /**
   * Resubmit a blocked task's original prompt as a fresh run. Used when /retry
   * finds no checkpoint — measured 2026-08-24: a supervisor task that blocked
   * BEFORE its goal tree existed (decomposition hit a provider outage) had no
   * checkpoint, so the operational retry knob was a dead end.
   */
  resubmitBlockedTask(
    taskId: string,
    options?: { userId?: string },
  ): Promise<{ status: "submitted" | "not_found" | "error"; reason?: string }>;
}

interface WatchableVault extends IVault {
  startWatch(debounceMs?: number): Promise<void>;
}

function hasStartWatch(vault: IVault): vault is WatchableVault {
  return typeof (vault as { startWatch?: unknown }).startWatch === "function";
}

interface CommandHandlerOptions {
  autonomousDefaultEnabled?: boolean;
  autonomousDefaultHours?: number;
  /** Who may control the instance and its unowned tasks from chat (TSK-6). */
  instanceAuthority?: ChatInstanceAuthority;
}

export class CommandHandler {
  private providerRouter?: ProviderRouterRef;
  private unifiedBudgetManager?: UnifiedBudgetManager;
  private checkpointStore?: TaskCheckpointStore;
  private orchestratorRef?: OrchestratorRef;
  private vaultRegistry?: VaultRegistry;
  private projectPath?: string;
  private readonly autonomousDefaultEnabled: boolean;
  private readonly autonomousDefaultHours: number;
  private readonly instanceAuthority?: ChatInstanceAuthority;

  constructor(
    private readonly taskManager: TaskManager,
    private readonly channel: IChannelSender,
    private readonly providerManager?: ProviderManager,
    private readonly dmPolicy?: DMPolicy,
    private readonly userProfileStore?: UserProfileStore,
    private readonly soulLoader?: SoulLoader,
    private readonly runtimeArtifactManager?: Pick<RuntimeArtifactManager, "getRecentArtifactsForIdentity">,
    private readonly projectScopeFingerprint?: string,
    private heartbeatLoopRef?: HeartbeatLoopRef,
    options: CommandHandlerOptions = {},
  ) {
    this.autonomousDefaultEnabled = options.autonomousDefaultEnabled ?? false;
    this.autonomousDefaultHours = options.autonomousDefaultHours ?? 24;
    this.instanceAuthority = options.instanceAuthority;
  }

  /** Set HeartbeatLoop reference for daemon control (set after construction due to init order) */
  setHeartbeatLoop(loop: HeartbeatLoopRef): void {
    this.heartbeatLoopRef = loop;
  }

  /** Set ProviderRouter reference for /routing command (set after construction due to init order) */
  setProviderRouter(router: ProviderRouterRef): void {
    this.providerRouter = router;
  }

  /** Set UnifiedBudgetManager reference for /token command (set after construction due to init order) */
  setUnifiedBudgetManager(manager: UnifiedBudgetManager): void {
    this.unifiedBudgetManager = manager;
  }

  /** Set TaskCheckpointStore reference for /retry and /continue commands (set after construction due to init order) */
  setTaskCheckpointStore(store: TaskCheckpointStore): void {
    this.checkpointStore = store;
  }

  /**
   * Set the Orchestrator reference so /retry and /continue can trigger an
   * actual PAOR re-entry instead of just displaying checkpoint metadata.
   * Set after construction to avoid a circular import through bootstrap.
   */
  setOrchestrator(orchestrator: OrchestratorRef): void {
    this.orchestratorRef = orchestrator;
  }

  setVaultRegistry(registry: VaultRegistry): void {
    this.vaultRegistry = registry;
  }

  /**
   * Set the project root used as the working directory for `/run` shell
   * commands. Set after construction (mirrors the other post-construction
   * setters) so the positional constructor signature stays stable.
   */
  setProjectPath(projectPath: string): void {
    this.projectPath = projectPath;
  }

  private campaignStatusSource?: CampaignStatusSource;
  private guardianStatusSource?: GuardianStatusSource;
  private deliveryMeasurer?: DeliveryMeasurer;

  /** Wire the campaign layer so `/campaign` can read and revive it. */
  setCampaignManager(source: CampaignStatusSource | undefined): void {
    this.campaignStatusSource = source;
    // "kampanya devam" is `/campaign revive` in words: it asks the same rule.
    source?.setCommandGate?.(this.commandGate);
  }

  /**
   * The rule `handle` applies before dispatch, for a layer that turns a
   * sentence into the same power ("full autonomy please" in the orchestrator,
   * "kampanya devam" in the campaign layer).
   */
  readonly commandGate: ChatCommandGate = (caller, command, args) => this.refusedForCaller(caller, command, args);

  /** Wire the real-tree guardian so `/guardian` and `/campaign` can show its last verdict. */
  setRealTreeGuardian(source: GuardianStatusSource | undefined): void {
    this.guardianStatusSource = source;
  }

  /** The delivery-gate measurement `/measure` runs (defaults to assessBuiltAsSpecified). */
  setDeliveryMeasurer(measurer: DeliveryMeasurer | undefined): void {
    this.deliveryMeasurer = measurer;
  }

  private getIdentityKey(chatId: string, userId?: string): string {
    const normalizedUserId = userId?.trim();
    return normalizedUserId ? normalizedUserId : chatId;
  }

  private standingOf(caller: ChatCaller): ChatInstanceStanding {
    return this.instanceAuthority?.standingOf(caller) ?? SOLE_OWNER;
  }

  /**
   * Ask the shared-instance model on behalf of a chat caller. A chat caller is
   * always identified: the platform authenticated its user id, and without one
   * the chat itself is the identity — so the model's "nobody identified,
   * nobody to separate" grant never applies to another identity's work.
   */
  private decideForCaller(
    caller: ChatCaller,
    surface: InstanceSurface,
    what: string,
    resource?: InstanceResource,
    quiet = false,
  ): AccessDecision {
    const { facts, role } = this.standingOf(caller);
    const decision = decideInstanceAccess({
      surface,
      actor: { role, profileId: this.getIdentityKey(caller.chatId, caller.userId), chatId: caller.chatId },
      instance: facts,
      what,
      ...(resource ? { resource } : {}),
    });
    if (!decision.allowed && !quiet) {
      getLoggerSafe().warn("[CommandHandler] instance access refused", {
        surface,
        code: decision.code,
        chatId: caller.chatId,
        channelType: caller.channelType ?? null,
        reason: decision.reason,
      });
    }
    return decision;
  }

  /**
   * Whom a task belongs to, as the model sees it. A task that records its
   * requester is that identity's — in a group chat the room is shared, the
   * requester is not. One that records no requester is its chat's, unless the
   * instance itself started it (a daemon trigger, the guardian): that is the
   * instance's own work, which its owner controls.
   */
  private taskResource(task: Task): InstanceResource {
    const requester = task.userId?.trim();
    if (requester) return { profileId: requester };
    if (task.origin === "daemon" || !task.chatId) return {};
    return { chatId: task.chatId };
  }

  /** `quiet` when filtering a chat's list: skipping a neighbour's task is not a refusal worth logging. */
  private mayActOnTask(task: Task, caller: ChatCaller, quiet = false): boolean {
    return this.decideForCaller(caller, "task:control", task.id, this.taskResource(task), quiet).allowed;
  }

  /**
   * The task a command names, or null when there is none the caller may act
   * on. Another identity's task is answered exactly like a missing one, so an
   * id seen in a shared room or a notification reveals nothing.
   */
  private callerTask(taskId: TaskId, caller: ChatCaller): Task | null {
    const task = this.taskManager.getStatus(taskId);
    if (!task) return null;
    return this.mayActOnTask(task, caller) ? task : null;
  }

  private callerOf(chatId: string, userId?: string, channelType?: string): ChatCaller {
    return {
      chatId,
      ...(userId !== undefined ? { userId } : {}),
      ...(channelType ? { channelType } : {}),
    };
  }

  /**
   * Refuse, and say why, any form the model calls owner-only that this caller
   * may not use. It runs before dispatch — on every typed command and on each
   * plain-language stand-in for one — so a handler never has to remember to
   * ask: before this, only /daemon did, and a guest on a shared roster set the
   * instance's budget, routing and personas. Forms that name a task are judged
   * by `callerTask`, which answers another identity's task like a missing one.
   */
  private async refusedForCaller(caller: ChatCaller, command: TaskCommand, args: readonly string[]): Promise<boolean> {
    const privilege = commandPrivilege(command, args);
    if (privilege.kind !== "owner-only") return false;
    const what = `/${command} ${args.join(" ")}`.trim();
    const decision = this.decideForCaller(caller, privilege.surface, what);
    if (decision.allowed) return false;
    // The refusal stands whether or not the notice arrives: the orchestrator
    // asks this rule while it sets a run up, and a notice the platform rejects
    // failed the whole run.
    try {
      await this.channel.sendText(caller.chatId, `Refused: ${decision.reason}.`);
    } catch (error) {
      getLoggerSafe().warn("[CommandHandler] refusal notice not delivered", {
        chatId: caller.chatId,
        channelType: caller.channelType ?? null,
        error: error instanceof Error ? error.message : String(error),
      });
    }
    return true;
  }

  async handle(
    chatId: string,
    command: TaskCommand,
    args: string[],
    userId?: string,
    channelType?: string,
  ): Promise<void> {
    const caller = this.callerOf(chatId, userId, channelType);
    if (await this.refusedForCaller(caller, command, args)) return;
    switch (command) {
      case "status":
        await this.handleStatus(caller, args[0] as TaskId | undefined);
        break;
      case "cancel":
        await this.handleCancel(caller, args[0] as TaskId | undefined);
        break;
      case "tasks":
        await this.handleTasks(chatId);
        break;
      case "detail":
        await this.handleDetail(caller, args[0] as TaskId | undefined);
        break;
      case "help":
        await this.handleHelp(chatId);
        break;
      case "pause":
        await this.handlePause(caller, args[0] as TaskId | undefined);
        break;
      case "resume":
        await this.handleResume(caller, args[0] as TaskId | undefined);
        break;
      case "model":
        await this.handleModel(chatId, args, userId);
        break;
      case "goal":
        await this.handleGoal(caller, args);
        break;
      case "autonomous":
        await this.handleAutonomous(chatId, args, userId);
        break;
      case "persona":
        await this.handlePersona(chatId, args, userId);
        break;
      case "daemon":
        await this.handleDaemon(caller, args);
        break;
      case "agent":
        await this.handleAgent(chatId, args);
        break;
      case "routing":
        await this.handleRouting(chatId, args, userId);
        break;
      case "token":
        await this.handleToken(chatId, args);
        break;
      case "retry":
        await this.handleRetry(chatId, userId);
        break;
      case "continue":
        await this.handleContinue(chatId, userId);
        break;
      case "vault":
        await this.handleVault(chatId, args);
        break;
      case "campaign":
        await this.handleCampaign(caller, args);
        break;
      case "measure":
        await this.handleMeasure(chatId);
        break;
      case "guardian":
        await this.handleGuardian(chatId);
        break;
      case "run":
        await this.handleRun(chatId, args, userId);
        break;
    }
  }

  private async handleStatus(caller: ChatCaller, taskId?: TaskId): Promise<void> {
    const { chatId } = caller;
    if (taskId) {
      const task = this.callerTask(taskId, caller);
      if (!task) {
        await this.channel.sendText(chatId, `Task ${taskId} not found.`);
        return;
      }
      await this.channel.sendMarkdown(chatId, this.formatTaskStatus(task));
      return;
    }

    // Show all active tasks for this chat
    const tasks = this.taskManager.listTasks(chatId);
    const active = tasks.filter((t) => ACTIVE_STATUSES.has(t.status));
    if (active.length === 0) {
      const campaignLine = this.campaignOneLiner(chatId);
      if (campaignLine) {
        await this.channel.sendMarkdown(chatId, `No active tasks.\n${campaignLine}`);
        return;
      }
      await this.channel.sendText(chatId, "No active tasks.");
      return;
    }

    const lines = active.map((t) => this.formatTaskBrief(t));
    await this.channel.sendMarkdown(chatId, `*Active Tasks*\n\n${lines.join("\n")}`);
  }

  private async handleCancel(caller: ChatCaller, taskId?: TaskId): Promise<void> {
    const { chatId } = caller;
    if (!taskId) {
      // Cancel the caller's most recent active task — in a shared room that is
      // not necessarily the room's most recent one.
      const tasks = this.taskManager.listTasks(chatId);
      const active = tasks.find((t) => ACTIVE_STATUSES.has(t.status) && this.mayActOnTask(t, caller, true));
      if (!active) {
        await this.channel.sendText(chatId, "No active tasks to cancel.");
        return;
      }
      taskId = active.id;
    } else if (!this.callerTask(taskId, caller)) {
      await this.channel.sendText(chatId, `Task ${taskId} not found.`);
      return;
    }

    // A PERSON typed this (Codex 2026-09-11 K#6).
    const success = this.taskManager.cancel(taskId, { reason: "user" });
    if (success) {
      await this.channel.sendText(chatId, `Task ${taskId} cancelled.`);
    } else {
      await this.channel.sendText(chatId, `Could not cancel task ${taskId}. It may already be finished.`);
    }
  }

  private async handleTasks(chatId: string): Promise<void> {
    const tasks = this.taskManager.listTasks(chatId);
    if (tasks.length === 0) {
      await this.channel.sendText(chatId, "No tasks found.");
      return;
    }

    const lines = tasks.map((t) => this.formatTaskBrief(t));
    await this.channel.sendMarkdown(chatId, `*Recent Tasks*\n\n${lines.join("\n")}`);
  }

  private async handleDetail(caller: ChatCaller, taskId?: TaskId): Promise<void> {
    const { chatId } = caller;
    if (!taskId) {
      await this.channel.sendText(chatId, "Usage: /detail <task_id>");
      return;
    }

    const task = this.callerTask(taskId, caller);
    if (!task) {
      await this.channel.sendText(chatId, `Task ${taskId} not found.`);
      return;
    }

    await this.channel.sendMarkdown(chatId, this.formatTaskDetail(task));
  }

  private async handleGoal(caller: ChatCaller, args: string[]): Promise<void> {
    const { chatId, userId } = caller;
    if (args.length === 0) {
      await this.channel.sendText(
        chatId,
        "Usage: /goal <description> | /goal list | /goal cancel [id]",
      );
      return;
    }

    const subcommand = args[0]!.toLowerCase();

    if (subcommand === "list") {
      await this.handleTasks(chatId);
      return;
    }

    if (subcommand === "cancel") {
      await this.handleCancel(caller, args[1] as TaskId | undefined);
      return;
    }

    // Default: submit as a goal task
    const prompt = args.join(" ").slice(0, 2000);
    noteWaitingPerson(this.taskManager.submit(chatId, GOAL_RUN_CHANNEL, prompt, {
      userId: this.getIdentityKey(chatId, userId),
    }), caller);
    await this.channel.sendText(chatId, `Goal submitted: ${prompt.slice(0, 80)}`);
  }

  private async handleHelp(chatId: string): Promise<void> {
    const help = [
      "*Task Commands*",
      "",
      "`/status [id]` - Show active task status",
      "`/cancel [id]` - Cancel a running task",
      "`/tasks` - List recent tasks",
      "`/detail <id>` - Show full task details",
      "`/help` - Show this help",
      "",
      "*Build Commands*",
      "",
      "`/campaign` (`/kampanya`) - Measured campaign status: milestones, attempts, time box, current task, guardian",
      "`/campaign revive` - Continue a failed/refused campaign (same as `kampanya devam`)",
      "`/campaign rows [milestone]` (`satırlar`) - The GDD rows each milestone is judged on, with their tests and last results",
      "`/campaign waive <row|§section> <reason>` (`muaf`) - Take GDD rows out of judgement; the campaign owner only, disclosed in the report",
      "`/campaign rejudge [campaign id]` (`yargıla`) - Replay the scope judge on every settled milestone; changes nothing",
      "`/campaign measure` or `/measure` (`/ölç`) - Run the delivery-gate measurement now: scenes, renderers, placeholder sprites, unbound art",
      "`/guardian` (`/bekçi`) - Real-tree guardian: last compile verdict, fix task, escalation",
      "",
      "*Goal Commands*",
      "",
      "`/goal <description>` - Start a goal",
      "`/goal list` - List goals",
      "`/goal cancel [id]` - Cancel a goal",
      "",
      "*Model Commands*",
      "",
      "`/model` - Show Strada's current provider routing policy",
      "`/model list` - List available worker providers",
      "`/model <provider>` - Bias routing toward a provider",
      "`/model <provider>/<model>` - Bias routing toward a provider/model",
      "`/model pin <provider>[/model]` - Hard-pin all phases to one provider/model",
      "`/model unpin` - Remove a hard pin and keep the same provider/model as a bias",
      "`/model info [provider]` - Show provider capabilities",
      "`/model reset` - Return to Strada's system default routing bias",
      "",
      "*Autonomous Mode*",
      "",
      `\`/autonomous on [hours]\` - Enable autonomous mode (default: ${this.autonomousDefaultHours}h, max: 168h)`,
      "`/autonomous off` - Disable autonomous mode",
      "`/autonomous` - Show autonomous mode status",
      "",
      "*Personality*",
      "",
      "`/persona` - Show active personality profile",
      "`/persona list` - List all profiles",
      "`/persona switch <name>` - Switch to a profile",
      "`/persona create <name>` - Create a custom profile",
      "`/persona delete <name>` - Delete a custom profile",
      "",
      "*Daemon Mode*",
      "",
      "`/daemon` - Show daemon status",
      "`/daemon start` - Start daemon heartbeat loop (requires startup with --daemon)",
      "`/daemon stop` - Stop daemon heartbeat loop",
      "`/daemon triggers` - Show active triggers",
      "",
      "*Agent Core*",
      "",
      "`/agent` - Show agent core status",
      "",
      "*Routing*",
      "",
      "`/routing` - Show routing status",
      "`/routing preset <name>` - Switch routing preset (budget/balanced/performance)",
      "`/routing info` - Show recent routing decisions",
      "",
      "*Recovery*",
      "",
      "`/token <value>` - Set interactive token budget (e.g. /token 500k). Alias: /budget",
      "`/retry` - Replay the most recent pending checkpoint (budget_exceeded / provider_failed)",
      "`/continue` - Session-level resume from the latest checkpoint (alias of /retry)",
      "",
      "*Vault*",
      "",
      "`/vault status [id]` - Show registered vault health",
      "`/vault init <path|id>` - Register and initialize a project path, or initialize an existing vault id",
      "`/vault sync [id]` - Reindex all vaults, or one vault id",
      "",
      "*Shell*",
      "",
      "`/run <command>` - Run a shell command in the project (asks for confirmation first)",
      "",
      "Turkish: /durum, /iptal, /gorevler, /detay, /yardim, /hedef, /kisilik, /ajan, /yonlendirme, /model listele, /model bilgi, /model sıfırla, /butce, /dene, /surdur, /calistir",
      "",
      "Send any other message to start a new background task.",
    ].join("\n");
    await this.channel.sendMarkdown(chatId, help);
  }

  private async handleVault(chatId: string, args: string[]): Promise<void> {
    const subcommand = args[0]?.toLowerCase() ?? "status";
    if (subcommand === "status") {
      await this.handleVaultStatus(chatId, args[1]);
      return;
    }
    if (subcommand === "sync") {
      await this.handleVaultSync(chatId, args[1]);
      return;
    }
    if (subcommand === "init") {
      await this.handleVaultInit(chatId, args.slice(1).join(" ").trim());
      return;
    }
    await this.channel.sendText(chatId, "Usage: /vault status [id] | /vault init <path|id> | /vault sync [id]");
  }

  private async getVaultRegistryOrNotify(chatId: string): Promise<VaultRegistry | undefined> {
    if (this.vaultRegistry) {
      return this.vaultRegistry;
    }
    await this.channel.sendText(chatId, "Vault unavailable: no vault registry is attached to this session.");
    return undefined;
  }

  private async handleVaultStatus(chatId: string, vaultId?: string): Promise<void> {
    const registry = await this.getVaultRegistryOrNotify(chatId);
    if (!registry) return;
    const vaults = this.selectVaults(registry, vaultId);
    if (!vaults.length) {
      await this.channel.sendText(chatId, vaultId ? `vault not found: ${vaultId}` : "no vaults registered");
      return;
    }
    const lines: string[] = [];
    for (const vault of vaults) {
      const stats = await vault.stats();
      lines.push(`${vault.id}: ${stats.fileCount} files, ${stats.chunkCount} chunks, ${stats.dbBytes}B`);
    }
    await this.channel.sendMarkdown(chatId, `*Vault Status*\n\n${lines.join("\n")}`);
  }

  private async handleVaultSync(chatId: string, vaultId?: string): Promise<void> {
    const registry = await this.getVaultRegistryOrNotify(chatId);
    if (!registry) return;
    const vaults = this.selectVaults(registry, vaultId);
    if (!vaults.length) {
      await this.channel.sendText(chatId, vaultId ? `vault not found: ${vaultId}` : "no vaults registered");
      return;
    }
    const lines: string[] = [];
    for (const vault of vaults) {
      const result = await vault.sync();
      const failed = result.failed > 0 ? `, ${result.failed} path(s) failed to reindex` : "";
      lines.push(`${vault.id}: ${result.changed} file(s) reindexed${failed} in ${result.durationMs}ms`);
    }
    await this.channel.sendMarkdown(chatId, `*Vault Sync*\n\n${lines.join("\n")}`);
  }

  private async handleVaultInit(chatId: string, target: string): Promise<void> {
    const registry = await this.getVaultRegistryOrNotify(chatId);
    if (!registry) return;
    if (!target) {
      await this.channel.sendText(chatId, "Usage: /vault init <path|id>");
      return;
    }

    try {
      const existing = registry.get(target);
      const vault = existing ?? await registry.createAndRegister(target);
      // Tracked so the agent's vault hint and the portal see it indexing.
      const init = vault.init();
      registry.trackInit(vault, init);
      await init;
      if (hasStartWatch(vault)) {
        await vault.startWatch();
      }
      await this.channel.sendText(chatId, `vault ${vault.id} initialized`);
    } catch (err) {
      await this.channel.sendText(
        chatId,
        `vault init failed: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  private selectVaults(registry: VaultRegistry, vaultId?: string): IVault[] {
    if (vaultId) {
      const vault = registry.get(vaultId);
      return vault ? [vault] : [];
    }
    return registry.list();
  }

  /**
   * `/run <command>` — execute a gated shell command from chat.
   *
   * Bypasses task submission so it works mid-task (the command handler is
   * routed before the session lock). The command always goes through an
   * explicit user confirmation prompt — UNCONDITIONALLY, not via the
   * autonomous-mode-aware dmPolicy — so a one-click suggestion can never run
   * a shell command without the user's express approval, even with
   * autonomous mode on. Safety blocklists live in ShellExecTool.
   */
  private async handleRun(chatId: string, args: string[], userId?: string): Promise<void> {
    const command = args.join(" ").trim();
    if (!command) {
      await this.channel.sendText(chatId, "Usage: /run <command> (e.g. /run dotnet build)");
      return;
    }

    if (!this.projectPath) {
      await this.channel.sendText(
        chatId,
        "Shell execution is not available: no project path is configured in this runtime.",
      );
      return;
    }

    // Unconditional confirmation. Channels without interactivity return
    // "unavailable" from the gate → we decline rather than silently running
    // unconfirmed.
    const confirmed = await requestWriteConfirmation(
      this.channel,
      chatId,
      userId,
      "shell_exec",
      { command },
    );
    if (confirmed !== "approved") {
      await this.channel.sendText(chatId, `Command cancelled: \`${command.slice(0, 100)}\``);
      return;
    }

    const tool = new ShellExecTool();
    try {
      const result = await tool.execute(
        { command },
        { projectPath: this.projectPath, workingDirectory: this.projectPath, readOnly: false },
      );
      const heading = result.isError ? "*Command failed*" : "*Command output*";
      await this.channel.sendMarkdown(chatId, `${heading}\n\n\`\`\`\n${result.content}\n\`\`\``);
    } catch (err) {
      await this.channel.sendMarkdown(
        chatId,
        `*Command failed*\n\n${err instanceof Error ? err.message : String(err)}`,
      );
    }
  }

  private async handlePause(caller: ChatCaller, taskId?: TaskId): Promise<void> {
    const { chatId } = caller;
    if (!taskId) {
      const tasks = this.taskManager.listTasks(chatId);
      const running = tasks.find((t) => t.status === TaskStatus.executing && this.mayActOnTask(t, caller, true));
      if (!running) {
        await this.channel.sendText(chatId, "No running tasks to pause.");
        return;
      }
      taskId = running.id;
    } else if (!this.callerTask(taskId, caller)) {
      await this.channel.sendText(chatId, `Task ${taskId} not found.`);
      return;
    }

    const success = this.taskManager.pauseTask(taskId);
    if (success) {
      await this.channel.sendText(chatId, `Task ${taskId} paused. Resuming automatically...`);
      setTimeout(() => {
        noteWaitingPerson(this.taskManager.resumeTask(taskId!), caller);
      }, 500);
    } else {
      await this.channel.sendText(chatId, `Could not pause task ${taskId}. It may not be running.`);
    }
  }

  private async handleResume(caller: ChatCaller, taskId?: TaskId): Promise<void> {
    const { chatId } = caller;
    if (!taskId) {
      const tasks = this.taskManager.listTasks(chatId);
      const paused = tasks.find((t) => t.status === TaskStatus.paused && this.mayActOnTask(t, caller, true));
      if (!paused) {
        await this.channel.sendText(chatId, "No paused tasks to resume.");
        return;
      }
      taskId = paused.id;
    } else if (!this.callerTask(taskId, caller)) {
      await this.channel.sendText(chatId, `Could not resume task ${taskId}: no such task.`);
      return;
    }

    const result = noteWaitingPerson(this.taskManager.resumeTask(taskId), caller);
    if (result) {
      await this.channel.sendText(chatId, `Task ${taskId} resumed.`);
      return;
    }
    // Say what the task IS, not what it "may" be. Measured 2026-09-10 11:46: a
    // mission the restart had marked paused-and-recoverable was re-marked
    // blocked by its keep-alive before /resume arrived, and the reply "It may
    // not be paused" left the operator to guess which command applied.
    const task = this.taskManager.getStatus(taskId);
    if (!task) {
      await this.channel.sendText(chatId, `Could not resume task ${taskId}: no such task.`);
      return;
    }
    if (task.status === TaskStatus.paused) {
      await this.channel.sendText(
        chatId,
        `Task ${taskId} is paused but could not be resumed: a newer task in its lineage is still running or already completed.`,
      );
      return;
    }
    // Retired on this very call: its lineage already continues under a newer task.
    if (task.cancelReason === "superseded") {
      await this.channel.sendText(
        chatId,
        `Task ${taskId} was already continued by a newer task in its lineage; nothing to resume.`,
      );
      return;
    }
    const hint =
      task.status === TaskStatus.blocked || task.status === TaskStatus.failed
        ? " Use /retry to run it again."
        : "";
    await this.channel.sendText(chatId, `Task ${taskId} is ${task.status}, not paused.${hint}`);
  }

  private async handleModel(chatId: string, args: string[], userId?: string): Promise<void> {
    if (!this.providerManager) {
      await this.channel.sendText(chatId, "Model switching is not available.");
      return;
    }

    const identityKey = this.getIdentityKey(chatId, userId);
    const subcommand = args[0]?.toLowerCase();

    // No args → show current
    if (!subcommand) {
      const info = this.providerManager.getActiveInfo(identityKey);
      const executionPool = this.providerManager.listExecutionCandidates(identityKey)
        .map((entry) => `\`${entry.name}\``)
        .join(", ");
      const status = info.isDefault ? " (system default)" : "";
      const selectionModeLabel = info.selectionMode === "strada-hard-pin"
        ? "Hard pin"
        : "Preference bias";
      await this.channel.sendMarkdown(
        chatId,
        [
          "*Strada Execution Policy*",
          `Mode: ${selectionModeLabel}`,
          `Provider: \`${info.providerName}\``,
          `Model: \`${info.model}\`${status}`,
          executionPool ? `Execution pool: ${executionPool}` : "",
          "",
          info.executionPolicyNote,
        ].filter(Boolean).join("\n"),
      );
      return;
    }

    // list / listele
    if (subcommand === "list" || subcommand === "listele") {
      const available = this.providerManager.listAvailable();
      const executionPool = this.providerManager.listExecutionCandidates(identityKey);
      const lines = available.map(
        (p) => `\`${p.name}\` — ${p.label} (${p.defaultModel})`,
      );
      const poolLines = executionPool.map(
        (p) => `\`${p.name}\` — ${p.label} (${p.defaultModel})`,
      );
      await this.channel.sendMarkdown(
        chatId,
        [
          "*Available Worker Providers*",
          "",
          lines.join("\n"),
          "",
          "*Current Execution Pool*",
          "",
          poolLines.join("\n") || "(none)",
          "",
          "Usage: `/model provider`, `/model provider/model`, `/model pin provider`, `/model pin provider/model`, `/model unpin`",
          "",
          "Strada remains the control plane; default selection is a routing bias unless you explicitly hard-pin it.",
        ].join("\n"),
      );
      return;
    }

    // info / bilgi — show provider capabilities and intelligence
    if (subcommand === "info" || subcommand === "bilgi") {
      if (!this.providerManager) {
        await this.channel.sendText(chatId, "Provider manager not available.");
        return;
      }

      const providerArg = args[1]?.toLowerCase();
      const targetProvider = providerArg || this.providerManager.getActiveInfo(identityKey)?.providerName;

      if (!targetProvider) {
        await this.channel.sendText(chatId, "Could not determine current provider.");
        return;
      }

      try {
        const {
          getProviderIntelligenceSnapshot,
          formatContextWindow,
        } = await import("../agents/providers/provider-knowledge.js");
        const providerManager = this.providerManager;
        const available = providerManager.describeAvailable?.()
          ?? providerManager.listAvailable().map((provider) => ({
            ...provider,
            capabilities: providerManager.getProviderCapabilities?.(provider.name, provider.defaultModel) ?? null,
          }));
        const descriptor = available.find((provider) => provider.name === targetProvider);
        const activeInfo = providerManager.getActiveInfo(identityKey);
        const modelId = activeInfo?.providerName === targetProvider
          ? activeInfo.model
          : descriptor?.defaultModel;
        const snapshot = getProviderIntelligenceSnapshot(
          targetProvider,
          modelId,
          undefined,
          descriptor?.capabilities ?? providerManager.getProviderCapabilities?.(targetProvider, modelId),
          descriptor?.label ?? targetProvider,
        );

        const lines = [
          `*Provider Intelligence: ${snapshot.providerLabel}*`,
          "",
          `Model: ${snapshot.modelId ?? "default"}`,
          `Context Window: ${formatContextWindow(snapshot.contextWindow)} tokens`,
          `Max Messages: ${snapshot.maxMessages}`,
          "",
          `*Strengths*: ${snapshot.strengths.join(", ")}`,
          "",
          `*Limitations*: ${snapshot.limitations.join(", ")}`,
          "",
          `*Hints*: ${snapshot.behavioralHints.join(". ")}`,
        ];
        const officialSignals = descriptor?.officialSnapshot?.signals ?? [];
        if (officialSignals.length > 0) {
          lines.push(
            "",
            `*Official Signals*: ${officialSignals.slice(0, 3).map((signal) => signal.kind === "command" ? signal.value : signal.title).join(" | ")}`,
          );
        }
        await this.channel.sendMarkdown(chatId, lines.join("\n"));
      } catch {
        await this.channel.sendText(chatId, "Provider intelligence module not available.");
      }
      return;
    }

    // reset / sıfırla
    if (subcommand === "reset" || subcommand === "sıfırla") {
      this.providerManager.clearPreference(identityKey);
      const info = this.providerManager.getActiveInfo(identityKey);
      await this.channel.sendMarkdown(
        chatId,
        `Strada reset to the system-default routing bias: \`${info.providerName}\` (model: \`${info.model}\`)`,
      );
      return;
    }

    if (subcommand === "pin" || subcommand === "sabitle") {
      const selectionArg = args[1] && args[2] ? `${args[1]}/${args[2]}` : args[1];
      if (!selectionArg) {
        await this.channel.sendText(chatId, "Usage: `/model pin <provider>` or `/model pin <provider>/<model>`");
        return;
      }
      await this.applyProviderSelection(chatId, identityKey, selectionArg, "strada-hard-pin");
      return;
    }

    if (subcommand === "unpin" || subcommand === "cikart") {
      const info = this.providerManager.getActiveInfo(identityKey);
      if (info.selectionMode !== "strada-hard-pin") {
        await this.channel.sendMarkdown(
          chatId,
          info.isDefault
            ? `No hard pin is active. Strada is already using the system-default routing bias: \`${info.providerName}\` (model: \`${info.model}\`)`
            : `No hard pin is active. Strada is already biasing routing toward \`${info.providerName}\` (model: \`${info.model}\`)`,
        );
        return;
      }
      this.providerManager.setPreference(identityKey, info.providerName, info.model, "strada-preference-bias");
      await this.channel.sendMarkdown(
        chatId,
        [
          `Removed the hard pin. Strada will now bias routing toward \`${info.providerName}\` (model: \`${info.model}\`).`,
          "",
          this.providerManager.getActiveInfo(identityKey).executionPolicyNote,
        ].join("\n"),
      );
      return;
    }

    if (subcommand === "bias" || subcommand === "prefer" || subcommand === "tercih") {
      const selectionArg = args[1] && args[2] ? `${args[1]}/${args[2]}` : args[1];
      if (!selectionArg) {
        await this.channel.sendText(chatId, "Usage: `/model bias <provider>` or `/model bias <provider>/<model>`");
        return;
      }
      await this.applyProviderSelection(chatId, identityKey, selectionArg, "strada-preference-bias");
      return;
    }

    await this.applyProviderSelection(chatId, identityKey, args[0] ?? "", "strada-preference-bias");
  }

  private parseProviderSelectionArg(selectionArg: string): { providerName: string; model?: string } {
    const trimmed = selectionArg.trim();
    const slashIndex = trimmed.indexOf("/");
    if (slashIndex <= 0) {
      return { providerName: trimmed.toLowerCase() };
    }
    return {
      providerName: trimmed.slice(0, slashIndex).trim().toLowerCase(),
      model: trimmed.slice(slashIndex + 1).trim() || undefined,
    };
  }

  private async applyProviderSelection(
    chatId: string,
    identityKey: string,
    selectionArg: string,
    selectionMode: "strada-preference-bias" | "strada-hard-pin",
  ): Promise<void> {
    const { providerName, model } = this.parseProviderSelectionArg(selectionArg);
    if (!providerName) {
      await this.channel.sendText(
        chatId,
        "Usage: `/model <provider>`, `/model <provider>/<model>`, `/model pin <provider>`, or `/model pin <provider>/<model>`",
      );
      return;
    }

    if (!this.providerManager?.isAvailable(providerName)) {
      await this.channel.sendText(
        chatId,
        `Provider "${providerName}" is not available. Use \`/model list\` to see options.`,
      );
      return;
    }

    this.providerManager.setPreference(identityKey, providerName, model, selectionMode);
    const info = this.providerManager.getActiveInfo(identityKey);
    const intro = selectionMode === "strada-hard-pin"
      ? `Strada is now hard-pinned to \`${info.providerName}\` (model: \`${info.model}\`).`
      : `Strada will bias routing toward \`${info.providerName}\` (model: \`${info.model}\`).`;
    // RC-3: if the chosen provider is currently unhealthy, say so up front instead of
    // letting the user discover it through silent failures / fallback.
    const healthWarning = info.healthStatus && info.healthStatus !== "healthy"
      ? `\n\n⚠️ Heads up: \`${info.providerName}\` is currently **${info.healthStatus}**`
        + `${info.healthError ? ` (last error: ${info.healthError})` : ""}. `
        + `Strada will fall over to a healthy provider if it keeps failing — pick another provider if this persists.`
      : "";
    await this.channel.sendMarkdown(
      chatId,
      [
        intro,
        "",
        info.executionPolicyNote,
      ].join("\n") + healthWarning,
    );
  }

  private async handleAutonomous(chatId: string, args: string[], userId?: string): Promise<void> {
    if (!this.dmPolicy || !this.userProfileStore) {
      await this.channel.sendText(chatId, "Autonomous mode requires profile store.");
      return;
    }

    const identityKey = this.getIdentityKey(chatId, userId);
    const subcommand = args[0]?.toLowerCase();

    // status / no args → show current state
    if (!subcommand || subcommand === "status") {
      const result = await resolveAutonomousModeWithDefault(
        this.userProfileStore,
        identityKey,
        {
          enabled: this.autonomousDefaultEnabled,
          hours: this.autonomousDefaultHours,
        },
      );
      if (!result.enabled) {
        this.dmPolicy.initFromProfile(chatId, { autonomousMode: false }, identityKey);
        await this.channel.sendText(chatId, "Autonomous mode is currently disabled.");
        return;
      }

      this.dmPolicy.initFromProfile(chatId, {
        autonomousMode: true,
        autonomousExpiresAt: result.expiresAt,
      }, identityKey);

      if (result.remainingMs !== undefined && result.remainingMs > 0) {
        const hours = Math.round(result.remainingMs / 3600_000 * 10) / 10;
        await this.channel.sendText(chatId, `Autonomous mode is enabled. ${hours}h remaining.`);
      } else if (result.expiresAt !== undefined) {
        await this.channel.sendText(chatId, "Autonomous mode is enabled (expired, pending refresh).");
      } else {
        await this.channel.sendText(chatId, "Autonomous mode is enabled.");
      }
      return;
    }

    // on [hours]
    if (subcommand === "on") {
      const MIN_HOURS = 1;
      const MAX_HOURS = 168;

      let hours = this.autonomousDefaultHours;
      const hoursArg = args[1];
      if (hoursArg) {
        const parsed = Number(hoursArg);
        if (isNaN(parsed) || parsed < MIN_HOURS || parsed > MAX_HOURS) {
          await this.channel.sendText(
            chatId,
            `Invalid hours. Must be between ${MIN_HOURS} and ${MAX_HOURS}.`,
          );
          return;
        }
        hours = parsed;
      }

      const expiresAt = Date.now() + hours * 3600_000;
      await this.userProfileStore.setAutonomousMode(identityKey, true, expiresAt);
      this.dmPolicy.initFromProfile(chatId, { autonomousMode: true, autonomousExpiresAt: expiresAt }, identityKey);
      // Propagate autonomous mode to daemon security policy (with expiry for auto-revocation)
      this.heartbeatLoopRef?.getSecurityPolicy?.()?.setAutonomousOverride(true, expiresAt);

      await this.channel.sendText(
        chatId,
        `Autonomous mode enabled for ${hours} hours. I'll execute tasks without asking for approval.`,
      );
      return;
    }

    // off
    if (subcommand === "off") {
      await this.userProfileStore.setAutonomousMode(identityKey, false);
      this.dmPolicy.initFromProfile(chatId, { autonomousMode: false }, identityKey);
      // Propagate autonomous mode off to daemon security policy
      this.heartbeatLoopRef?.getSecurityPolicy?.()?.setAutonomousOverride(false);

      await this.channel.sendText(
        chatId,
        "Autonomous mode disabled. I'll ask for approval before sensitive operations.",
      );
      return;
    }

    await this.channel.sendText(chatId, "Usage: /autonomous on [hours] | off | status");
  }

  private async handlePersona(chatId: string, args: string[], userId?: string): Promise<void> {
    if (!this.soulLoader) {
      await this.channel.sendText(chatId, "Personality management is not available.");
      return;
    }

    const identityKey = this.getIdentityKey(chatId, userId);
    const subcommand = args[0]?.toLowerCase();

    // No args → show current profile + usage
    if (!subcommand) {
      const active = this.soulLoader.getActiveProfile();
      const profiles = this.soulLoader.getProfiles();
      const customTag = this.soulLoader.isCustomProfile(active) ? " (custom)" : "";
      await this.channel.sendMarkdown(
        chatId,
        `*Active Personality:* \`${active}\`${customTag}\n` +
        `*Available:* ${profiles.map(p => `\`${p}\``).join(", ")}\n\n` +
        "Usage:\n" +
        "`/persona list` - List all profiles\n" +
        "`/persona switch <name>` - Switch profile\n" +
        "`/persona create <name>` - Create a custom profile\n" +
        "`/persona delete <name>` - Delete a custom profile",
      );
      return;
    }

    // list / listele
    if (subcommand === "list" || subcommand === "listele") {
      const profiles = this.soulLoader.getProfiles();
      const active = this.soulLoader.getActiveProfile();
      const lines = profiles.map((p) => {
        const marker = p === active ? " **(active)**" : "";
        const custom = this.soulLoader!.isCustomProfile(p) ? " _(custom)_" : "";
        return `\`${p}\`${marker}${custom}`;
      });
      await this.channel.sendMarkdown(
        chatId,
        `*Personality Profiles*\n\n${lines.join("\n")}`,
      );
      return;
    }

    // switch / degistir
    if (subcommand === "switch" || subcommand === "degistir") {
      const name = args[1]?.toLowerCase();
      if (!name) {
        await this.channel.sendText(chatId, "Usage: /persona switch <name>");
        return;
      }

      const available = this.soulLoader.getProfiles();
      if (!available.includes(name)) {
        await this.channel.sendText(
          chatId,
          `Profile "${name}" not found. Available: ${available.join(", ")}`,
        );
        return;
      }
      // Persist per-user (no global SoulLoader mutation)
      if (this.userProfileStore) {
        try {
          this.userProfileStore.setActivePersona(identityKey, name);
        } catch {
          // Non-fatal
        }
      }
      await this.channel.sendMarkdown(
        chatId,
        `Personality switched to \`${name}\`. My responses will now reflect this style.`,
      );
      return;
    }

    // create / olustur
    if (subcommand === "create" || subcommand === "olustur") {
      const name = args[1]?.toLowerCase();
      if (!name) {
        await this.channel.sendText(chatId, "Usage: /persona create <name>");
        return;
      }
      await this.channel.sendText(
        chatId,
        `Tell me what kind of personality you want for "${name}" and I'll create it for you! ` +
        "Describe the tone, style, and behavior you'd like.",
      );
      return;
    }

    // delete / sil
    if (subcommand === "delete" || subcommand === "sil") {
      const name = args[1]?.toLowerCase();
      if (!name) {
        await this.channel.sendText(chatId, "Usage: /persona delete <name>");
        return;
      }

      const SYSTEM_PROFILES = ["default", "casual", "formal", "minimal"];
      if (SYSTEM_PROFILES.includes(name)) {
        await this.channel.sendText(
          chatId,
          `Cannot delete system profile "${name}". Only custom profiles can be deleted.`,
        );
        return;
      }

      const success = await this.soulLoader.deleteProfile(name);
      if (success) {
        // If active persona was deleted, update profile store
        if (this.userProfileStore) {
          try {
            this.userProfileStore.setActivePersona(identityKey, "default");
          } catch {
            // Non-fatal
          }
        }
        await this.channel.sendMarkdown(
          chatId,
          `Custom profile \`${name}\` deleted.` +
          (this.soulLoader.getActiveProfile() === "default"
            ? " Switched back to default personality."
            : ""),
        );
      } else {
        await this.channel.sendText(
          chatId,
          `Could not delete "${name}". It may not exist or may be a system profile.`,
        );
      }
      return;
    }

    await this.channel.sendText(
      chatId,
      "Usage: /persona | /persona list | /persona switch <name> | /persona create <name> | /persona delete <name>",
    );
  }

  private async handleDaemon(caller: ChatCaller, args: string[]): Promise<void> {
    const { chatId } = caller;
    const subcommand = args[0]?.toLowerCase();

    // status / no args → show current state
    if (!subcommand || subcommand === "status") {
      if (!this.heartbeatLoopRef) {
        await this.channel.sendText(chatId, "Daemon mode is not available. Start with --daemon flag.");
        return;
      }
      const running = this.heartbeatLoopRef.isRunning();
      const status = this.heartbeatLoopRef.getDaemonStatus();
      await this.channel.sendMarkdown(
        chatId,
        `*Daemon Status*\n\n` +
        `Status: ${running ? "Running" : "Stopped"}\n` +
        `Triggers: ${status.triggerCount}\n` +
        (status.intervalMs ? `Interval: ${Math.round(status.intervalMs / 1000)}s` : ""),
      );
      return;
    }

    // start
    if (subcommand === "start") {
      if (!this.heartbeatLoopRef) {
        await this.channel.sendText(chatId, "Daemon mode is not available. Start with --daemon flag.");
        return;
      }
      if (this.heartbeatLoopRef.isRunning()) {
        await this.channel.sendText(chatId, "Daemon is already running.");
        return;
      }
      this.heartbeatLoopRef.start();
      await this.channel.sendText(chatId, "Daemon started.");
      return;
    }

    // stop
    if (subcommand === "stop") {
      if (!this.heartbeatLoopRef) {
        await this.channel.sendText(chatId, "Daemon mode is not available.");
        return;
      }
      if (!this.heartbeatLoopRef.isRunning()) {
        await this.channel.sendText(chatId, "Daemon is already stopped.");
        return;
      }
      this.heartbeatLoopRef.stop();
      await this.channel.sendText(chatId, "Daemon stopped.");
      return;
    }

    // triggers
    if (subcommand === "triggers") {
      if (!this.heartbeatLoopRef) {
        await this.channel.sendText(chatId, "Daemon mode is not available.");
        return;
      }
      // Trigger list is exposed through getDaemonStatus
      const status = this.heartbeatLoopRef.getDaemonStatus();
      if (!status.running) {
        await this.channel.sendText(chatId, "Daemon is not running. No active triggers.");
        return;
      }
      await this.channel.sendMarkdown(
        chatId,
        `*Daemon Triggers*\n\n${status.triggerCount} trigger(s) registered.\nUse the dashboard for detailed trigger info.`,
      );
      return;
    }

    await this.channel.sendText(
      chatId,
      "Usage: /daemon | /daemon start | /daemon stop | /daemon triggers (daemon-capable startup required)",
    );
  }

  private async handleAgent(chatId: string, args: string[]): Promise<void> {
    const subcommand = args[0]?.toLowerCase();

    if (!subcommand || subcommand === "status") {
      // Show agent core status
      await this.channel.sendMarkdown(
        chatId,
        "*Agent Core Status*\n\n" +
        "Agent Core is the autonomous reasoning engine that observes the environment, " +
        "reasons about what to do, and acts proactively.\n\n" +
        "The agent activates when daemon mode is running with `/autonomous on`.\n\n" +
        "Use `/daemon` to check daemon status.\n" +
        "Use `/autonomous` to check autonomous mode status.",
      );
      return;
    }

    await this.channel.sendText(chatId, "Usage: /agent");
  }

  private async handleRouting(chatId: string, args: string[], userId?: string): Promise<void> {
    const subcommand = args[0]?.toLowerCase();

    // No args → show status
    if (!subcommand || subcommand === "status") {
      const preset = this.providerRouter?.getPreset?.() ?? "balanced";
      const available = this.providerManager?.listAvailable() ?? [];
      await this.channel.sendMarkdown(
        chatId,
        `*Routing Status*\n\n` +
        `Preset: \`${preset}\`\n` +
        `Available Providers: ${available.length}\n` +
        `Phase Switching: ${available.length > 1 ? "Enabled" : "N/A (single provider)"}\n\n` +
        `Strada remains the control plane and uses this preset to bias worker assignment across planning, execution, clarification review, review, and synthesis.\n\n` +
        `Use \`/routing preset <budget|balanced|performance>\` to change.`,
      );
      return;
    }

    // preset <name>
    if (subcommand === "preset") {
      const preset = args[1]?.toLowerCase();
      if (!preset || !["budget", "balanced", "performance"].includes(preset)) {
        await this.channel.sendText(chatId, "Usage: /routing preset <budget|balanced|performance>");
        return;
      }
      this.providerRouter?.setPreset?.(preset as "budget" | "balanced" | "performance");
      await this.channel.sendText(chatId, `Strada routing preset changed to: ${preset}`);
      return;
    }

    // info → recent decisions
    if (subcommand === "info") {
      const identityKey = this.getIdentityKey(chatId, userId);
      const decisions = this.providerRouter?.getRecentDecisions?.(10, identityKey) ?? [];
      const executionTraces = this.providerRouter?.getRecentExecutionTraces?.(10, identityKey) ?? [];
      const phaseOutcomes = this.providerRouter?.getRecentPhaseOutcomes?.(10, identityKey) ?? [];
      const phaseScores = this.providerRouter?.getPhaseScoreboard?.(10, identityKey) ?? [];
      const runtimeArtifacts = this.runtimeArtifactManager?.getRecentArtifactsForIdentity(identityKey, {
        states: ["active", "shadow", "retired", "rejected"],
        limit: 6,
      }).filter((artifact) =>
        projectScopeMatches(artifact.projectWorldFingerprint, this.projectScopeFingerprint),
      ) ?? [];
      if (decisions.length === 0 && executionTraces.length === 0 && phaseOutcomes.length === 0 && phaseScores.length === 0 && runtimeArtifacts.length === 0) {
        await this.channel.sendText(chatId, "No routing decisions recorded yet.");
        return;
      }
      const sections: string[] = [];
      if (decisions.length > 0) {
        const lines = decisions.map((decision) => {
          const catalogSignal = decision.catalogSignal
            ? ` freshness=\`${decision.catalogSignal.freshnessScore.toFixed(2)}\` alignment=\`${decision.catalogSignal.alignmentScore.toFixed(2)}\`${decision.catalogSignal.stale ? " stale=`yes`" : ""}`
            : "";
          return `\`${decision.task.type}\` -> \`${decision.provider}\`${catalogSignal} (${decision.reason})`;
        });
        sections.push(`*Recent Routing Decisions*\n\n${lines.join("\n")}`);
      }
      if (executionTraces.length > 0) {
        const lines = executionTraces.map((trace) => {
          const modelPart = trace.model ? ` model=\`${trace.model}\`` : "";
          return `\`${trace.phase}/${trace.role}\` -> \`${trace.provider}\`${modelPart} source=\`${trace.source}\` (${trace.reason})`;
        });
        sections.push(`*Recent Runtime Execution*\n\n${lines.join("\n")}`);
      }
      if (phaseOutcomes.length > 0) {
        const lines = phaseOutcomes.map((outcome) => {
          const modelPart = outcome.model ? ` model=\`${outcome.model}\`` : "";
          return `\`${outcome.phase}/${outcome.role}\` -> \`${outcome.provider}\`${modelPart} status=\`${outcome.status}\` source=\`${outcome.source}\` (${outcome.reason})`;
        });
        sections.push(`*Recent Phase Outcomes*\n\n${lines.join("\n")}`);
      }
      if (phaseScores.length > 0) {
        const lines = phaseScores.map((entry) =>
          `\`${entry.phase}/${entry.role}\` -> \`${entry.provider}\` score=\`${entry.score.toFixed(2)}\` samples=\`${entry.sampleSize}\` verifier=\`${entry.verifierCleanRate.toFixed(2)}\` rollback=\`${entry.rollbackRate.toFixed(2)}\` retries=\`${entry.avgRetryCount.toFixed(2)}\` cost=\`${Math.round(entry.avgTokenCost)}\` repeats=\`${entry.repeatedFailureCount}\` approved=\`${entry.approvedCount}\` continued=\`${entry.continuedCount}\` replanned=\`${entry.replannedCount}\` failed=\`${entry.failedCount}\``
        );
        sections.push(`*Adaptive Phase Scores*\n\n${lines.join("\n")}`);
      }
      if (runtimeArtifacts.length > 0) {
        const lines = runtimeArtifacts.map((artifact) => {
          const scope = artifact.projectWorldFingerprint ? "project-scoped" : "general";
          const sampleCount = (artifact.stats.shadowSampleCount ?? 0) + (artifact.stats.activeUseCount ?? 0);
          return `\`${artifact.kind}\` state=\`${artifact.state}\` samples=\`${sampleCount}\` clean=\`${artifact.stats.cleanCount}\` retry=\`${artifact.stats.retryCount}\` failed=\`${artifact.stats.failureCount}\` blocker=\`${artifact.stats.blockerCount}\` scope=\`${scope}\` (${artifact.lastStateReason ?? artifact.description})`;
        });
        sections.push(`*Runtime Self-Improvement*\n\n${lines.join("\n")}`);
      }
      await this.channel.sendMarkdown(chatId, sections.join("\n\n"));
      return;
    }

    await this.channel.sendText(chatId, "Usage: /routing | /routing preset <name> | /routing info");
  }

  // ─── Recovery Commands ──────────────────────────────────────────────────────

  /**
   * /token <value> | /token <value>k
   * Update the interactive token budget at runtime.
   *   /token 500      → 500 tokens
   *   /token 500k     → 500_000 tokens
   *   /token 500_000  → 500_000 tokens
   */
  private async handleToken(chatId: string, args: string[]): Promise<void> {
    if (!this.unifiedBudgetManager) {
      await this.channel.sendText(
        chatId,
        "Token budget manager is not available in this runtime.",
      );
      return;
    }

    const raw = args[0]?.trim();
    if (!raw) {
      await this.channel.sendText(
        chatId,
        "Usage: /token <value> (e.g. /token 500k, /token 1_000_000)",
      );
      return;
    }

    const parsed = parseTokenBudgetInput(raw);
    if (parsed === null) {
      await this.channel.sendText(
        chatId,
        `Could not parse "${raw}" as a token count. Examples: -1, unlimited, 500, 500k, 500_000.`,
      );
      return;
    }

    // Route through the shared validateTokenBudget so /token and the
    // implicit-recovery NL path cannot diverge on the accepted range
    // (CWE-20). Any future tightening lands in one place.
    const validated = validateTokenBudget(parsed);
    if (validated === null) {
      await this.channel.sendText(
        chatId,
        `Token budget must be -1 (unlimited) or between ${TOKEN_BUDGET_MIN.toLocaleString()} and ${TOKEN_BUDGET_MAX.toLocaleString()}.`,
      );
      return;
    }

    try {
      this.unifiedBudgetManager.updateConfig({ interactiveTokenBudget: validated });
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      await this.channel.sendMarkdown(
        chatId,
        `⚠️ Budget update failed: ${reason}. Use \`/token <value>\` to retry.`,
      );
      return;
    }

    const budgetLabel = validated === -1
      ? "sınırsız (unlimited)"
      : `${validated.toLocaleString()} token`;

    await this.channel.sendMarkdown(
      chatId,
      [
        "*Token bütçesi güncellendi*",
        "",
        `Interactive bütçe: \`${budgetLabel}\``,
        "",
        "Devam etmek için `/retry` veya `/continue` kullan.",
      ].join("\n"),
    );
  }

  /**
   * /retry — resume the most recent pending checkpoint for this chat.
   * When an orchestrator is wired via {@link setOrchestrator}, this re-enters
   * the PAOR loop; otherwise it falls back to a metadata-only summary.
   */
  private async handleRetry(chatId: string, userId?: string): Promise<void> {
    await this.replayLastCheckpoint(chatId, "retry", userId);
  }

  /**
   * /continue — alias of /retry that reads as "session-level resume".
   * Kept distinct from /resume so the existing paused-task semantics of
   * `handleResume` remain untouched.
   */
  private async handleContinue(chatId: string, userId?: string): Promise<void> {
    await this.replayLastCheckpoint(chatId, "continue", userId);
  }

  private async replayLastCheckpoint(
    chatId: string,
    verb: "retry" | "continue",
    userId?: string,
  ): Promise<void> {
    if (!this.checkpointStore) {
      await this.channel.sendText(
        chatId,
        "Checkpoint store is not available in this runtime.",
      );
      return;
    }

    let cp: PendingTaskCheckpoint | null = null;
    try {
      // Scope the lookup to the calling user when available. Legacy rows
      // (user_id IS NULL) are still returned by loadLatest(chatId, userId)
      // via the OR-legacy path so pre-migration checkpoints remain
      // reachable. Strict matches happen in continueFromCheckpoint via
      // the userId we forward below.
      cp =
        typeof userId === "string" && userId.length > 0
          ? await this.checkpointStore.loadLatest(chatId, userId)
          : await this.checkpointStore.loadLatest(chatId);
    } catch (err) {
      await this.channel.sendText(
        chatId,
        `Failed to read checkpoint: ${err instanceof Error ? err.message : String(err)}`,
      );
      return;
    }

    if (!cp) {
      // No checkpoint (e.g. the task blocked before its goal tree existed).
      // Fall back to resubmitting the most recent blocked task's own prompt.
      const blocked = this.taskManager
        .listTasks(chatId, 10)
        .find((t) => t.status === TaskStatus.blocked);
      if (!blocked) {
        await this.channel.sendText(
          chatId,
          "No pending checkpoint found. Use /tasks to see recent activity.",
        );
        return;
      }
      await this.channel.sendText(
        chatId,
        `No checkpoint stored — resubmitting blocked task \`${blocked.id}\` from its original prompt.`,
      );
      const result = this.orchestratorRef
        ? await this.orchestratorRef.resubmitBlockedTask(blocked.id, { userId })
        : { status: "error" as const, reason: "no orchestrator wired" };
      if (result.status !== "submitted") {
        await this.channel.sendText(
          chatId,
          `Resubmit failed: ${result.reason ?? "unknown reason"}`,
        );
      }
      return;
    }

    const stageLabel = formatCheckpointStage(cp.stage);
    const touched = cp.touchedFiles.length > 0
      ? cp.touchedFiles.slice(0, 5).map((f) => `\`${f}\``).join(", ")
      : "(none)";
    const budgetLine = cp.budgetState
      ? `Budget: \`${cp.budgetState.used.toLocaleString()}\` / \`${cp.budgetState.budget.toLocaleString()}\` tokens used`
      : "";
    const intentLine = cp.inferredIntent
      ? `Inferred intent: ${cp.inferredIntent}`
      : "";

    const verbLabel = verb === "retry" ? "Retrying" : "Resuming";

    const headerLines = [
      `*${verbLabel} from checkpoint*`,
      "",
      `Task: \`${cp.taskId}\``,
      `Stage: ${stageLabel}`,
      `Last user message: ${truncate(cp.lastUserMessage, 240)}`,
      `Touched files: ${touched}`,
      budgetLine,
      intentLine,
    ].filter(Boolean);

    // If an orchestrator is wired, ask it to rehydrate the checkpoint and
    // re-enter the interactive loop. Otherwise fall back to the previous
    // "metadata-only" behaviour so older deployments still get value from
    // /retry and /continue.
    let footer = "_No orchestrator wired in this runtime — resend the original request to retry manually._";

    if (this.orchestratorRef) {
      try {
        // Forward userId so the orchestrator's checkpoint ownership guard
        // can reject cross-user resumes. If userId is undefined we pass
        // it through as-is, which preserves legacy behaviour for single
        // -user channels and pre-migration checkpoints.
        const result = await this.orchestratorRef.continueFromCheckpoint(chatId, {
          taskId: cp.taskId,
          userId,
        });
        if (result.status === "resumed") {
          footer = "▶️ Resumed. Watching for new activity...";
        } else if (result.status === "not_found") {
          footer = describeResumeFailure("not_found");
        } else {
          footer = describeResumeFailure(result.reason);
        }
      } catch (err) {
        // Log the raw error for operators but do not expose the stack / internal
        // state name to the user — describeResumeFailure gives them a generic
        // actionable message. `getLoggerSafe` is not imported here; rely on the
        // channel-side logger instead.
        footer = describeResumeFailure(err instanceof Error ? err.message : String(err));
      }
    }

    const message = [...headerLines, "", footer].join("\n");
    await this.channel.sendMarkdown(chatId, message);
  }

  /**
   * Classify a non-command user message as an implicit recovery intent
   * (retry / resume / budget update) and execute it if confidence is high
   * enough. Returns true when the message was handled and normal routing
   * should stop. Safe to call from MessageRouter / channel-level hooks.
   *
   * Conservative by design:
   *   - Requires a pending checkpoint (otherwise returns false immediately).
   *   - Requires confidence >= 0.8 to auto-trigger anything.
   *   - For update_budget we additionally require a resolved tokenK.
   */
  async tryHandleImplicitRecovery(
    chatId: string,
    text: string,
    // Per-user checkpoint isolation is enforced via `loadLatestForUser`
    // when a userId is supplied (strict match). Legacy NULL-userId rows
    // stay reachable through the non-strict `loadLatest(chatId, userId)`
    // fallback for back-compat, and the userId is forwarded to the
    // orchestrator so ownership is re-checked inside
    // `continueFromCheckpoint`. See TaskCheckpointStore migration notes.
    userId?: string,
    channelType?: string,
  ): Promise<boolean> {
    if (!this.checkpointStore || !this.orchestratorRef) return false;
    const trimmed = (text ?? "").trim();
    if (!trimmed) return false;

    let cp: PendingTaskCheckpoint | null = null;
    try {
      // Prefer per-user scope to keep user B from implicitly resuming
      // user A's pending task in shared channels. The OR-legacy branch
      // inside loadLatest preserves access to pre-migration rows.
      cp =
        typeof userId === "string" && userId.length > 0
          ? await this.checkpointStore.loadLatest(chatId, userId)
          : await this.checkpointStore.loadLatest(chatId);
    } catch {
      return false;
    }
    if (!cp) return false;

    const intent = parseRecoveryIntent({
      message: trimmed,
      hasPendingCheckpoint: true,
      lastCheckpointStage: cp.stage,
    });

    const MIN_CONFIDENCE = 0.8;

    if (intent.kind === "update_budget" && intent.confidence >= MIN_CONFIDENCE && typeof intent.tokenK === "number" && intent.tokenK > 0) {
      if (!this.unifiedBudgetManager) return false;
      // The instance-wide budget, set by sentence instead of by `/token`: the
      // same owner rule, or a guest's own checkpoint becomes the way round it.
      // Refused means not resumed either — the run would only hit the budget again.
      const caller = this.callerOf(chatId, userId, channelType);
      if (await this.refusedForCaller(caller, "token", [`${intent.tokenK}k`])) return true;
      // Validate + clamp. Mirrors the explicit `/token` range so a user cannot
      // escalate the interactive budget beyond TOKEN_BUDGET_MAX (or below
      // TOKEN_BUDGET_MIN) through natural-language recovery. CWE-20.
      const newBudget = validateTokenBudget(intent.tokenK * 1000);
      if (newBudget === null) {
        await this.channel.sendMarkdown(
          chatId,
          `Ignoring implicit budget change — value out of range (must be ${TOKEN_BUDGET_MIN.toLocaleString()}..${TOKEN_BUDGET_MAX.toLocaleString()} tokens). Use \`/token <value>\` to set explicitly.`,
        );
        return true; // handled: we responded to the user; do not fall through to task submission
      }
      try {
        this.unifiedBudgetManager.updateConfig({ interactiveTokenBudget: newBudget });
      } catch (err) {
        // Surface the failure instead of returning false — returning false
        // here would fall through to the normal task-submission path and
        // silently drop the user's natural-language budget request. Tell
        // the user why it failed and how to retry explicitly, then claim
        // the message as handled so the router does not double-process it.
        const reason = err instanceof Error ? err.message : String(err);
        await this.channel.sendMarkdown(
          chatId,
          `⚠️ Budget update failed: ${reason}. Use \`/token <value>\` to retry.`,
        );
        return true;
      }
      await this.channel.sendMarkdown(
        chatId,
        `✓ Token budget updated to **${Math.round(newBudget / 1000)}K**. Resuming last task...`,
      );
      await this.triggerCheckpointResume(chatId, cp.taskId, userId);
      return true;
    }

    if ((intent.kind === "retry" || intent.kind === "resume") && intent.confidence >= MIN_CONFIDENCE) {
      await this.channel.sendMarkdown(chatId, "▶️ Resuming last task...");
      await this.triggerCheckpointResume(chatId, cp.taskId, userId);
      return true;
    }

    return false;
  }

  /**
   * Shared "resume via orchestrator + report failure" helper used by
   * {@link tryHandleImplicitRecovery} branches. Assumes the caller has
   * already verified `this.orchestratorRef` is set.
   */
  private async triggerCheckpointResume(
    chatId: string,
    taskId: string,
    userId?: string,
  ): Promise<void> {
    const orchestrator = this.orchestratorRef;
    if (!orchestrator) return;
    // Forward userId for the orchestrator's ownership guard. Undefined is
    // passed through verbatim so legacy / unknown-caller paths still work.
    const resumeRes = await orchestrator.continueFromCheckpoint(chatId, { taskId, userId });
    if (resumeRes.status !== "resumed") {
      // Use the canonical bilingual reason mapper instead of leaking the raw
      // internal state name (e.g. `resume_in_flight`) to the portal.
      const mapped = describeResumeFailure(resumeRes.reason);
      await this.channel.sendMarkdown(
        chatId,
        `Could not resume automatically. ${mapped} Type /retry to try again.`,
      );
    }
  }

  // ─── Formatting ─────────────────────────────────────────────────────────────

  private formatTaskBrief(task: Task): string {
    const icon = this.statusIcon(task.status);
    const elapsed = this.formatElapsed(task.createdAt);
    return `${icon} \`${task.id}\` ${task.title} (${elapsed})`;
  }

  private campaignOneLiner(chatId: string): string | undefined {
    const snapshot = this.campaignStatusSource?.describeStatus(chatId);
    if (!snapshot) return undefined;
    const green = snapshot.milestones.filter((m) => m.status === "green").length;
    const current = snapshot.milestones[snapshot.currentMilestone];
    const where = current && snapshot.state === "executing" ? ` · on ${current.id} (attempt ${current.attempts}/${current.maxAttempts})` : "";
    return `Campaign \`${snapshot.id}\`: ${snapshot.state}, ${green}/${snapshot.milestones.length} milestones green${where} — \`/campaign\` for details.`;
  }

  private async handleCampaign(caller: ChatCaller, args: string[]): Promise<void> {
    const { chatId, userId } = caller;
    const sub = (args[0] ?? "").toLowerCase();
    if (sub === "measure" || sub === "olc" || sub === "ölç") {
      await this.handleMeasure(chatId);
      return;
    }
    if (!this.campaignStatusSource) {
      await this.channel.sendText(chatId, "The campaign layer is not running in this daemon.");
      return;
    }
    // The escape hatch for a campaign that will not move (CMP-2); the campaign
    // layer answers in the chat and checks the caller owns the campaign.
    if ((sub === "cancel" || sub === "stop" || sub === "iptal" || sub === "durdur") && this.campaignStatusSource.cancelByCommand) {
      await this.campaignStatusSource.cancelByCommand(chatId, userId ?? "");
      return;
    }
    if (sub === "revive" || sub === "resume" || sub === "devam" || sub === "continue") {
      const revived = await this.campaignStatusSource.reviveByCommand(chatId, userId ?? "");
      if (!revived) {
        await this.channel.sendText(
          chatId,
          "Nothing to revive on this chat — only a failed, cancelled, or structurally refused campaign can be continued.",
        );
      }
      return;
    }
    if (CAMPAIGN_WAIVE_SUBS.has(sub) && this.campaignStatusSource.waiveByCommand) {
      // Taking a GDD row out of judgement is a person's decision. The model
      // classifies it as instance control (COMMAND_PRIVILEGE), and Telegram,
      // Discord, Slack and Teams reach this handler without the portal's gate;
      // the campaign layer then checks the caller owns the campaign.
      const privilege = commandPrivilege("campaign", args);
      if (privilege.kind === "owner-only") {
        const decision = this.decideForCaller(caller, privilege.surface, `/campaign ${sub}`);
        if (!decision.allowed) {
          await this.channel.sendText(chatId, `Refused: ${decision.reason}.`);
          return;
        }
      }
      const target = args[1] ?? "";
      const reason = args.slice(2).join(" ").trim();
      if (target === "" || reason === "") {
        await this.channel.sendText(chatId, "Usage: `/campaign waive <row id, label or §section> <reason>` — e.g. `/campaign waive §23.4 parked until the beta`.");
        return;
      }
      await this.campaignStatusSource.waiveByCommand(chatId, userId ?? "", target, reason);
      return;
    }
    const source = this.campaignStatusSource;
    const read = CAMPAIGN_ROWS_SUBS.has(sub) && source.describeRows
      ? () => source.describeRows!(chatId, args[1])
      : CAMPAIGN_REJUDGE_SUBS.has(sub) && source.rejudgeByCommand
      ? () => source.rejudgeByCommand!(chatId, args[1])
      : undefined;
    if (read) {
      const text = read();
      if (text === undefined) {
        await this.channel.sendText(chatId, "No campaign for this project yet — nothing to show.");
        return;
      }
      await this.channel.sendMarkdown(chatId, text);
      return;
    }
    const snapshot = this.campaignStatusSource.describeStatus(chatId);
    if (!snapshot) {
      await this.channel.sendText(
        chatId,
        "No campaign for this project yet. Share a GDD (or describe the game idea) and the build starts on its own.",
      );
      return;
    }
    const sections = [formatCampaignStatus(snapshot)];
    if (this.guardianStatusSource) {
      sections.push("", formatGuardianStatus(this.guardianStatusSource.snapshot()));
    }
    await this.channel.sendMarkdown(chatId, sections.join("\n"));
  }

  private async handleMeasure(chatId: string): Promise<void> {
    const projectRoot = this.projectPath;
    if (!projectRoot) {
      await this.channel.sendText(chatId, "No project path is configured — nothing to measure.");
      return;
    }
    let measure = this.deliveryMeasurer;
    if (!measure) {
      const mod = await import("../agents/autonomy/built-as-specified.js");
      measure = mod.assessBuiltAsSpecified;
    }
    let report: BuiltAsSpecifiedReport;
    try {
      report = measure(projectRoot);
    } catch (err) {
      await this.channel.sendText(chatId, `Measurement failed: ${err instanceof Error ? err.message : String(err)}`);
      return;
    }
    await this.channel.sendMarkdown(chatId, formatMeasurement(report, projectRoot));
  }

  private async handleGuardian(chatId: string): Promise<void> {
    if (!this.guardianStatusSource) {
      await this.channel.sendText(chatId, "The real-tree guardian is not running in this daemon.");
      return;
    }
    await this.channel.sendMarkdown(chatId, formatGuardianStatus(this.guardianStatusSource.snapshot()));
  }

  private formatTaskStatus(task: Task): string {
    const icon = this.statusIcon(task.status);
    const lines = [
      `${icon} *${task.title}*`,
      `ID: \`${task.id}\``,
      `Status: ${task.status}`,
      `Started: ${this.formatElapsed(task.createdAt)}`,
    ];

    if (task.progress.length > 0) {
      const last = task.progress[task.progress.length - 1]!;
      lines.push(`Last update: ${last.message}`);
    }

    if (task.result) {
      lines.push(`Result: ${task.result.slice(0, 200)}`);
    }

    if (task.error) {
      lines.push(`Error: ${task.error.slice(0, 200)}`);
    }

    return lines.join("\n");
  }

  private formatTaskDetail(task: Task): string {
    const icon = this.statusIcon(task.status);
    const lines = [
      `${icon} *${task.title}*`,
      `ID: \`${task.id}\``,
      `Status: ${task.status}`,
      `Channel: ${task.channelType}`,
      `Created: ${new Date(task.createdAt).toISOString()}`,
      `Updated: ${new Date(task.updatedAt).toISOString()}`,
    ];

    if (task.completedAt) {
      lines.push(`Completed: ${new Date(task.completedAt).toISOString()}`);
    }

    lines.push("", `*Prompt:* ${task.prompt.slice(0, 300)}`);

    if (task.progress.length > 0) {
      lines.push("", "*Progress:*");
      for (const entry of task.progress.slice(-10)) {
        const time = new Date(entry.timestamp).toLocaleTimeString();
        lines.push(`  ${time} - ${entry.message}`);
      }
    }

    if (task.result) {
      lines.push("", `*Result:*\n${task.result.slice(0, 500)}`);
    }

    if (task.error) {
      lines.push("", `*Error:*\n${task.error.slice(0, 500)}`);
    }

    return lines.join("\n");
  }

  private statusIcon(status: TaskStatus): string {
    switch (status) {
      case TaskStatus.pending: return "⏳";
      case TaskStatus.planning: return "📋";
      case TaskStatus.executing: return "⚙️";
      case TaskStatus.completed: return "✅";
      case TaskStatus.failed: return "❌";
      case TaskStatus.blocked: return "🛑";
      case TaskStatus.cancelled: return "🚫";
      case TaskStatus.paused: return "⏸️";
      case TaskStatus.waiting_for_input: return "❓";
    }
  }

  private formatElapsed(startMs: number): string {
    const elapsed = Date.now() - startMs;
    if (elapsed < 60_000) return `${Math.round(elapsed / 1000)}s ago`;
    if (elapsed < 3600_000) return `${Math.round(elapsed / 60_000)}m ago`;
    return `${Math.round(elapsed / 3600_000)}h ago`;
  }
}

// ─── Module-level helpers ─────────────────────────────────────────────────────

/** Lower bound for /token budget input (absolute tokens). */
const TOKEN_BUDGET_MIN = 1_000;
/** Upper bound for /token budget input (absolute tokens). */
const TOKEN_BUDGET_MAX = 100_000_000;

/**
 * Validate + clamp a token budget value (absolute tokens). Returns the
 * rounded integer on success or `null` when the input is out of range or
 * not a positive finite number. Shared by both the explicit `/token`
 * command and the implicit-recovery intent path so the two can never
 * diverge (CWE-20 input validation; prevents budget-escalation via
 * natural-language recovery e.g. "raised the budget to 1 trillion k").
 */
function validateTokenBudget(tokens: number): number | null {
  if (!Number.isFinite(tokens) || tokens < -1) return null;
  const rounded = Math.round(tokens);
  if (rounded > TOKEN_BUDGET_MAX) return null;
  if (rounded < TOKEN_BUDGET_MIN && rounded !== -1) return null;
  return rounded; // -1 = unlimited, 0+ = specific budget
}

/**
 * Parse a token budget value like `"500"`, `"500k"`, `"500_000"`, `"1,000,000"`.
 * Returns the absolute token count (e.g. `500000`) or `null` on parse failure.
 */
function parseTokenBudgetInput(raw: string): number | null {
  const cleaned = raw.trim().toLowerCase().replace(/[_,]/g, "");
  // "0" or "unlimited" = unlimited
  if (cleaned === "-1" || cleaned === "unlimited") return -1;
  // <number>k shorthand
  const kMatch = cleaned.match(/^(\d+(?:\.\d+)?)k$/);
  if (kMatch?.[1]) {
    const n = parseFloat(kMatch[1]);
    if (!Number.isFinite(n) || n < 0) return null;
    return Math.round(n * 1000);
  }
  // Plain integer
  const intMatch = cleaned.match(/^\d+$/);
  if (intMatch) {
    const n = parseInt(cleaned, 10);
    if (!Number.isFinite(n) || n < 0) return null;
    return n;
  }
  return null;
}

function formatCheckpointStage(stage: string): string {
  switch (stage) {
    case "budget_exceeded":
      return "Budget exceeded (bütçe aşıldı)";
    case "provider_failed":
      return "Provider failed (sağlayıcı hatası)";
    case "manual_pause":
      return "Manual pause (manuel duraklatma)";
    default:
      return stage;
  }
}

/**
 * Map an orchestrator resume-failure reason to a user-facing bilingual
 * (TR + EN) message. Keeps internal state names (e.g. `resume_in_flight`,
 * `chat_mismatch`) out of portal UI — they are engineering artefacts, not
 * anything the end user can action on.
 *
 * Unknown reasons fall through to a generic label so a future internal
 * reason cannot silently regress UX.
 */
function describeResumeFailure(reason: string | undefined): string {
  switch (reason) {
    case "resume_in_flight":
      return "Another resume is already in progress — please wait a moment. / Başka bir devam işlemi sürüyor — lütfen biraz bekleyin.";
    case "not_found":
      return "No pending checkpoint found. Use /tasks to see recent activity. / Bekleyen checkpoint bulunamadı. Son aktivite için /tasks kullanın.";
    case "chat_mismatch":
      return "Checkpoint belongs to a different chat. / Checkpoint farklı bir sohbete ait.";
    case "user_mismatch":
      return "Checkpoint belongs to a different user. / Checkpoint farklı bir kullanıcıya ait.";
    case "empty_last_user_message":
      return "Checkpoint has no message to replay. / Checkpoint tekrar oynatılacak bir mesaj içermiyor.";
    case "no_store":
      return "Checkpoint store is not available in this runtime. / Bu çalışma sürecinde checkpoint deposu etkin değil.";
    case undefined:
    case "":
      return "Failed to resume checkpoint (unknown reason). / Checkpoint devam ettirilemedi (bilinmeyen sebep).";
    default:
      // Unknown/generic: do NOT leak the raw reason token to the UI.
      return "Failed to resume checkpoint. Please try again. / Checkpoint devam ettirilemedi. Lütfen tekrar deneyin.";
  }
}

function truncate(s: string, max: number): string {
  if (!s) return "";
  if (s.length <= max) return s;
  return `${s.slice(0, max - 3)}...`;
}
