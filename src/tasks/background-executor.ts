/**
 * Background Executor
 *
 * Async execution queue for running tasks in the background.
 * Uses a FIFO queue with configurable concurrency limit.
 * All work is I/O-bound (LLM API calls), so same event loop is fine.
 *
 * Routes tasks through two execution paths:
 *  - "supervisor": full supervisor-managed execution with goal decomposition
 *  - "direct_worker": single-shot worker execution via orchestrator
 *
 * Emits goal lifecycle events to DaemonEventBus for WebSocket dashboard
 * broadcasting.
 */

import type {
  Task,
  TaskId,
  TaskProgressSignal,
  TaskProgressUpdate,
  TaskUsageEvent,
} from "./types.js";
import { getTaskConversationKey, TaskStatus } from "./types.js";
import { markSystemInterruption, SHUTDOWN_ABORT_REASON } from "./interruption.js";
import { announceBlockedOnce } from "./block-announcement.js";
import { judgePublication, recorderOutputIn, type LeaseCommitResult } from "./publication.js";
import { existsSync } from "node:fs";
import { filesChangedBetween, gitAtRoot, listIntegrationBranches } from "./background-executor-git.js";
import { checkoutCodeIndex, indexChangedFiles, MILESTONE_INTEGRATION } from "../agents/multi/lease-code-index.js";
import type { ITaskManager, IOrchestrator, SupervisorAdmissionDecision } from "./orchestrator-contract.js";
import { resolveConversationScope } from "../agents/orchestrator-text-utils.js";
import { subscribeTaskLiveness } from "../agents/liveness-hub.js";
import { withRunDesignDoc, type RunDesignDoc } from "../agents/autonomy/run-design-doc.js";
import { withRunProvenance } from "../learning/run-provenance.js";
import { withRunBudget } from "../agent-core/control/budget-scope.js";
import {
  deriveTestVerdict,
  runIntegrityOfNodes,
  runIntegrityOfRun,
  type TaskRunIntegrity,
} from "./test-verdict.js";

function getLoggerSafe() {
  try {
    // Lazy require-free import chain: use the shared logger.
    return getLogger();
  } catch {
    return console;
  }
}

import type { GoalDecomposer } from "../goals/goal-decomposer.js";
import type { GoalNode, GoalNodeId, GoalTree } from "../goals/types.js";
import type { GoalStorage } from "../goals/goal-storage.js";
import { buildGoalNarrativeFeedback } from "../goals/goal-feedback.js";
import type { IAIProvider } from "../agents/providers/provider.interface.js";
import type { IChannelAdapter } from "../channels/channel.interface.js";
import { sanitizeSecrets } from "../security/secret-sanitizer.js";
import type { IEventEmitter, LearningEventMap } from "../core/event-bus.js";
import type { DaemonEventMap } from "../daemon/daemon-events.js";
import { estimateCostWithCache } from "../budget/cost-model.js";
import type { BudgetTracker } from "../daemon/budget/budget-tracker.js";
import type { UnifiedBudgetManager } from "../budget/unified-budget-manager.js";
import { getLogger } from "../utils/logger.js";
import { keepLeaseForSalvage } from "../agents/multi/kept-lease.js";
import { summariseNodeOutcomes } from "./node-outcome-summary.js";
import { decideAutoResume, type AutoResumeState , decideMissionKeepAlive, MAX_MISSION_RETRIES, missionRetryBackoffMs, stripRetryMachinery, withGoalResume, submitPromisedResume, type GoalResumeNext } from "./auto-resume.js";

// Shared outage measurement (also used by goal auto-resume and campaign
// self-revival); re-exported so existing importers keep their path.
export { setLiveChainMemberNames } from "../agents/providers/provider-outage.js";
import { allProvidersCoolingDownMs as sharedAllProvidersCoolingDownMs } from "../agents/providers/provider-outage.js";
import { WorkspaceLeaseManager } from "../agents/multi/workspace-lease-manager.js";
import type { WorkerRunRequest, WorkerRunResult } from "../agents/supervisor/supervisor-types.js";
import {
  selectAgentRunner,
  toWorkerRunResult,
  type AgentRunRequest,
  type IOStrategy,
  type RunnerMode,
  type RunnerHostOrchestrator,
} from "../agent-core/runner/index.js";
import { TURKISH_HINT_RE } from "./progress-signals.js";
import { agentEventToTaskProgress, type AgentEvent } from "../agent-core/events/agent-event.js";
import { normalizeSupervisorProgressMarkdown } from "../supervisor/supervisor-feedback.js";
import type { MonitorLifecycle } from "../dashboard/monitor-lifecycle.js";
import type { WorkspaceBus } from "../dashboard/workspace-bus.js";
import {
  goalTreeToDagPayload,
  type WorkspaceEventMap,
} from "../dashboard/workspace-events.js";
// Single source for the per-task inactivity default (config-only; config has no dep on tasks).
import { DEFAULT_TASK_INACTIVITY_TIMEOUT_MS } from "../config/config.js";
import { terminalMessage } from "./terminal-message.js";

const GOAL_CANVAS_SUMMARY_WIDTH = 320;

/**
 * Shared no-op for the background/worker IOStrategy.deliverFinal sink — these paths never deliver
 * to a channel (the answer is carried in AgentRunResult.finalText), so the sink is inert. Hoisted
 * to module scope so it is allocated once rather than per task.
 */
const NOOP_DELIVER_FINAL: IOStrategy["deliverFinal"] = () => {};
const GOAL_CANVAS_SUMMARY_HEIGHT = 180;
const GOAL_CANVAS_CARD_WIDTH = 240;
const GOAL_CANVAS_CARD_HEIGHT = 120;
const GOAL_CANVAS_COLUMN_GAP = 320;
const GOAL_CANVAS_ROW_GAP = 180;
const GOAL_CANVAS_SUMMARY_X = 0;
const GOAL_CANVAS_SUMMARY_Y = 0;

/** Build a human-readable label for a substep based on tool name and language. */
export function buildSubstepLabel(toolName: string, lang: string = "en"): string {
  const labels: Record<string, Record<string, string>> = {
    file_read: { en: "Analyzing file", tr: "Dosya analiz ediliyor" },
    file_write: { en: "Applying changes", tr: "Duzenleme uygulaniyor" },
    bash: { en: "Running command", tr: "Komut calistiriliyor" },
    grep_search: { en: "Searching codebase", tr: "Arama yapiliyor" },
  };
  return labels[toolName]?.[lang] ?? labels[toolName]?.en ?? "Processing";
}

/** Truncate error messages to avoid leaking internal details. */
function sanitizeError(error: string, maxLen = 200): string {
  // Strip absolute file paths
  const cleaned = error.replace(/\/[^\s:]+/g, "<path>");
  return cleaned.length > maxLen ? cleaned.slice(0, maxLen) + "…" : cleaned;
}

function truncateCanvasText(value: string, maxLen = 72): string {
  const normalized = value.trim().replace(/\s+/g, " ");
  return normalized.length > maxLen ? `${normalized.slice(0, maxLen - 1)}…` : normalized;
}

function goalCanvasSummaryShapeId(rootId: string): string {
  return `goal-summary-${rootId}`;
}

function goalCanvasNodeShapeId(nodeId: string): string {
  return `goal-task-${nodeId}`;
}

function mapGoalNodeCanvasStatus(node: Pick<GoalNode, "status" | "reviewStatus">): string {
  if (node.reviewStatus === "spec_review" || node.reviewStatus === "quality_review") {
    return "verifying";
  }

  switch (node.status) {
    case "executing":
      return "running";
    case "completed":
      return "done";
    case "failed":
      return "failed";
    case "skipped":
      return "skipped";
    case "pending":
    default:
      return "pending";
  }
}

function mapGoalNodeCanvasPriority(node: Pick<GoalNode, "status" | "reviewStatus">): string {
  const canvasStatus = mapGoalNodeCanvasStatus(node);
  switch (canvasStatus) {
    case "failed":
      return "critical";
    case "running":
    case "verifying":
      return "high";
    case "done":
    case "skipped":
      return "low";
    case "pending":
    default:
      return "medium";
  }
}

interface QueueEntry {
  task: Task;
  signal: AbortSignal;
  onProgress: (message: TaskProgressUpdate) => void;
  /**
   * The ORIGINAL external cancel signal, BEFORE it is combined with the per-task
   * inactivity watchdog (see {@link BackgroundExecutor.processQueue}). Inside
   * {@link BackgroundExecutor.executeTask} `signal` is the COMBINED signal, so it
   * aborts for two distinct reasons: a user `/cancel` (external) OR the inactivity
   * watchdog firing. Only the external one is silent; a watchdog abort must emit a
   * terminal so the chat does not silently lose the answer (BUG#7). This field is
   * the authoritative "user actually cancelled" indicator that disambiguates them.
   * Absent for entries that have not yet been combined (queued).
   */
  externalSignal?: AbortSignal;
  /**
   * Called once when the run has returned and its settle phase (publish,
   * integrate, record the one terminal) begins. processQueue disarms the
   * inactivity watchdog here: nothing emits progress while a lease commits
   * or a merge waits for the write lock, and a watchdog abort there withheld
   * the terminal of work that had already succeeded.
   */
  onSettling?: () => void;
}

type ManagedWorkspaceLease = Awaited<ReturnType<WorkspaceLeaseManager["acquireLease"]>>;

interface TopLevelAdmissionResult {
  decision: SupervisorAdmissionDecision;
  supervisorGoalTree?: GoalTree;
  supervisorGoalStartedAt: number;
}

export interface BackgroundExecutorOptions {
  orchestrator: IOrchestrator;
  concurrencyLimit?: number;
  /** Project root for post-delivery milestone integration (merge to current branch). */
  projectPath?: string;
  decomposer?: GoalDecomposer;
  goalStorage?: GoalStorage;
  aiProvider?: IAIProvider;
  channel?: IChannelAdapter;
  daemonEventBus?: IEventEmitter<DaemonEventMap>;
  learningEventBus?: IEventEmitter<LearningEventMap>;
  workspaceLeaseManager?: WorkspaceLeaseManager;
  workspaceBus?: WorkspaceBus;
  /**
   * Per-task INACTIVITY timeout (ms). A task is aborted only after it produces no
   * progress for this long; every progress update resets the window. Defaults to
   * {@link DEFAULT_TASK_INACTIVITY_TIMEOUT_MS}. Reasoning models (gpt-5.x) can
   * "think" for minutes on a single step, so this must NOT be a hard wall-clock cap.
   */
  taskInactivityTimeoutMs?: number;
  /**
   * The per-LLM-call stream initial timeout (ms). Used only to enforce the ordering
   * invariant {@link MIN_INACTIVITY_OVER_STREAM_RATIO}× so the per-task inactivity
   * window is always strictly larger than a single legitimately-long LLM call —
   * otherwise the blind task timer could abort a call the stream watchdog is still
   * keeping alive (it does not see keepalive liveness; see ARCHITECTURE-AUDIT #8/#9).
   */
  streamInitialTimeoutMs?: number;
}

/** The task inactivity window must be at least this multiple of the per-call stream window. */
export const MIN_INACTIVITY_OVER_STREAM_RATIO = 2;

/**
 * Default per-task inactivity window. Imported from config (the single source) and re-exported
 * so existing `src/tasks` importers keep resolving the established name unchanged; the value +
 * its rationale now live beside the sibling LLM stream timeouts in config-types.ts.
 */
export { DEFAULT_TASK_INACTIVITY_TIMEOUT_MS };

/**
 * Written into a budget stop's notice so the next boot can tell a WAIT from a
 * verdict. The text is user-visible on purpose: a stop that will lift itself
 * should say so (Codex 2026-09-11 F#7).
 */
const BUDGET_WAIT_MARKER = "(the budget window re-opens on its own)";

/**
 * A stop that is waiting on a PERSON: an escalation, or a question the run
 * asked. Everything else a worker calls "blocked" is a transient the mission
 * keep-alive can carry (Codex 2026-09-11 M#1).
 */
const AWAITS_A_PERSON_RE = /MISSION STOPPED|Paused on a question|Reply with guidance|ask_user|needs? (?:your|a person'?s?) (?:input|answer|guidance)/i;

export class BackgroundExecutor {
  private readonly queue: QueueEntry[] = [];
  private readonly activeConversations = new Set<string>();
  private readonly pausedConversations = new Set<string>();
  private running = 0;
  /**
   * Abort controllers for IN-FLIGHT executions, keyed by task id.
   *
   * The reaper and shutdown need a lever that settles the execution itself:
   * writing `failed` to the DB alone never released the concurrency slot or
   * the per-chat lock, so one wedged task per chat blacklisted that chat and
   * N wedged tasks starved the whole queue until process restart. Aborting
   * here lets executeTask settle and its `.finally` free everything.
   */
  private readonly inflight = new Map<string, AbortController>();
  /**
   * taskId → live workspace path, recorded at lease acquisition. Failed tool
   * calls register as "progress", so a task whose workspace directory was
   * deleted under it never trips the inactivity-based reaper — measured
   * 2026-08-27: a sprint task flailed for 40+ minutes against a lease dir
   * that no longer existed, every call rejected by the path guard. The
   * reaper sweeps this map and settles lost workspaces by name.
   */
  private readonly inflightWorkspacePaths = new Map<string, string>();
  /**
   * Run id → abort handle for every worker envelope that holds its own lease
   * (same keys as inflightWorkspacePaths). A supervisor node is not a task, so
   * `inflight` cannot stop it; this can.
   */
  private readonly inflightWorkspaceRuns = new Map<string, AbortController>();
  /**
   * Integration branches a run of this executor created (they did not exist
   * when the run started) and that have not been merged yet. Only these are
   * ever merged: every other `feature/*` / `milestone/*` is the person's.
   * One that could not be merged (conflict, lock timeout) stays here for the
   * next delivery.
   */
  private readonly integrationLedger = new Set<string>();
  private taskManager: ITaskManager | null = null;
  private readonly orchestrator: IOrchestrator;
  private readonly concurrencyLimit: number;
  private readonly taskInactivityTimeoutMs: number;
  private readonly decomposer?: GoalDecomposer;
  private readonly goalStorage?: GoalStorage;
  private readonly daemonEventBus?: IEventEmitter<DaemonEventMap>;
  /** Told after every lease write-back into the project (the real-tree guardian listens). */
  private workspaceCommittedListener?: (info: { readonly taskId: string; readonly files: number; readonly deleted: number }) => void;

  setWorkspaceCommittedListener(listener: ((info: { readonly taskId: string; readonly files: number; readonly deleted: number }) => void) | undefined): void {
    this.workspaceCommittedListener = listener;
  }

  private notifyWorkspaceCommitted(taskId: string, result: { written: string[]; deleted?: string[] }): void {
    const files = result.written.length;
    const deleted = result.deleted?.length ?? 0;
    if (files === 0 && deleted === 0) return;
    try {
      this.workspaceCommittedListener?.({ taskId, files, deleted });
    } catch (err) {
      getLogger().warn("Workspace-committed listener threw", { error: err instanceof Error ? err.message : String(err) });
    }
  }
  private readonly workspaceLeaseManager?: WorkspaceLeaseManager;
  private workspaceBus?: WorkspaceBus;
  private monitorLifecycle?: MonitorLifecycle;
  private daemonBudgetTracker?: BudgetTracker;
  /** A campaign's GDD by campaign id (see setCampaignDesignDocs). */
  private campaignDesignDocs?: (campaignId: string) => RunDesignDoc;
  private _unifiedBudgetManager?: UnifiedBudgetManager;
  /**
   * Budget reservation held by each in-flight run, keyed by task id (plan
   * 2.12 / audit 03.1 / D20). Taken when the run STARTS, shrunk by every cost
   * the run records, released on every terminal — one unconditional path in
   * executeTask's finally, plus an immediate release on cancel. In-memory by
   * design: a restart has no in-flight runs, so nothing to carry over, and
   * the keep-alive / re-arm paths start a NEW run that takes its own.
   */
  private readonly runReservations = new Map<string, string>();
  private readonly projectPath?: string;
  /**
   * Every timer this executor arms, cleared by shutdown() (TSK-22): the
   * reaper handle was a local nobody could clear, and keep-alive, re-arm and
   * settle-retry timers kept firing into a closed TaskStorage after shutdown,
   * each failure re-parking the mission on yet another timer.
   */
  private reaper: ReturnType<typeof setInterval> | undefined;
  // Created on first use: harnesses build executors without the constructor.
  private timers: Set<ReturnType<typeof setTimeout>> | undefined;
  private disposed: boolean | undefined;

  /** An unref'd setTimeout that shutdown() clears and that never fires after it. */
  private schedule(fn: () => void, delayMs: number): void {
    if (this.disposed === true) return;
    const timer = setTimeout(() => {
      this.timers?.delete(timer);
      if (this.disposed !== true) fn();
    }, delayMs);
    timer.unref?.();
    (this.timers ??= new Set()).add(timer);
  }

  constructor(opts: BackgroundExecutorOptions) {
    // Stuck-task reaper: an executing task with no progress signal for an hour
    // is wedged (bridge flap, dead provider, lost lease). Reap it so the queue
    // advances; user-origin missions resubmit via mission keep-alive. Measured
    // 2026-08-24: a task sat 'executing' for 1h+ while the queue starved.
    this.reaper = setInterval(() => {
      try {
        this.reapStuckTasks();
        this.reapLostWorkspaces();
      } catch {
        // The reaper must never become the crash it guards against.
      }
    }, 5 * 60_000);
    this.reaper.unref?.();
    this.orchestrator = opts.orchestrator;
    this.concurrencyLimit = opts.concurrencyLimit ?? 3;
    this.projectPath = opts.projectPath;
    // Enforce the ordering invariant: the per-task inactivity window must be at least
    // MIN_INACTIVITY_OVER_STREAM_RATIO× the per-call stream window, so a single long
    // (keepalive-kept-alive) LLM call can never trip the task timer before the stream
    // watchdog would. The task timer cannot observe intra-call keepalive liveness, so
    // it must give the call strictly more headroom than the per-call watchdog.
    {
      const requested = opts.taskInactivityTimeoutMs ?? DEFAULT_TASK_INACTIVITY_TIMEOUT_MS;
      const floor = (opts.streamInitialTimeoutMs ?? 0) * MIN_INACTIVITY_OVER_STREAM_RATIO;
      this.taskInactivityTimeoutMs = Math.max(requested, floor);
    }
    this.decomposer = opts.decomposer;
    this.goalStorage = opts.goalStorage;
    this.daemonEventBus = opts.daemonEventBus;
    this.workspaceLeaseManager = opts.workspaceLeaseManager;
    this.workspaceBus = opts.workspaceBus;
  }

  /**
   * Set the task manager reference (avoids circular dependency).
   */
  setTaskManager(manager: ITaskManager): void {
    this.taskManager = manager;
    this.scheduleKeepAliveRearm();
  }

  /**
   * Re-arm mission keep-alives that died with the previous process.
   *
   * The keep-alive is a setTimeout: a task blocked with "Auto-retry N/10 in
   * ~Xs" holds a PROMISE whose timer lives only in that process. Measured
   * 2026-08-29: a mission blocked at 01:01 on an 8-hour provider cooldown was
   * never resumed after the 01:05 restart — the new process had no timer, and
   * only the campaign layer's own revive path saved the mission. Standalone
   * missions have no such second chance.
   *
   * Delayed 90s so startup recovery (campaign resume, queue replay) claims its
   * tasks first; the keep-alive's fire-time dedup skips any mission that is
   * already continuing under a fresh task id.
   */
  private scheduleKeepAliveRearm(): void {
    this.schedule(() => {
      try {
        const manager = this.taskManager as (ITaskManager & {
          listRecoverableTasks?: (limit?: number) => Array<Task>;
        }) | null;
        const candidates = manager?.listRecoverableTasks?.(50) ?? [];
        // The sweep runs once; nothing reads the record after it.
        const armedHere = this.keepAliveArmedHere ?? new Set<string>();
        this.keepAliveArmedHere = null;
        const seenLineages = new Set<string>();
        // Dedupe by the mission's PROMPT identity too, not only lineage id:
        // every campaign revive minted a fresh lineage for the same sprint,
        // and re-arming all of them with the same cooldown floor made them
        // fire in the same tick — each passed the alreadyContinued check
        // before the others had submitted (measured 2026-08-29 20:11:33,
        // three duplicate sprint missions). One re-arm per prompt root,
        // newest lineage wins, staggered so survivors can see each other.
        const seenPromptRoots = new Set<string>();
        // One re-arm per CHAT: replay-prefaced lineage roots defeat the
        // prompt-root compare (measured 2026-08-30 10:07 — three "distinct"
        // roots were the same sprint under different retry prefaces). A chat
        // is a serialized conversation; more than one re-armed mission per
        // chat is definitionally duplicate work.
        const seenChats = new Set<string>();
        const sorted = [...candidates].sort(
          (a, b) => ((b as { updatedAt?: number }).updatedAt ?? 0) - ((a as { updatedAt?: number }).updatedAt ?? 0),
        );
        let rearmIndex = 0;
        for (const task of sorted) {
          if (task.status !== "blocked" || task.origin !== "user") continue;
          const result = String((task as { result?: unknown }).result ?? "");
          // The attempt count is right there in the text this regex matches.
          // Audited 2026-09-02: it was used only as a boolean, and missionRetries
          // is an in-memory Map that died with the process — so every restart
          // re-armed the mission at attempt 0: a fresh ten-retry budget and the
          // backoff back at its 30s floor, making MAX_MISSION_RETRIES unenforceable.
          const marker = /Auto-retry (\d+)\/\d+ in ~\d+s/.exec(result);
          // An escalated mission is waiting on a PERSON, and so is one blocked
          // on a question. Re-arming either would silently withdraw the
          // escalation and overwrite its notice. Everything else IS re-armed:
          // the marker used to be the only admission ticket, so a mission
          // blocked with any other sentence — "blocked:provider_unavailable",
          // "workspace directory is gone", a channel-authored block — was
          // never retried after a restart (audited 2026-09-10: a mission sat
          // blocked through several boots with exactly that reason).
          // …unless the stop was the BUDGET, which is a rolling window rather
          // than a verdict about the work. When it has drained, the mission
          // goes back in (Codex 2026-09-11 F#7).
          const budgetWait = result.includes(BUDGET_WAIT_MARKER);
          const budgetStillExceeded = this._unifiedBudgetManager?.isGlobalExceeded() ?? false;
          if (budgetWait && !budgetStillExceeded) {
            getLoggerSafe().info("Re-arming a mission that stopped on the BUDGET — the window has drained", {
              taskId: task.id,
            });
          } else if (AWAITS_A_PERSON_RE.test(result)) {
            getLoggerSafe().info("Keep-alive re-arm skipped — mission already escalated to a person", {
              taskId: task.id,
            });
            continue;
          }
          // A blocked task whose goal tree has since COMPLETED (a later lineage
          // finished the plan) has nothing to resume: re-arming it resubmitted
          // the mission on every boot and it ended with "already completed"
          // each time (measured 2026-09-10 21:59 and 22:35).
          const treeStatus = task.goalRootId ? this.goalStorage?.getTreeStatus?.(task.goalRootId as GoalNodeId) ?? null : null;
          if (treeStatus === "completed") {
            getLoggerSafe().info("Keep-alive re-arm skipped — its goal tree is already completed", {
              taskId: task.id,
              goalRootId: task.goalRootId,
            });
            continue;
          }
          // Not orphaned by a restart: this process armed its keep-alive, which is still
          // pending or has already fired and resubmitted the mission. Measured in the release
          // smoke: a task blocked on a provider outage was re-armed 90 s after boot although
          // its keep-alive retry had completed a minute earlier.
          if (armedHere.has(String(task.id))) {
            getLoggerSafe().info("Keep-alive re-arm skipped — this process already armed it", { taskId: task.id });
            continue;
          }
          // …and the same after a real restart: a tree-less mission whose retry COMPLETED is
          // done, whatever the ancestor row still says.
          const tip = this.lineageTipOf(task);
          if (tip?.id && tip.id !== task.id && tip.status === "completed") {
            getLoggerSafe().info("Keep-alive re-arm skipped — a later attempt in its lineage completed", {
              taskId: task.id,
              completedTaskId: tip.id,
            });
            continue;
          }
          // Prefer the explicit carry: a previous restart's "Auto-retry n/m"
          // marker names the retry it made, and reading THAT back as the
          // failure budget is what walked the counter up one per boot.
          // Anchored to the marker it follows, and to its closing period.
          // Audited by Codex 2026-09-11 E#10: a bare match let a blocker whose
          // PROSE contained the sentence ("Verifier echoed: failure retries
          // still at 0/10") set the budget, and a truncated tail silently fell
          // back to the higher marker number.
          const carried = /Auto-retry \d+\/\d+ in ~\d+s\. Restart re-arm — failure retries still at (\d+)\/\d+\./.exec(result);
          // …and THE WHOLE LINEAGE, not this row alone. A shutdown parks the
          // retry child with the shutdown notice as its result, which carries
          // no count, so recovery defaulted to zero and the ancestor holding
          // "Auto-retry 10/10" was deduplicated away: repeated restarts during
          // execution kept the budget from ever being exhausted (Codex
          // 2026-09-11 M#8).
          const persistedAttempt = Math.max(
            carried ? Number(carried[1]) : marker ? Number(marker[1]) : 0,
            this.retryCountFromLineage(task),
          );
          const rearmReason = marker ? "keep-alive re-armed after restart" : `keep-alive re-armed after restart — ${result.slice(0, 120)}`;
          const lineage = this.lineageRootTaskId(task);
          if (seenLineages.has(lineage)) continue;
          seenLineages.add(lineage);
          const root = this.taskManager?.getStatus(lineage) as { prompt?: string } | null;
          const promptRoot = this.missionIdentity(task, root?.prompt);
          // NOT one per chat. Two different unfinished missions in one chat
          // produced exactly ONE continuation and the older one stayed blocked
          // for good — serialization means they run in order, not that they
          // are the same work (Codex 2026-09-11 M#10). The stagger below still
          // spaces them out.
          if (seenPromptRoots.has(promptRoot)) {
            getLoggerSafe().info("Keep-alive re-arm skipped — same mission already re-armed under a newer lineage", {
              taskId: task.id,
            });
            continue;
          }
          seenPromptRoots.add(promptRoot);
          seenChats.add(task.chatId);
          getLoggerSafe().info("Re-arming keep-alive orphaned by restart", {
            taskId: task.id,
            lineageRoot: lineage,
            staggerMs: rearmIndex * 45_000,
          });
          const staggerMs = rearmIndex * 45_000;
          rearmIndex += 1;
          // Resume the count where the previous process left it, so the
          // backoff continues from its cap and the tenth retry still escalates.
          const key = `mission:${lineage}`;
          this.missionRetries.set(key, Math.max(this.missionRetries.get(key) ?? 0, persistedAttempt));
          if (staggerMs === 0) {
            this.scheduleMissionKeepAlive(task, rearmReason, { spendAttempt: false });
          } else {
            this.schedule(
              () => this.scheduleMissionKeepAlive(task, rearmReason, { spendAttempt: false }),
              staggerMs,
            );
          }
        }
        // Tasks the restart itself parked. recoverOnStartup marks a user task
        // that was running `paused` and calls it recoverable — and then no
        // autonomous path ever resumed it: the loop above reads blocked tasks
        // with a retry marker, a human's /resume was the only other way.
        // Measured 2026-09-10: five boots, each parking the mission in flight.
        // Same guards as the blocked pass (one per lineage / prompt root /
        // chat, never over a live continuation, never a cancelled lineage);
        // resumeTask continues a goal tree from its saved plan.
        const paused = (manager as { listPausedByRestart?: (limit?: number) => Array<Task> } | null)
          ?.listPausedByRestart?.(50) ?? [];
        for (const task of paused) {
          const lineage = this.lineageRootTaskId(task);
          if (seenLineages.has(lineage)) continue;
          const root = this.taskManager?.getStatus(lineage) as { prompt?: string } | null;
          const promptRoot = this.missionIdentity(task, root?.prompt);
          if (seenPromptRoots.has(promptRoot)) continue;
          seenLineages.add(lineage);
          seenPromptRoots.add(promptRoot);
          seenChats.add(task.chatId);
          const staggerMs = rearmIndex * 45_000;
          rearmIndex += 1;
          const resume = (): void => {
            try {
              if (this.isLineageCancelled(task)) {
                getLoggerSafe().info("Restart-paused task left alone — its lineage was cancelled", { taskId: task.id });
                return;
              }
              const continued = (this.taskManager?.listTasks?.(task.chatId, 10) ?? []).some(
                (t) =>
                  t.id !== task.id &&
                  ["pending", "planning", "executing"].includes(t.status) &&
                  this.missionIdentity(
                    t as Task,
                    (this.taskManager?.getStatus?.(this.lineageRootTaskId(t as Task)) as { prompt?: string } | null)?.prompt,
                  ) === promptRoot,
              );
              if (continued) {
                getLoggerSafe().info("Restart-paused task left alone — the mission already continues under another task", { taskId: task.id });
                return;
              }
              const resumed = (this.taskManager as (ITaskManager & { resumeTask?: (id: string) => unknown }) | null)?.resumeTask?.(task.id);
              getLoggerSafe().info(
                resumed ? "Resumed a task the restart had paused" : "Restart-paused task could not be resumed — a newer task in its lineage is live or done",
                { taskId: task.id, resumedAs: (resumed as { id?: string } | null)?.id },
              );
            } catch (err) {
              getLoggerSafe().warn("Restart-paused task resume threw", { taskId: task.id, error: err instanceof Error ? err.message : String(err) });
            }
          };
          if (staggerMs === 0) resume();
          else {
            this.schedule(resume, staggerMs);
          }
        }
      } catch {
        // Recovery is best-effort; a failure here must not affect boot.
      }
    }, 90_000);
  }

  setDaemonBudgetTracker(tracker: BudgetTracker): void {
    this.daemonBudgetTracker = tracker;
  }

  setUnifiedBudgetManager(mgr: UnifiedBudgetManager): void {
    this._unifiedBudgetManager = mgr;
  }

  setWorkspaceBus(bus: WorkspaceBus): void {
    this.workspaceBus = bus;
  }

  setMonitorLifecycle(lifecycle: MonitorLifecycle): void {
    this.monitorLifecycle = lifecycle;
  }

  /**
   * How a campaign task finds its campaign's GDD. Every run inside the task
   * is held to that document instead of the largest markdown under docs/.
   */
  setCampaignDesignDocs(resolve: (campaignId: string) => RunDesignDoc): void {
    this.campaignDesignDocs = resolve;
  }

  /** The GDD a task's runs are held to; null for a task that serves no campaign. */
  private designDocFor(task: Task): RunDesignDoc | null {
    if (task.campaignId === undefined || !this.campaignDesignDocs) return null;
    try {
      return this.campaignDesignDocs(task.campaignId);
    } catch (err) {
      // An unreadable campaign row must not stop the queue; the guard falls
      // back to finding the document itself, as it did before.
      getLogger().warn("Campaign GDD lookup failed", {
        taskId: task.id,
        campaignId: task.campaignId,
        error: err instanceof Error ? err.message : String(err),
      });
      return null;
    }
  }

  /**
   * Shut down the executor: settle in-flight work, clear the queue, release
   * all workspace leases.
   */
  async shutdown(): Promise<void> {
    const logger = getLogger();
    this.disposed = true;
    if (this.reaper) clearInterval(this.reaper);
    this.reaper = undefined;
    for (const timer of this.timers ?? []) clearTimeout(timer);
    this.timers?.clear();
    logger.info("[BackgroundExecutor] Shutting down", {
      queueSize: this.queue.length,
      activeConversations: this.activeConversations.size,
    });

    // Abort in-flight executions FIRST and give them a bounded window to
    // settle. Each executeTask's finally commits its workspace lease — tearing
    // the leases down while agents still ran deleted their cwd mid-write, and
    // the later commit found nothing left to commit. Graceful shutdown was a
    // work-shredder for every task caught running.
    for (const controller of this.inflight.values()) {
      if (!controller.signal.aborted) {
        controller.abort(new Error(SHUTDOWN_ABORT_REASON));
      }
    }
    const settleDeadline = Date.now() + 10_000;
    while (this.running > 0 && Date.now() < settleDeadline) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    if (this.running > 0) {
      logger.warn("[BackgroundExecutor] In-flight tasks did not settle in time — their leases will be committed as-is", {
        running: this.running,
      });
    }

    // Clear pending queue
    this.queue.length = 0;
    this.activeConversations.clear();
    this.pausedConversations.clear();

    // Release workspace leases
    if (this.workspaceLeaseManager) {
      try {
        await this.workspaceLeaseManager.dispose();
      } catch (err) {
        logger.error("[BackgroundExecutor] Failed to dispose workspace leases", {
          error: err instanceof Error ? err.message : String(err),
        });
      }
    }
  }

  private emitGoalNarrative(task: Task, tree: GoalTree, nodeId?: string): void {
    if (!this.workspaceBus) {
      return;
    }
    const feedback = buildGoalNarrativeFeedback(tree, task.prompt);
    // Round 10 #4: the narrative IS the request, reworded. It used to name only
    // a nodeId, so the monitor bridge could deliver it to the right portal
    // profile only while it still remembered that node — and a large DAG or a
    // busy process made it forget. The scope the board was emitted under travels
    // with every narrative instead, which is the same scope beginGoalExecution
    // gives monitor:dag_init (monitorScope for a sub-goal joining a parent
    // episode, else the conversation scope).
    const scope = this.goalBoardScope(task);
    this.workspaceBus.emit("progress:narrative", {
      ...(nodeId ? { nodeId } : {}),
      ...(scope ? { conversationId: scope } : {}),

      narrative: feedback.narrative,
      lang: feedback.language,
      milestone: feedback.milestone,
    });
  }

  private buildGoalProgressSignal(task: Task, tree: GoalTree, updated = false): TaskProgressSignal {
    const feedback = buildGoalNarrativeFeedback(tree, task.prompt);
    return {
      kind: "goal",
      message: updated
        ? `Goal progress updated: ${feedback.milestone.current}/${feedback.milestone.total} ${feedback.milestone.label}`
        : `Goal plan ready: ${feedback.milestone.total} ${feedback.milestone.label}`,
      userSummary: feedback.narrative,
    };
  }

  private buildKickoffProgressSignal(task: Task): TaskProgressSignal {
    const isTurkish = TURKISH_HINT_RE.test(task.prompt);
    return {
      kind: "analysis",
      message: "Task started",
      userSummary: isTurkish
        ? "Aşama: inceleme. Son aksiyon: ilgili kanıtlar üzerinde hızlı bir ilk tarama başlattım. Sıradaki adım: ilk somut müdahale noktasını çıkaracağım."
        : "Stage: inspection. Last action: I started a quick first pass over the relevant evidence. Next: I'll line up the first concrete intervention point.",
    };
  }

  private getConversationScope(task: Pick<Task, "chatId" | "conversationId">): string {
    return resolveConversationScope(task.chatId, task.conversationId);
  }

  /**
   * The scope a goal's board goes out under: the parent episode's for a
   * sub-goal joining it, else the task's conversation. Its narrative and its
   * canvas quote the request, so they name this scope too.
   */
  private goalBoardScope(task: Task): string {
    return task.monitorScope?.trim() || this.getConversationScope(task);
  }

  /**
   * An aborted run reached a terminal early-return. Decide whether the abort was a
   * genuine user `/cancel` (stay silent — the user already knows) or the inactivity
   * WATCHDOG firing (the task hung with no progress). In the watchdog case we MUST
   * emit a terminal `block`, otherwise no `task:blocked`/`task:failed` event is
   * raised, the chat never receives an answer, and the task is stuck "executing"
   * forever (BUG#7 — silent data loss).
   *
   * `externalSignal` is the un-timed external cancel signal; if IT is aborted the
   * user cancelled. If only the combined `signal` is aborted, the watchdog fired.
   * Returns `true` if a watchdog terminal was emitted (so `requestFailed` should be
   * set by the caller); `false` for a genuine cancel (caller stays silent).
   */
  /**
   * Persist the settle-time test verdict on the Task row.
   *
   * Audited 2026-09-02: when NEITHER path found a test line the settle wrote
   * NOTHING, so `verification_json` stayed NULL and the campaign report could
   * not tell "the suite was never run" from "the verdict never reached
   * storage" — both are an absent row, and only one of them is a finding. A
   * run that WROTE files and observed no test run now records that as data,
   * naming the scope it measured (how many files it wrote). A run that wrote
   * nothing makes no claim about tests: its row exists only to carry what
   * else was measured — a dead Unity link, or how the run ended.
   *
   * The row is deliberately `testsGreen: undefined` — it is the ABSENCE of a
   * test run, never a pass. The campaign's red gate (testsGreen === false) and
   * its delivery gate (testsGreen === true) both stay untouched by it, so the
   * live GDD→sprint→delivery path gets no stricter than the sprint's own scope.
   */
  private recordTestVerdict(
    taskId: TaskId,
    verdict: ReturnType<typeof deriveTestVerdict>,
    filesWritten: number,
    integrity?: TaskRunIntegrity,
  ): void {
    const base: ReturnType<typeof deriveTestVerdict> | undefined =
      verdict.testsGreen !== undefined
        ? verdict
        : filesWritten > 0
          ? { ...verdict, testsGreen: undefined, detail: `no test run observed (${filesWritten} file(s) written)` }
          // A dead Unity link is evidence even when the run wrote nothing and
          // ran no test — that is exactly the run it stops (audited 2026-09-06).
          // So is how the run ended: a stuck run that wrote nothing is still
          // a stuck run.
          : verdict.assetSourcingBlind !== undefined || integrity !== undefined
            ? { ...verdict, testsGreen: undefined, detail: "no test run observed" }
            : undefined;
    if (!base) return;
    const row = integrity === undefined ? base : { ...base, runIntegrity: integrity };
    (this.taskManager as { setVerification?: (id: string, v: typeof row) => void })
      .setVerification?.(taskId, row);
  }

  private settleWatchdogAbortIfHung(
    task: Task,
    externalSignal: AbortSignal | undefined,
    abortReason?: unknown,
  ): boolean {
    // A genuine external cancel: the user asked to stop. Stay silent.
    if (!externalSignal || externalSignal.aborted) {
      return false;
    }
    if (!this.taskManager) {
      return false;
    }
    // A REAPER abort: the reaper already wrote the honest terminal (fail +
    // the keep-alive's "Auto-retry N/10" marker) before the abort rejected
    // this run. Audited 2026-09-02: this path then block()ed "The task was
    // stopped before it finished (Reaped: …)" over that marker — the restart
    // re-arm no longer matched the row, and the retry prompt quoted reaper
    // machinery as the "last known checkpoint". The terminal is written; the
    // run still counts as failed for the monitor.
    if (this.reapedInflight.delete(String(task.id))) {
      getLogger().info("Reaped task settled — the reaper's terminal stands, watchdog terminal withheld", {
        taskId: task.id,
        reason: abortReason instanceof Error ? abortReason.message : String(abortReason ?? ""),
      });
      return true;
    }

    // The combined signal aborted for a reason that is not the user. That is
    // USUALLY the inactivity watchdog, but this branch used to assert it
    // unconditionally and tell the user their task "made no progress" — advice
    // to split the request that is actively wrong when the cause was something
    // else. Measured on a real run: the task executed a tool and two LLM calls
    // in the four seconds before it was blocked, and its last progress update
    // was 2.5 minutes earlier, well inside the 10-minute inactivity window.
    //
    // The reason is now logged (nothing recorded it before, which is why that
    // run could not be explained) and the message only claims stalling when the
    // abort really came from the inactivity timer.
    const reasonText = abortReason instanceof Error ? abortReason.message : String(abortReason ?? "");
    const stalled = /made no progress/i.test(reasonText);
    getLogger().warn("Task aborted without a user cancel", {
      taskId: task.id,
      reason: reasonText || "(no reason recorded)",
      classifiedAs: stalled ? "inactivity-watchdog" : "other",
    });

    const isTurkish = TURKISH_HINT_RE.test(task.prompt);
    const message = stalled
      ? (isTurkish
        ? "Görev ilerleme kaydetmeden takıldı, bu yüzden durduruldu. Lütfen tekrar deneyin ya da isteği daha küçük adımlara bölün."
        : "The task stalled without making progress, so it was stopped. Please try again or break the request into smaller steps.")
      : (isTurkish
        ? `Görev tamamlanmadan durduruldu${reasonText ? ` (${reasonText})` : ""}. Yapılan değişiklikler korundu.`
        : `The task was stopped before it finished${reasonText ? ` (${reasonText})` : ""}. Any changes it made have been kept.`);
    // THE SYSTEM'S OWN INTERRUPTION, stamped: a downstream reader exempts a
    // shutdown from its budgets, and it decided that by looking for the WORD
    // in the task's output — which a game defect can carry (Codex 2026-09-12
    // AD#14). Only an abort whose reason IS the shutdown is stamped.
    this.taskManager.block(
      task.id,
      reasonText === SHUTDOWN_ABORT_REASON ? markSystemInterruption(message) : message,
    );
    return true;
  }

  private async resolveTopLevelAdmission(params: {
    task: Task;
    taskOrchestrator: IOrchestrator;
    signal: AbortSignal;
    onProgress: (message: TaskProgressUpdate) => void;
    workspaceLease?: ManagedWorkspaceLease;
  }): Promise<TopLevelAdmissionResult> {
    const { task, taskOrchestrator, signal, onProgress, workspaceLease } = params;
    const fallbackDecision: SupervisorAdmissionDecision = {
      path: "direct_worker",
      reason: "unavailable",
    };

    if (task.supervisorMode === "off" && !task.goalTree) {
      return {
        decision: { path: "direct_worker", reason: "supervisor_off" },
        supervisorGoalStartedAt: 0,
      };
    }

    const supervisorCapableOrchestrator = taskOrchestrator as IOrchestrator & {
      evaluateSupervisorAdmission?: (params: {
        prompt: string;
        chatId: string;
        channelType?: string;
        conversationId?: string;
        userId?: string;
        signal?: AbortSignal;
        goalTree?: GoalTree;
        // forceEligibility removed — supervisor complexity gate always applies
        userContent?: string | import("../agents/providers/provider-core.interface.js").MessageContent[] | null;
        attachments?: import("../channels/channel.interface.js").Attachment[];
        taskRunId?: string;
        onUsage?: (usage: { provider: string; inputTokens: number; outputTokens: number }) => void;
        workspaceLease?: ManagedWorkspaceLease;
        nodeWorkspaces?: "per-node";
        onActivated?: (activation: { markdown: string }) => Promise<void> | void;
        reportUpdate?: (markdown: string) => Promise<void> | void;
        onGoalDecomposed?: (goalTree: GoalTree) => void;
        onLiveness?: () => void;
      }) => Promise<SupervisorAdmissionDecision>;
    };

    if (typeof supervisorCapableOrchestrator.evaluateSupervisorAdmission !== "function") {
      return {
        decision: fallbackDecision,
        supervisorGoalStartedAt: 0,
      };
    }

    let lastSupervisorSummary = "";
    let supervisorGoalTree: GoalTree | undefined;
    let supervisorGoalStartedAt = 0;
    const emitSupervisorProgress = (summary: string): void => {
      const normalized = summary.trim();
      if (!normalized || normalized === lastSupervisorSummary) {
        return;
      }
      lastSupervisorSummary = normalized;
      onProgress({
        kind: "goal",
        message: "Supervisor update",
        userSummary: normalized,
      });
    };

    const decision = await supervisorCapableOrchestrator.evaluateSupervisorAdmission({
      prompt: task.prompt,
      chatId: task.chatId,
      channelType: task.channelType,
      conversationId: task.conversationId,
      userId: task.userId,
      signal,
      goalTree: task.goalTree,
      // Do NOT bypass the supervisor complexity gate — let the orchestrator's
      // shouldActivateSupervisor() always apply. Previously forceEligibility was
      // set here which caused every decomposable prompt to skip the complexity
      // threshold, routing simple messages through the full supervisor pipeline.
      userContent: task.userContent,
      attachments: task.attachments,
      taskRunId: task.id,
      onUsage: this.buildUsageRecorder(task),
      workspaceLease,
      ...(task.workspacePolicy ? { workspacePolicy: task.workspacePolicy } : {}),
      // Only an executor that can mint leases may promise one per node: the
      // bridge hands such a node NO lease and runWorkerEnvelope takes one off
      // the project root (see nodeParallelism / the execute-node bridge).
      ...(this.workspaceLeaseManager && task.workspacePolicy !== "none" ? { nodeWorkspaces: "per-node" as const } : {}),
      onGoalDecomposed: (goalTree: GoalTree) => {
        supervisorGoalTree = goalTree;
        supervisorGoalStartedAt = Date.now();
        this.beginGoalExecution(task, goalTree, onProgress);
      },
      // Every supervisor node transition re-arms the inactivity watchdog. The
      // path otherwise only reports at planning milestones, so a wave running
      // tools for twenty minutes looked identical to a hung task.
      onLiveness: () => onProgress({ kind: "heartbeat", message: "" } as TaskProgressUpdate),
      onActivated: (activation) => {
        emitSupervisorProgress(normalizeSupervisorProgressMarkdown(activation.markdown));
      },
      reportUpdate: (markdown) => {
        emitSupervisorProgress(normalizeSupervisorProgressMarkdown(markdown));
      },
    });
    return {
      decision,
      supervisorGoalTree,
      supervisorGoalStartedAt,
    };
  }

  private beginGoalExecution(
    task: Task,
    goalTree: GoalTree,
    onProgress: (message: TaskProgressUpdate) => void,
  ): void {
    const logger = getLogger();
    this.taskManager?.attachGoalRoot?.(task.id, String(goalTree.rootId));
    onProgress(this.buildGoalProgressSignal(task, goalTree));
    this.emitGoalNarrative(task, goalTree);
    this.emitGoalCanvasSnapshot(task, goalTree);

    const conversationScope = this.getConversationScope(task);
    // Whole-goal monitor unit: a sub-goal task's decomposition grows the PARENT
    // episode (task.monitorScope) so it lands as nodes on the one whole-goal DAG.
    const monitorScope = task.monitorScope?.trim() || undefined;
    const emittedScope = monitorScope ?? conversationScope;
    if (this.monitorLifecycle) {
      this.monitorLifecycle.goalDecomposed(conversationScope, goalTree, monitorScope);
    } else if (this.workspaceBus) {
      this.workspaceBus.emit("monitor:dag_init", goalTreeToDagPayload(goalTree, emittedScope));
    }

    if (this.daemonEventBus) {
      this.daemonEventBus.emit("goal:started", {
        rootId: goalTree.rootId,
        taskDescription: goalTree.taskDescription,
        conversationId: emittedScope,
        nodeCount: goalTree.nodes.size - 1,
        timestamp: Date.now(),
      });
    }

    if (this.goalStorage) {
      try {
        this.goalStorage.upsertTree(goalTree, "executing");
      } catch (e) {
        logger.debug("Goal tree initial persistence failed", {
          error: e instanceof Error ? e.message : String(e),
        });
      }
    }
  }

  private buildGoalCanvasSummary(
    task: Task,
    goalTree: GoalTree,
    statusLine?: string,
  ): WorkspaceEventMap["canvas:agent_draw"]["shapes"][number] {
    const feedback = buildGoalNarrativeFeedback(goalTree, task.prompt);
    const lines = [
      truncateCanvasText(goalTree.taskDescription, 96),
      "",
      `Progress: ${feedback.milestone.current}/${feedback.milestone.total} ${feedback.milestone.label}`,
      feedback.narrative,
    ];

    if (statusLine) {
      lines.push("", statusLine);
    }

    return {
      id: goalCanvasSummaryShapeId(String(goalTree.rootId)),
      type: "note-block",
      position: { x: GOAL_CANVAS_SUMMARY_X, y: GOAL_CANVAS_SUMMARY_Y },
      props: {
        w: GOAL_CANVAS_SUMMARY_WIDTH,
        h: GOAL_CANVAS_SUMMARY_HEIGHT,
        color: "#7dd3fc",
        content: lines.join("\n"),
      },
    };
  }

  private buildGoalCanvasPositions(goalTree: GoalTree): Map<string, { x: number; y: number }> {
    const nodesByDepth = new Map<number, GoalNode[]>();
    for (const node of goalTree.nodes.values()) {
      if (String(node.id) === String(goalTree.rootId)) {
        continue;
      }
      const bucket = nodesByDepth.get(node.depth) ?? [];
      bucket.push(node);
      nodesByDepth.set(node.depth, bucket);
    }

    const positions = new Map<string, { x: number; y: number }>();
    for (const [depth, nodes] of [...nodesByDepth.entries()].sort((left, right) => left[0] - right[0])) {
      nodes.sort((left, right) => left.task.localeCompare(right.task));
      const centeredOffset = ((nodes.length - 1) * GOAL_CANVAS_ROW_GAP) / 2;
      nodes.forEach((node, index) => {
        positions.set(String(node.id), {
          x: GOAL_CANVAS_SUMMARY_X + (depth * GOAL_CANVAS_COLUMN_GAP),
          y: GOAL_CANVAS_SUMMARY_Y + (index * GOAL_CANVAS_ROW_GAP) - centeredOffset,
        });
      });
    }

    return positions;
  }

  private buildGoalCanvasNodeShape(
    node: GoalNode,
    position: { x: number; y: number } | undefined,
  ): WorkspaceEventMap["canvas:agent_draw"]["shapes"][number] {
    return {
      id: goalCanvasNodeShapeId(String(node.id)),
      type: "task-card",
      ...(position ? { position } : {}),
      props: {
        w: GOAL_CANVAS_CARD_WIDTH,
        h: GOAL_CANVAS_CARD_HEIGHT,
        title: truncateCanvasText(node.task),
        status: mapGoalNodeCanvasStatus(node),
        priority: mapGoalNodeCanvasPriority(node),
      },
    };
  }

  private emitGoalCanvasSnapshot(task: Task, goalTree: GoalTree): void {
    if (!this.workspaceBus) {
      return;
    }

    const positions = this.buildGoalCanvasPositions(goalTree);
    this.workspaceBus.emit("canvas:agent_draw", {
      action: "draw",
      intent: "goal_execution_board",
      autoSwitch: false,
      layout: "flow",
      conversationId: this.goalBoardScope(task),
      shapes: [
        this.buildGoalCanvasSummary(task, goalTree),
        ...[...goalTree.nodes.values()]
          .filter((node) => String(node.id) !== String(goalTree.rootId))
          .map((node) => this.buildGoalCanvasNodeShape(node, positions.get(String(node.id)))),
      ],
    });
  }

  private completeGoalExecution(
    task: Task,
    goalTree: GoalTree,
    durationMs: number,
    successCount: number,
  ): void {
    const logger = getLogger();
    if (this.goalStorage) {
      try {
        this.goalStorage.updateTreeStatus(goalTree.rootId, "completed");
      } catch (e) {
        logger.debug("Goal tree completion persistence failed", {
          error: e instanceof Error ? e.message : String(e),
        });
      }
    }

    if (this.daemonEventBus) {
      this.daemonEventBus.emit("goal:complete", {
        // The owner, so the notification reaches the chat that started it (plan 2.9).
        ...(task.chatId ? { chatId: task.chatId } : {}),
        ...(task.channelType ? { channelType: task.channelType } : {}),
        rootId: goalTree.rootId,
        taskDescription: goalTree.taskDescription,
        durationMs,
        successCount,
        failureCount: 0,
        timestamp: Date.now(),
      });
    }

    this.workspaceBus?.emit("canvas:agent_draw", {
      action: "update",
      intent: "goal_execution_board",
      autoSwitch: false,
      conversationId: this.goalBoardScope(task),
      shapes: [
        this.buildGoalCanvasSummary(task, goalTree, "Status: completed"),
      ],
    });
  }

  private failGoalExecution(task: Task, goalTree: GoalTree, error: string, failureCount: number): void {
    const logger = getLogger();
    if (this.goalStorage) {
      try {
        this.goalStorage.updateTreeStatus(goalTree.rootId, "failed");
      } catch (e) {
        logger.debug("Goal tree failure persistence failed", {
          error: e instanceof Error ? e.message : String(e),
        });
      }
    }

    if (this.daemonEventBus) {
      this.daemonEventBus.emit("goal:failed", {
        ...(task.chatId ? { chatId: task.chatId } : {}),
        ...(task.channelType ? { channelType: task.channelType } : {}),
        rootId: goalTree.rootId,
        error,
        failureCount,
        timestamp: Date.now(),
      });
    }

    this.workspaceBus?.emit("canvas:agent_draw", {
      action: "update",
      intent: "goal_execution_board",
      autoSwitch: false,
      conversationId: this.goalBoardScope(task),
      shapes: [
        this.buildGoalCanvasSummary(task, goalTree, `Blocked: ${sanitizeError(error, 120)}`),
      ],
    });
  }

  setPhase(_phase: 'planning' | 'acting' | 'observing' | 'reflecting'): void {
    // No-op: direct_goal_execution path removed
  }

  setNodeProgress(_nodeId: string, _current: number, _total: number, _unit: string): void {
    // No-op: direct_goal_execution path removed
  }

  emitSubstep(
    rootId: string,
    nodeId: string,
    substep: {
      id: string;
      label: string;
      status: "active" | "done" | "skipped";
      order: number;
      files?: string[];
    },
  ): void {
    if (this.workspaceBus) {
      this.workspaceBus.emit("monitor:substep", { rootId, nodeId, substep });
    }
  }

  /**
   * Returns true if any tasks are currently running or queued.
   */
  hasRunningTasks(): boolean {
    return this.running > 0 || this.queue.length > 0;
  }

  /**
   * Pause a conversation so its tasks are not picked up by processQueue.
   * Running tasks continue until they naturally complete or abort.
   */
  pauseConversation(conversationKey: string): void {
    this.pausedConversations.add(conversationKey);
  }

  /**
   * Resume a previously paused conversation, allowing its queued tasks
   * to be picked up again.
   */
  resumeConversation(conversationKey: string): void {
    this.pausedConversations.delete(conversationKey);
    this.processQueue();
  }

  /**
   * Returns true if the conversation is currently paused.
   */
  isConversationPaused(conversationKey: string): boolean {
    return this.pausedConversations.has(conversationKey);
  }

  private static readonly MAX_QUEUE_SIZE = 100;

  /**
   * Add a task to the execution queue.
   */
  enqueue(task: Task, signal: AbortSignal, onProgress: (message: TaskProgressUpdate) => void): void {
    if (this.queue.length >= BackgroundExecutor.MAX_QUEUE_SIZE) {
      // Mark the rejected task as failed so it doesn't become orphaned
      const logger = getLogger();
      const errMsg = `Task queue full (max ${BackgroundExecutor.MAX_QUEUE_SIZE}). Try again later.`;
      logger.error("Task queue overflow", { taskId: task.id, queueSize: this.queue.length });
      if (this.taskManager) {
        try { this.taskManager.fail(task.id, errMsg); } catch (e) { logger.debug("Best-effort task fail", { taskId: task.id, error: e instanceof Error ? e.message : String(e) }); }
      }
      throw new Error(errMsg);
    }
    this.queue.push({ task, signal, onProgress });
    try {
      this.processQueue();
    } catch (err) {
      const logger = getLogger();
      logger.error("processQueue failed during enqueue", {
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }

  /**
   * Process the queue, starting tasks up to the concurrency limit.
   */
  private processQueue(): void {
    const logger = getLogger();
    while (this.running < this.concurrencyLimit) {
      const nextIndex = this.findNextRunnableIndex();
      if (nextIndex < 0) {
        return;
      }
      const entry = this.queue.splice(nextIndex, 1)[0]!;
      const conversationKey = getTaskConversationKey(
        entry.task.chatId,
        entry.task.channelType,
        entry.task.conversationId,
      );

      // Skip if already cancelled
      if (entry.signal.aborted) {
        continue;
      }

      this.activeConversations.add(conversationKey);
      this.running++;

      // Combine the external cancel signal with a per-task INACTIVITY watchdog so a
      // hung task cannot block the conversation forever — WITHOUT killing a task
      // that is actively working. A reasoning model (gpt-5.x) can legitimately
      // spend minutes "thinking" on a single step; the previous hard 5-min
      // wall-clock cap aborted such tasks mid-flight ("This operation was aborted")
      // and collapsed the whole provider chain. Instead, abort only after the task
      // has produced NO progress for the inactivity window; every progress update
      // resets the timer. (The streaming stall watchdog independently catches a
      // genuinely dead provider connection during a single LLM call.)
      const inactivityTimeoutMs = this.taskInactivityTimeoutMs;
      const timeoutController = new AbortController();
      this.inflight.set(entry.task.id, timeoutController);
      const onExternalAbort = () => timeoutController.abort();
      entry.signal.addEventListener("abort", onExternalAbort, { once: true });
      let inactivityTimer: ReturnType<typeof setTimeout> | undefined;
      let settling = false;
      const armInactivityTimer = (): void => {
        if (settling) return;
        if (inactivityTimer) clearTimeout(inactivityTimer);
        inactivityTimer = setTimeout(
          () => timeoutController.abort(new Error(`Task made no progress for ${inactivityTimeoutMs}ms`)),
          inactivityTimeoutMs,
        );
      };
      armInactivityTimer();
      // Wrap onProgress so every progress update the task emits resets the window.
      const progressAwareOnProgress = (update: TaskProgressUpdate): void => {
        armInactivityTimer();
        // Liveness heartbeats exist only to re-arm the inactivity window from
        // intra-call stream activity (keepalive/reasoning); they are NOT user-facing
        // and must not reach the channel/UI (audit #8).
        if (typeof update === "object" && update.kind === "heartbeat") return;
        entry.onProgress(update);
      };
      const timedEntry: QueueEntry = {
        ...entry,
        signal: timeoutController.signal,
        onProgress: progressAwareOnProgress,
        // Preserve the un-timed external signal so executeTask can tell a real
        // user /cancel (silent) apart from the inactivity-watchdog abort (must
        // still emit a terminal — BUG#7).
        externalSignal: entry.signal,
        onSettling: () => {
          settling = true;
          if (inactivityTimer) clearTimeout(inactivityTimer);
          inactivityTimer = undefined;
        },
      };

      // Set for every task, campaign or not: a task submitted from inside another one (a retry,
      // a resumed goal, a goal block a run handed off) starts here in that one's context, whose
      // document and run Budget must not carry over (#87: its calls spent the sender's Budget).
      // The run's identity rides with its document: what this task learns records which task
      // learned it and which campaign — measured 2026-10-14, ten instincts had no origin at all.
      withRunProvenance(
        { runId: entry.task.id, ...(entry.task.campaignId === undefined ? {} : { campaignId: entry.task.campaignId }) },
        () => withRunDesignDoc(this.designDocFor(entry.task), () => withRunBudget(null, () => this.executeTask(timedEntry))),
      )
        .catch((err) => {
          // Catch any unhandled rejection that escapes executeTask's own try/catch
          const rawMsg = err instanceof Error ? err.message : String(err);
          logger.error("Unhandled error in executeTask", {
            taskId: entry.task.id,
            error: rawMsg,
          });
          // Best-effort: mark task as failed so it doesn't stay orphaned
          if (this.taskManager) {
            try {
              this.taskManager.fail(
                entry.task.id,
                sanitizeSecrets(rawMsg),
              );
            } catch (e) { getLogger().debug("Task fail cleanup", { taskId: entry.task.id, error: e instanceof Error ? e.message : String(e) }); }
          }
        })
        .finally(() => {
          if (inactivityTimer) clearTimeout(inactivityTimer);
          entry.signal.removeEventListener("abort", onExternalAbort);
          this.inflight.delete(entry.task.id);
          // A reaped run that never reached the watchdog settle (e.g. it
          // completed on its own after the abort) must not leave a stale mark.
          this.reapedInflight.delete(String(entry.task.id));
          this.inflightWorkspacePaths.delete(String(entry.task.id));
          this.activeConversations.delete(conversationKey);
          this.running--;
          try {
            this.processQueue();
          } catch (err) {
            logger.error("processQueue failed in finally callback", {
              error: err instanceof Error ? err.message : String(err),
            });
          }
        });
    }
  }

  private findNextRunnableIndex(): number {
    const shouldDeferDaemonWork = this.taskManager?.hasActiveForegroundTasks?.() ?? false;
    let firstRunnableDaemonIndex = -1;
    for (let index = 0; index < this.queue.length; index += 1) {
      const entry = this.queue[index]!;
      if (entry.signal.aborted) {
        return index;
      }
      const conversationKey = getTaskConversationKey(
        entry.task.chatId,
        entry.task.channelType,
        entry.task.conversationId,
      );
      if (this.pausedConversations.has(conversationKey)) {
        continue;
      }
      if (!this.activeConversations.has(conversationKey)) {
        if (entry.task.origin !== "daemon") {
          return index;
        }
        if (!shouldDeferDaemonWork && firstRunnableDaemonIndex < 0) {
          firstRunnableDaemonIndex = index;
        }
      }
    }
    return firstRunnableDaemonIndex;
  }

  private async executeWorkerRun(
    orchestrator: IOrchestrator,
    params: {
      mode: WorkerRunRequest["mode"];
      prompt: string;
      signal: AbortSignal;
      onProgress: (message: TaskProgressUpdate) => void;
      chatId: string;
      taskRunId: string;
      channelType: string;
      conversationId?: string;
      userId?: string;
      assignedProvider?: string;
      assignedModel?: string;
      attachments?: import("../channels/channel.interface.js").Attachment[];
      userContent?: string | import("../agents/providers/provider-core.interface.js").MessageContent[] | null;
      onUsage?: (usage: { provider: string; inputTokens: number; outputTokens: number }) => void;
      workspaceLease?: Awaited<ReturnType<WorkspaceLeaseManager["acquireLease"]>>;
      workspaceLeaseRetained?: boolean;
      workspacePolicy?: "none";
      supervisorMode?: import("./types.js").BackgroundTaskOptions["supervisorMode"];
      goalContext?: import("./types.js").GoalContext;
      monitorScope?: string;
      /** A supervisor node's slice of the supervisor run's budget (see AgentRunRequest.childBudget). */
      childBudget?: import("../agent-core/control/budget.js").ChildBudget;
    },
  ): Promise<{ output: string; workerResult?: WorkerRunResult }> {
    // The runner seam (cutover Step 5: the V2 spine is THE engine — selectAgentRunner constructs
    // V2AgentRunner over the passed orchestrator's port/gateway and throws a descriptive error if
    // the host lacks the wiring hooks). The runner is built per-call over the PASSED orchestrator
    // (which may be a per-task orchestrator, not this.orchestrator). RunnerMode mirrors the
    // underlying WorkerRunRequest.mode: "delegated" → supervisor-node, anything else → worker;
    // the exact mode is preserved verbatim via request.workerMode.
    const mode: RunnerMode = params.mode === "delegated" ? "supervisor-node" : "worker";
    const runner = selectAgentRunner(orchestrator as unknown as RunnerHostOrchestrator, mode);
    const io: IOStrategy = {
      mode,
      // The V2 bus delivers the closed AgentEvent union to io.onEvent; v1 consumers expect
      // TaskProgressUpdate. agentEventToTaskProgress is THE adapter: narrative signals unwrap
      // verbatim (tool-batch detail), error/capability surface as status, everything else
      // collapses to the liveness heartbeat that re-arms the inactivity watchdog and is filtered
      // from the UI (audit #8). Already-v1-shaped updates (test fakes; the sink contract is still
      // typed TaskProgressUpdate) pass through untouched.
      onEvent: (e) => params.onProgress(agentEventToTaskProgress(e as AgentEvent | TaskProgressUpdate)),
      externalSignal: params.signal,
      // background/worker never delivers to a channel — the string is carried in the result.
      deliverFinal: NOOP_DELIVER_FINAL,
      // visibleSink omitted: background streams silently by design.
    };

    const request: AgentRunRequest = {
      prompt: params.prompt,
      workerMode: params.mode,
      chatId: params.chatId,
      channelType: params.channelType,
      conversationId: params.conversationId,
      userId: params.userId,
      taskRunId: params.taskRunId,
      attachments: params.attachments,
      userContent: params.userContent,
      assignedProvider: params.assignedProvider,
      assignedModel: params.assignedModel,
      workspaceLease: params.workspaceLease,
      workspaceLeaseRetained: params.workspaceLeaseRetained,
      workspacePolicy: params.workspacePolicy,
      supervisorMode: params.supervisorMode,
      goalContext: params.goalContext,
      // Parent-episode rollup scope; see AgentRunRequest.monitorScope. MONITOR-only.
      monitorScope: params.monitorScope,
      onUsage: params.onUsage,
      childBudget: params.childBudget,
    };

    const result = await runner.run(request, io);
    // toWorkerRunResult is a TOTAL projection post-Step-5 (the legacy bare-string path died
    // with V1AgentRunner) — every run yields the byte-identical structured worker view.
    return { output: result.finalText, workerResult: toWorkerRunResult(result) };
  }

  async runWorkerEnvelope(
    orchestrator: IOrchestrator,
    params: {
      mode: WorkerRunRequest["mode"];
      prompt: string;
      signal: AbortSignal;
      onProgress: (message: TaskProgressUpdate) => void;
      chatId: string;
      taskRunId: string;
      channelType: string;
      conversationId?: string;
      userId?: string;
      assignedProvider?: string;
      assignedModel?: string;
      attachments?: import("../channels/channel.interface.js").Attachment[];
      userContent?: string | import("../agents/providers/provider-core.interface.js").MessageContent[] | null;
      onUsage?: (usage: { provider: string; inputTokens: number; outputTokens: number }) => void;
      workspaceLease?: Awaited<ReturnType<WorkspaceLeaseManager["acquireLease"]>>;
      workspaceSourceRoot?: string;
      /** "none" = no lease at all, not even the fallback below (see WorkerExecutionEnvelope). */
      workspacePolicy?: "none";
      supervisorMode?: import("./types.js").BackgroundTaskOptions["supervisorMode"];
      goalContext?: import("./types.js").GoalContext;
      monitorScope?: string;
      childBudget?: import("../agent-core/control/budget.js").ChildBudget;
    },
  ): Promise<{ output: string; workerResult?: WorkerRunResult }> {
    // A task that must edit the real project root (workspacePolicy "none")
    // reaches here with no lease, and the fallback used to hand it one anyway.
    const managedWorkspaceLease = params.workspaceLease ?? (this.workspaceLeaseManager && params.workspacePolicy !== "none"
      ? await this.workspaceLeaseManager.acquireLease({
        label: `${params.mode}-worker-${params.taskRunId}`,
        workerId: params.taskRunId,
        ...(params.workspaceSourceRoot
          ? {
              sourceRoot: params.workspaceSourceRoot,
              forceTempCopy: true,
            }
          : {}),
      })
      : undefined);
    const shouldReleaseLease = !params.workspaceLease && Boolean(managedWorkspaceLease);
    // The reaper's handle on THIS run. A supervisor node's lease is watched
    // under its run id (`${task.id}:${node.id}`), which no task carries: the
    // reaper looked it up in `inflight` (keyed by task id), aborted nothing,
    // and the node flailed on against the vanished directory while the log
    // said it was reaped (tasks-supervisor#4).
    const reapControl = shouldReleaseLease && managedWorkspaceLease ? new AbortController() : undefined;
    const runSignal = reapControl ? AbortSignal.any([params.signal, reapControl.signal]) : params.signal;
    if (reapControl && managedWorkspaceLease) {
      this.inflightWorkspacePaths.set(String(params.taskRunId), managedWorkspaceLease.path);
      this.inflightWorkspaceRuns.set(String(params.taskRunId), reapControl);
    }

    // What publication lost, if anything. A worker whose bytes never reached
    // the project did not do the work, whatever its own result says (Codex
    // 2026-09-11 N#1/M#5).
    let publicationLoss: string | undefined;
    /**
     * What publication DECLINED, as opposed to lost. A worker whose deletions
     * are refused learns nothing today, so it deletes the same files again on
     * every attempt — measured live 2026-09-12 03:27, the same .meta
     * deletions declined sprint after sprint.
     */
    let publicationNote: string | undefined;
    let outcome: { output: string; workerResult?: WorkerRunResult } | undefined;
    try {
      outcome = await this.executeWorkerRun(orchestrator, {
        ...params,
        signal: runSignal,
        workspaceLease: managedWorkspaceLease,
        workspaceLeaseRetained: !shouldReleaseLease,
      });
    } finally {
      if (shouldReleaseLease && managedWorkspaceLease) {
        this.inflightWorkspacePaths.delete(String(params.taskRunId));
        if (this.inflightWorkspaceRuns.get(String(params.taskRunId)) === reapControl) {
          this.inflightWorkspaceRuns.delete(String(params.taskRunId));
        }
        // Commit BEFORE release. release() deletes the lease directory, so
        // skipping this makes the whole lease write-only: the agent edits a
        // temp copy, verifies it, reports success, and the user's project never
        // receives a byte. Measured before this existed — a one-file request
        // wrote Assets/Scripts/Weathervane.cs into
        // <tmp>/strada-workspaces/task-<id>/ and it was deleted on release.
        await Promise.resolve()
          .then(() => managedWorkspaceLease.commit())
          .then((raw) => {
            // Every array read defensively: a commit shape without `failed`
            // used to throw INSIDE this handler, and the catch below then
            // reported a publication failure that never happened.
            const result = {
              ...raw,
              written: raw.written ?? [],
              conflicts: raw.conflicts ?? [],
              removed: raw.removed ?? [],
              failed: raw.failed ?? [],
            };
            this.notifyWorkspaceCommitted(String(params.taskRunId), raw);
            if (result.written.length > 0) {
              getLogger().info("Workspace lease committed", {
                files: result.written.length,
                conflicts: result.conflicts.length,
                deletionsDeclined: result.removed.length,
                deletionsApplied: result.deleted?.length ?? 0,
              });
            }
            if (result.removed.length > 0) {
              getLogger().warn("Workspace lease deletions were not applied — the source keeps files the agent removed", {
                count: result.removed.length,
                removed: result.removed.slice(0, 20),
              });
            }
            if (result.conflicts.length > 0) {
              // Not silent: the agent's version of these files used to be
              // deleted with the workspace; it is now preserved under
              // .strada/lease-conflicts so nothing is lost to a race.
              getLogger().warn("Workspace lease had conflicting files — source kept, agent copy quarantined", {
                conflicts: result.conflicts.slice(0, 20),
                quarantinedUnder: result.conflictsQuarantinedUnder,
              });
            }
            if (result.failed.length > 0) {
              getLogger().warn("Workspace lease commit could not process some files", {
                count: result.failed.length,
                failed: result.failed.slice(0, 20),
              });
            }
            // ONE ADJUDICATOR for both publication paths: each had its own
            // rules, and both accepted a partial publication in which the
            // file the task was about conflicted (Codex 2026-09-12 AE#4).
            const verdict = judgePublication(raw as LeaseCommitResult, recorderOutputIn(managedWorkspaceLease.path, raw.conflicts ?? []));
            if (verdict.loss !== undefined) publicationLoss = verdict.loss;
            if (verdict.note !== undefined) publicationNote = verdict.note;
          })
          .catch((err) => {
            publicationLoss = `the workspace commit threw before the worker's files reached the project (${err instanceof Error ? err.message : String(err)})`;
            getLogger().error("Workspace lease commit failed — the lease is KEPT for salvage", {
              error: err instanceof Error ? err.message : String(err),
            });
          });
        if (publicationLoss !== undefined) {
          // NOT RELEASED. release() deletes the lease directory, and with the
          // commit unfinished those bytes exist nowhere else — the worker's
          // work was discarded and the task still reported success (Codex
          // 2026-09-11 N#1). The boot salvage pass picks up what is left here.
          keepLeaseForSalvage(managedWorkspaceLease, "Workspace lease NOT released — its work has not been published", { workspace: managedWorkspaceLease.path, reason: publicationLoss });
        } else {
          await managedWorkspaceLease.release().catch((err) => {
            getLogger().warn("Workspace lease release failed", { error: err instanceof Error ? err.message : String(err) });
          });
        }
      }
    }
    // A RUN THAT DID NOT PUBLISH DID NOT SUCCEED. The envelope used to return
    // the worker's own "completed" whatever happened to its files, so a task
    // whose bytes never reached the project settled green and its dependents
    // ran against work that was not there (Codex 2026-09-11 N#1).
    const settled = outcome ?? { output: "" };
    // A REAPED RUN DID NOT FINISH, whatever it reports. The V2 runner reads
    // every abort of its external signal as a benign user-cancel and keeps
    // "completed" for a node: the node settled "ok" with artifacts that never
    // landed and its dependents ran against missing work. The caller's own
    // cancel is not a reap; that outcome stays the caller's to settle.
    if (reapControl?.signal.aborted && !params.signal.aborted) {
      const cause = reapControl.signal.reason;
      const reaped = cause instanceof Error ? cause.message : String(cause);
      const lost = publicationLoss === undefined
        ? ""
        : `\n\nPUBLICATION FAILED: ${publicationLoss}. The workspace is kept for salvage.`;
      return {
        ...settled,
        output: `${settled.output}\n\nRUN STOPPED: ${reaped}${lost}`,
        ...(settled.workerResult
          ? { workerResult: { ...settled.workerResult, status: "failed" as const, reason: reaped.slice(0, 300) } }
          : {}),
      };
    }
    if (publicationLoss === undefined) {
      return publicationNote === undefined
        ? settled
        : { ...settled, output: `${settled.output}\n\nPUBLICATION NOTE: ${publicationNote}` };
    }
    return {
      ...settled,
      output: `${settled.output}\n\nPUBLICATION FAILED: ${publicationLoss}. The workspace is kept for salvage.`,
      ...(settled.workerResult
        ? {
            workerResult: {
              ...settled.workerResult,
              status: "failed" as const,
              reason: `publication failed: ${publicationLoss}`.slice(0, 300),
            },
          }
        : {}),
    };
  }

  private async executeTask(entry: QueueEntry): Promise<void> {
    const { task, signal, onProgress, externalSignal } = entry;
    const logger = getLogger();
    const taskOrchestrator = task.orchestrator ?? this.orchestrator;
    // Every tool execution re-arms the inactivity window. `onProgress` here is
    // the wrapped one, so the heartbeat re-arms the watchdog and is filtered
    // before it can reach the user as a message.
    taskOrchestrator.setLivenessCallback?.(() =>
      onProgress({ kind: "heartbeat", message: "" } as TaskProgressUpdate),
    );
    let taskWorkspaceLease: ManagedWorkspaceLease | undefined;
    /** What this task's publication lost, if anything (Codex 2026-09-11 O#1/O#2). */
    let taskPublicationLoss: string | undefined;
    /** Something the person should know while the publication still stands. */
    let taskPublicationNote: string | undefined;

    if (!this.taskManager) {
      logger.error("TaskManager not set on BackgroundExecutor");
      return;
    }

    if (signal.aborted) {
      return;
    }

    // setLivenessCallback only covers the singleton's own tool path. A wave's
    // tools run on worker orchestrator instances (agent-manager, delegation)
    // whose slot is never set; the hub relays their activity by chatId.
    // Measured 2026-08-29: two campaign tasks reaped at exactly 60min with
    // zero heartbeats while workers ran tools the whole time. Subscribed only
    // past the early returns above: the finally below is the one place that
    // unsubscribes, and a return before it left the listener touching the row
    // for the life of the process.
    const unsubscribeLiveness = subscribeTaskLiveness(task.chatId, () => {
      try {
        this.taskManager?.touch?.(task.id);
      } catch { /* liveness must never break the run */ }
    });

    // Update status to executing
    this.taskManager.updateStatus(task.id, TaskStatus.executing);
    onProgress(this.buildKickoffProgressSignal(task));

    const conversationScope = this.getConversationScope(task);
    // Whole-goal monitor unit: a task submitted as a sub-goal of a parent goal carries
    // the parent's monitorScope, so its monitor events JOIN the parent episode (one
    // workspace per whole goal) rather than minting a sibling conversation. A normal
    // top-level task (no override, or override === own scope) is its own whole-goal
    // root and owns episode create + terminal. MONITOR-only — task chatId/session/
    // identity are unchanged.
    const monitorScope = task.monitorScope?.trim() || undefined;
    const isMonitorRootRun = !monitorScope || monitorScope === conversationScope;

    // Monitor lifecycle: emit simple DAG so monitor workspace always shows something
    if (isMonitorRootRun) {
      this.monitorLifecycle?.requestStart(conversationScope, task.prompt);
    } else {
      this.monitorLifecycle?.joinEpisode(conversationScope, task.prompt, monitorScope);
    }

    let requestFailed = false;
    let integrateAfterWriteBack = false;
    /** The integration branches that existed before this run — never merged by it. */
    let integrationBaseline: ReadonlySet<string> | undefined;
    /**
     * A success that is not announced until its files are in the project.
     *
     * `complete()` used to fire here, inside the run, while publication
     * happened in the finally below — so a consumer that acts on
     * `task:completed` (the campaign's own settle handler) saw a green task
     * whose bytes had not landed, and the publication failure arrived as a
     * SECOND terminal afterwards (Codex 2026-09-12 P#6). One terminal, after
     * publication.
     */
    let pendingCompletion: string | undefined;
    /** The goal-tree completion that travels with it. */
    let pendingGoalCompletion: (() => void) | undefined;
    let activeGoalTree: GoalTree | undefined;
    // Hold headroom for this run before any cost is booked, so a run that
    // starts alongside it sees the wallet already committed (D20). Released
    // immediately on cancel and unconditionally in the finally below.
    const reserved = this.reserveRunBudget(task);
    const budgetReservationId = reserved === "refused" ? undefined : reserved;
    const releaseOnCancel = () => this.releaseRunBudget(task);
    if (budgetReservationId) signal.addEventListener("abort", releaseOnCancel, { once: true });
    try {
      if (reserved === "refused") {
        // The wallet cannot carry this run beside what is already in flight: a
        // budget WAIT, not a verdict about the work. The keep-alive re-arms it
        // when the window drains, exactly as for a run the wallet stopped
        // mid-flight (Codex round 8 #1). It has to be TOLD it is a wait:
        // admission counts the run's estimate and the agent's or daemon's
        // sub-limit, the keep-alive's own isGlobalExceeded() counts neither,
        // so a wallet one reservation short read as an ordinary failure —
        // "Auto-retry n/10" every refusal, then "Persistently failing after 10
        // automatic retries" for a mission that never ran (tasks-supervisor#1).
        // Inside the try, so the finally ends the monitor episode and the
        // liveness subscription this run already opened.
        const waiting = `Task not started: the wallet cannot carry this run beside the work already in flight. ${BUDGET_WAIT_MARKER}`;
        getLoggerSafe().warn("A task run was refused for want of budget headroom", { taskId: task.id });
        requestFailed = true;
        // An escalation already wrote the row's outcome; this sentence over it
        // erased the stop (O#14, the same guard the worker path keeps).
        if (!this.scheduleMissionKeepAlive(task, waiting, { budgetWait: true }) && !this.keepAliveEscalated) {
          this.taskManager.block(task.id, waiting);
        }
        return;
      }
      const hasRichInput =
        (task.attachments?.length ?? 0) > 0 ||
        (Array.isArray(task.userContent) && task.userContent.some((block) => block.type !== "text"));
      // supervisorMode "off": one agent, no plan, no task lease. Measured
      // 2026-09-09: the guardian's small compile repair was decomposed into
      // many nodes, and its first node spent its whole budget "extracting"
      // errors that were already in the prompt; the rest were skipped.
      const singleAgent = task.supervisorMode === "off";
      const shouldDecomposeTask = !singleAgent && (this.decomposer?.shouldDecompose(task.prompt) ?? false);
      const shouldAttemptSharedPlanning =
        Boolean(task.goalTree) || (!singleAgent && (Boolean(task.forceSharedPlanning) || shouldDecomposeTask));
      const shouldUseTaskWorkspace =
        task.workspacePolicy !== "none" &&
        (shouldAttemptSharedPlanning || (!hasRichInput && shouldDecomposeTask));
      if (shouldUseTaskWorkspace && this.workspaceLeaseManager) {
        taskWorkspaceLease = await this.workspaceLeaseManager.acquireLease({
          label: `task-${task.id}`,
          workerId: String(task.id),
        });
        this.inflightWorkspacePaths.set(String(task.id), taskWorkspaceLease.path);
      }
      // Before any agent runs: what exists now is not this run's to merge.
      if (!singleAgent) integrationBaseline = await this.snapshotIntegrationBaseline();
      const admission = await this.resolveTopLevelAdmission({
        task,
        taskOrchestrator,
        signal,
        onProgress,
        workspaceLease: taskWorkspaceLease,
      });
      const supervisorDecision = admission.decision;

      if (supervisorDecision.path === "supervisor") {
        const supervisorResult = supervisorDecision.result;
        activeGoalTree = admission.supervisorGoalTree;
        if (admission.supervisorGoalTree) {
          if (supervisorResult.success) {
            // …but not YET. The goal is announced complete with the task, after
            // publication: announcing it here told every watcher the work was
            // done while its files were still in the lease (Codex 2026-09-12
            // Q#8).
            const tree = admission.supervisorGoalTree;
            const elapsed = Date.now() - admission.supervisorGoalStartedAt;
            const succeeded = supervisorResult.succeeded;
            pendingGoalCompletion = () => { this.completeGoalExecution(task, tree, elapsed, succeeded); };
          } else {
            this.failGoalExecution(
              task,
              admission.supervisorGoalTree,
              supervisorResult.partial ? "Goal execution blocked" : "Goal execution failed",
              supervisorResult.failed + supervisorResult.skipped,
            );
          }
        }

        if (signal.aborted) {
          // Watchdog abort -> emit a terminal so the answer is not silently lost
          // (BUG#7); a genuine /cancel stays silent.
          if (this.settleWatchdogAbortIfHung(task, externalSignal, signal.reason)) {
            requestFailed = true;
          }
          return;
        }

        // The settle logging on the worker path did not cover this one, and
        // this is the path a supervised run takes. Measured 2026-08-21: a run
        // whose agent wrote "I got blocked so we can move forward together"
        // was recorded completed, failed:false, and nothing said which node
        // reported what.
        getLogger().info("Task settling", {
          taskId: task.id,
          route: "supervisor",
          success: supervisorResult.success,
          partial: supervisorResult.partial,
          nodes: supervisorResult.totalNodes,
          succeeded: supervisorResult.succeeded,
          failed: supervisorResult.failed,
          // Read beside `failed`, which includes these: a node that stopped on
          // a question and a node that hit a compiler error both landed in the
          // same number, and they call for opposite responses.
          blocked: supervisorResult.blocked,
          skipped: supervisorResult.skipped,
          // The tally says how many; this says which, and why. Without it a run
          // that ends "4 of 5 failed" cannot be acted on at all.
          outcomes: summariseNodeOutcomes(supervisorResult.nodeResults),
        });

        try {
          // Mechanical test verdict from what the tools actually printed —
          // rides on the Task row so settle-side consumers (campaign green
          // gate) stop judging prose.
          const verdict = deriveTestVerdict(
            supervisorResult.nodeResults.flatMap((n) =>
              n.toolResults.map((tr) => ({
                content: String(tr.content ?? ""),
                isError: tr.isError,
                toolName: typeof tr.metadata?.["toolName"] === "string" ? (tr.metadata["toolName"] as string) : undefined,
              })),
            ),
          );
          // The verifier's report rides on the result once the supervisor
          // returns it; read structurally until then.
          const notVerified = (supervisorResult as { verification?: { notVerified?: unknown } })
            .verification?.notVerified;
          this.recordTestVerdict(
            task.id,
            verdict,
            new Set(supervisorResult.nodeResults.flatMap((n) => n.artifacts.map((a) => a.path))).size,
            runIntegrityOfNodes(
              supervisorResult.nodeResults,
              typeof notVerified === "number" ? notVerified : undefined,
            ),
          );
        } catch { /* verdict carriage is best-effort */ }
        try {
          const touched = [...new Set(
            supervisorResult.nodeResults.flatMap((n) => n.artifacts.map((a) => a.path)),
          )];
          this.devKnowledgeCompletionHook?.({
            goal: task.prompt,
            success: supervisorResult.success,
            reason: supervisorResult.success ? undefined : `nodes failed:${supervisorResult.failed} blocked:${supervisorResult.blocked}`,
            taskRunId: task.id,
            touchedFiles: touched,
            iterationsUsed: supervisorResult.totalNodes,
            errorCount: supervisorResult.failed + supervisorResult.blocked,
          });
        } catch { /* note write is best-effort */ }

        if (supervisorResult.success) {
          pendingCompletion = supervisorResult.output;
          // Delivery includes INTEGRATION: worktree workers cannot merge to
          // main (the source worktree owns the ref), so the executor does it
          // at the source root, after a successful run. Measured 2026-08-24:
          // milestone branches piled up unmerged and the user had to ask why
          // the system "didn't merge it itself". It runs in the finally, AFTER
          // the lease write-back: measured 2026-09-07, a failed merge attempt
          // rewrote a large share of the project's files just before the
          // commit, and the commit read every one of them as "the user
          // changed it", so the run's own files were quarantined and never
          // reached the project.
          integrateAfterWriteBack = true;
          return;
        }
        if (supervisorResult.partial && !admission.supervisorGoalTree?.rootId) {
          requestFailed = true;
          this.taskManager.block(task.id, supervisorResult.output);
          // No tree ever formed — decomposition itself failed (measured
          // 2026-08-26: an all-provider cooldown storm failed the planning
          // LLM call, the task settled partial with zero nodes, and parked
          // forever: no tree to resume, and this return path never reached
          // the mission keep-alive). A planning-stage outage is a
          // mission-level retry, on the slow clock.
          this.scheduleMissionKeepAlive(task, supervisorResult.output || "supervisor run failed before planning");
          return;
        }
        // A FULL failure is exactly where replaying the same tree changes
        // nothing. It went straight to the keep-alive, which resubmits the
        // SAME prompt against the SAME goal tree: measured live 2026-09-12,
        // successive tasks carried the identical prompt and goal root for
        // hours (Codex 2026-09-12 R#2). The partial branch
        // already has the right decision — retry once, then REPLAN when
        // nothing completed, then escalate — so a full failure takes it too.
        // The block itself is written there, once the next step is known.
        if (admission.supervisorGoalTree?.rootId) {
          requestFailed = true;
          this.autoResumeBlockedGoal(
            task,
            admission.supervisorGoalTree,
            supervisorResult.succeeded,
            summariseNodeOutcomes(supervisorResult.nodeResults),
            supervisorResult.output,
          );
          return;
        }
        // Mission keep-alive BEFORE terminal fail: only budget/cap may stop a
        // user-origin mission; provider blinks and node failures feed back in.
        if (this.scheduleMissionKeepAlive(task, supervisorResult.output || "supervisor run failed")) {
          return;
        }
        requestFailed = true;
        this.taskManager.fail(task.id, supervisorResult.output);
        return;
      }

      if (signal.aborted) {
        if (this.settleWatchdogAbortIfHung(task, externalSignal, signal.reason)) {
          requestFailed = true;
        }
        return;
      }

      const result = await this.runWorkerEnvelope(taskOrchestrator, {
        mode: "background",
        prompt: task.prompt,
        signal,
        onProgress,
        chatId: task.chatId,
        taskRunId: task.id,
        channelType: task.channelType,
        conversationId: task.conversationId,
        userId: task.userId,
        attachments: task.attachments,
        userContent: task.userContent,
        onUsage: this.buildUsageRecorder(task),
        workspaceLease: taskWorkspaceLease,
        ...(task.workspacePolicy ? { workspacePolicy: task.workspacePolicy } : {}),
        supervisorMode: "off",
      });

      if (signal.aborted) {
        // Already cancelled -- don't overwrite the cancelled status. But if the
        // INACTIVITY watchdog (not a user /cancel) aborted, emit a terminal so the
        // result isn't silently dropped and the task isn't stuck "executing" (BUG#7).
        if (this.settleWatchdogAbortIfHung(task, externalSignal, signal.reason)) {
          requestFailed = true;
        }
        return;
      }

      // How a run ended is the one thing a caller needs to decide whether the
      // work is done — and it was never written down. Measured 2026-08-20: a
      // run whose provider stopped responding was recorded "Task completed",
      // and the log held nothing to say whether that came from a worker
      // reporting success or from the fallthrough below.
      getLogger().info("Task settling", {
        taskId: task.id,
        workerStatus: result.workerResult?.status ?? "(no worker result)",
        reason: result.workerResult?.reason ?? "(none)",
        outputLength: result.output?.length ?? 0,
      });

      try {
        const verdict = deriveTestVerdict(
          (result.workerResult?.toolTrace ?? []).map((t) => ({ content: t.summary, isError: !t.success, toolName: t.toolName })),
        );
        this.recordTestVerdict(
          task.id,
          verdict,
          new Set(result.workerResult?.touchedFiles ?? []).size,
          // No worker result means the run reported nothing to read.
          result.workerResult ? runIntegrityOfRun(result.workerResult) : undefined,
        );
      } catch { /* verdict carriage is best-effort */ }
      try {
        this.devKnowledgeCompletionHook?.({
          goal: task.prompt,
          success: result.workerResult ? result.workerResult.status === "completed" : true,
          reason: result.workerResult?.reason,
          taskRunId: task.id,
          touchedFiles: result.workerResult?.touchedFiles ?? [],
          iterationsUsed: result.workerResult?.toolTrace?.length ?? 0,
          errorCount: result.workerResult?.status === "completed" ? 0 : 1,
        });
      } catch { /* note write is best-effort */ }

      if (result.workerResult && result.workerResult.status === "failed") {
        // Mission keep-alive BEFORE terminal fail, exactly as the supervisor
        // branch does. Audited 2026-09-02: this direct-worker branch went
        // straight to fail(), so a provider blink on a mission admitted
        // direct_worker (busy/low_complexity/supervisor_error) killed it dead —
        // a "failed" row is invisible to both reapers and the restart re-arm.
        if (this.scheduleMissionKeepAlive(task, result.workerResult.reason ?? result.output ?? "worker failed")) {
          return;
        }
        requestFailed = true;
        this.taskManager.fail(
          task.id,
          terminalMessage(result.workerResult.reason, result.output, "Task failed"),
        );
        return;
      }

      if (result.workerResult && result.workerResult.status === "blocked") {
        const blockedMessage = terminalMessage(result.workerResult.reason, result.output, "Task blocked");
        // A BLOCK IS NOT ALWAYS A QUESTION. "blocked:provider_unavailable" is a
        // transient stop, and this branch parked it with no continuation at
        // all: neither the inactivity watchdog nor the executing-task reaper
        // looks at a blocked row, so only a restart or a person could move it
        // (Codex 2026-09-11 M#1). Indefinite parking is for a run that is
        // actually waiting on someone.
        if (!AWAITS_A_PERSON_RE.test(blockedMessage)) {
          // The RESOLVED message, not the bare reason: a reflection that
          // settled "NOT DELIVERED — <unmet condition>" reaches here as reason
          // "blocked", and the keep-alive stored "Transient failure — blocked"
          // with the measured condition gone (Codex 2026-09-17 on e450df2e).
          if (this.scheduleMissionKeepAlive(task, blockedMessage)) {
            return;
          }
          if (this.keepAliveEscalated) {
            // The keep-alive has already written what happened ("MISSION
            // STOPPED — needs you", or a budget wait). Writing the worker's
            // own sentence over it erased the stop, and a restart then
            // re-armed the mission as if nothing had been decided (O#14).
            requestFailed = true;
            return;
          }
        }
        requestFailed = true;
        this.taskManager.block(task.id, blockedMessage);
        return;
      }

      pendingCompletion = result.output;
    } catch (error) {
      if (signal.aborted) {
        // The run threw because it was aborted. A user /cancel stays silent; the
        // inactivity watchdog emits a "no progress" terminal so the answer isn't
        // silently lost and the task doesn't hang "executing" (BUG#7). The raw
        // abort error (e.g. "This operation was aborted") is deliberately NOT
        // surfaced to the user here.
        if (this.settleWatchdogAbortIfHung(task, externalSignal, signal.reason)) {
          requestFailed = true;
        }
        return;
      }

      const errMsg = error instanceof Error ? error.message : String(error);
      const sanitizedErrMsg = sanitizeSecrets(errMsg);
      logger.error("Background task execution error", { taskId: task.id, error: sanitizedErrMsg });
      // The goal tree of the run that threw is failed FIRST — same order as
      // the non-throwing supervisor path — so a keep-alive retry never leaves
      // a tree marked executing in goalStorage with no goal:failed emitted
      // (review of ecdb7691, 2026-09-02). The retry builds its own tree.
      if (activeGoalTree) {
        this.failGoalExecution(task, activeGoalTree, errMsg, 0);
      } else if (task.goalTree) {
        this.failGoalExecution(task, task.goalTree, errMsg, 0);
      }
      // A thrown run ("All providers are in cooldown", a runner throw) is the
      // same transient the supervisor branch feeds back into the keep-alive.
      // Audited 2026-09-02: it went to a bare fail() here, route-independent.
      if (this.scheduleMissionKeepAlive(task, sanitizedErrMsg)) {
        return;
      }
      requestFailed = true;
      this.taskManager.fail(task.id, sanitizedErrMsg);
    } finally {
      // The run is over on EVERY path (completed, failed, blocked, cancelled,
      // thrown): its reservation must not hold headroom a moment longer.
      signal.removeEventListener("abort", releaseOnCancel);
      this.releaseRunBudget(task);
      unsubscribeLiveness();
      // SETTLING (TSK-4/TSK-5): the run is over, so the inactivity watchdog
      // stops, and the lost-workspace reaper forgets the lease — release()
      // below deletes its directory on purpose, and the reaper used to read
      // that as a lost workspace, fail a delivered task and resubmit it.
      entry.onSettling?.();
      this.inflightWorkspacePaths.delete(String(task.id));
      // Only a person's stop, or a reaper that already wrote the terminal,
      // withholds this run's own terminal. Any other abort that lands now
      // (shutdown) must not leave the row executing with nothing recorded.
      const stoppedDuringSettle = (): boolean =>
        (externalSignal ?? signal).aborted || this.reapedInflight.has(String(task.id));
      // Commit BEFORE release — release() deletes the lease directory. This is
      // the task-scoped lease, the one a normal CLI request actually takes; the
      // delegated-run lease below has the same pairing. Missing it here made
      // the whole lease write-only: the agent edited a temp copy, verified it,
      // reported success, and the project never received a byte.
      //
      // Commits UNCONDITIONALLY, including on abort and failure. A `!aborted`
      // guard was tried and reverted: the stall detector aborts a task that
      // stopped making progress, and measured on a real run that had already
      // written its files, the guard threw all of them away. "The user said
      // stop" and "a watchdog gave up" are not the same thing, and the executor
      // cannot cheaply tell them apart here.
      //
      // The asymmetry decides it. Publishing work the user did not want leaves
      // files they can read and delete — recoverable. Withholding work they did
      // want destroys it with no way back — not recoverable. Their own edits
      // are already protected by the conflict check, so publishing cannot
      // clobber anything of theirs.
      if (taskWorkspaceLease) {
        await Promise.resolve()
          .then(() => taskWorkspaceLease!.commit())
          .then((raw) => {
            // Every array read defensively: a commit result without `removed`
            // threw INSIDE this handler and the catch below then reported a
            // publication failure that had not happened.
            const result = {
              ...raw,
              written: raw.written ?? [],
              conflicts: raw.conflicts ?? [],
              removed: raw.removed ?? [],
              failed: raw.failed ?? [],
            };
            this.notifyWorkspaceCommitted(String(task.id), raw);
            if (result.written.length > 0) {
              getLogger().info("Task workspace committed", {
                files: result.written.length,
                conflicts: result.conflicts.length,
                // A commit that adds files and silently declines deletions is
                // not the clean success "files: N, conflicts: 0" reads as.
                // Measured 2026-08-21: an agent deleted a duplicate interface it
                // had just resolved, the deletion was declined, and the next run
                // opened on the CS0101 errors it had already fixed once.
                deletionsDeclined: result.removed.length,
                deletionsApplied: result.deleted?.length ?? 0,
              });
            }
            if (result.removed.length > 0) {
              getLogger().warn("Task workspace deletions were not applied — the project keeps files the agent removed", {
                count: result.removed.length,
                removed: result.removed.slice(0, 20),
              });
            }
            if (result.conflicts.length > 0) {
              getLogger().warn("Task workspace had conflicting files — project kept, agent copy quarantined", {
                conflicts: result.conflicts.slice(0, 20),
                quarantinedUnder: result.conflictsQuarantinedUnder,
              });
            }
            if ((result.failed ?? []).length > 0) {
              getLogger().warn("Task workspace commit could not process some files", {
                count: result.failed.length,
                failed: result.failed.slice(0, 20),
              });
            }
            // THE SAME ADJUDICATOR the worker envelope uses (AE#4): nothing
            // published, a partial publication, an unpreserved conflict and a
            // failed write are all work that did not reach the project.
            const verdict = judgePublication(raw as LeaseCommitResult, recorderOutputIn(taskWorkspaceLease!.path, raw.conflicts ?? []));
            if (verdict.loss !== undefined) taskPublicationLoss = verdict.loss;
            // …AND THE NOTE REACHES THE PERSON TOO. The worker envelope
            // appends it to the output; this path dropped it, so a task whose
            // deletion was declined completed with nothing said (Codex
            // 2026-09-13 AF#14).
            if (verdict.note !== undefined) taskPublicationNote = verdict.note;
          })
          .catch((err) => {
            taskPublicationLoss = `the workspace commit threw before the work reached the project (${err instanceof Error ? err.message : String(err)})`;
            getLogger().error("Task workspace commit failed — the lease is KEPT for salvage", {
              error: err instanceof Error ? err.message : String(err),
            });
          });
      }
      if (taskPublicationLoss !== undefined) {
        // NOT RELEASED, and NOT a completed task. release() deletes the lease
        // directory, and the work exists nowhere else (Codex 2026-09-11 O#1).
        if (taskWorkspaceLease) keepLeaseForSalvage(taskWorkspaceLease, "Task workspace lease NOT released — its work has not been published", { taskId: task.id, reason: taskPublicationLoss });
        // The monitor was told the request succeeded while its files sat in a
        // lease nobody published (Codex 2026-09-12 Q#8).
        requestFailed = true;
        // The goal tree is settled too, as what it is: the work did not land.
        if (activeGoalTree !== undefined && pendingGoalCompletion !== undefined) {
          pendingGoalCompletion = undefined;
          this.failGoalExecution(task, activeGoalTree, `publication failed: ${taskPublicationLoss}`, 0);
        }
        // …and a task that ALREADY reported a terminal outcome does not get a
        // second one; the reason is logged above either way. A CANCEL is a
        // terminal outcome too: the failure branch did not check it, so a
        // cancelled task was failed over its own cancellation (Codex
        // 2026-09-12 S#3).
        if (pendingCompletion !== undefined && !stoppedDuringSettle()) {
          try {
            this.taskManager.fail(task.id, `PUBLICATION FAILED: ${taskPublicationLoss}. The workspace is kept for salvage.`);
          } catch { /* the task may already be terminal */ }
        }
      } else {
        await taskWorkspaceLease?.release().catch((err) => {
          getLogger().warn("Task workspace lease release failed", { error: err instanceof Error ? err.message : String(err) });
        });
      }
      // Merging milestone branches on top of work that never landed would
      // publish a half-finished tree under a green branch (Q#8).
      if (integrateAfterWriteBack && taskPublicationLoss === undefined) {
        await this.integrateMilestoneBranches(task, integrationBaseline);
      }
      // THE ONE TERMINAL. It is emitted here, after the lease has published
      // and after integration, so nothing downstream ever sees a completed
      // task whose work is not in the project yet.
      if (pendingCompletion !== undefined && taskPublicationLoss === undefined) {
        // A CANCEL THAT LANDED WHILE THE COMMIT RAN is still a cancel: the
        // completion used to overwrite it unconditionally (Q#8).
        if (stoppedDuringSettle()) {
          getLogger().info("Task was cancelled while its workspace was publishing — no completion recorded", {
            taskId: task.id,
          });
          requestFailed = true;
        } else {
          // A settlement that could not be WRITTEN is not settled: storage
          // blinks, and the run was left executing forever with only a log
          // line to say so (Codex 2026-09-12 Q#8). It is retried.
          const output = taskPublicationNote === undefined
            ? pendingCompletion
            : `${pendingCompletion}\n\nPUBLICATION NOTE: ${taskPublicationNote}`;
          const settle = (attempt: number): void => {
            // Every attempt re-reads the abort: a cancel that lands between
            // two retries is the last word (S#3).
            if (stoppedDuringSettle()) {
              getLogger().info("Task was cancelled before its completion could be recorded", { taskId: task.id });
              return;
            }
            try {
              this.taskManager?.complete(task.id, output);
              pendingGoalCompletion?.();
            } catch (err) {
              getLogger().warn("Task completion could not be recorded after publication", {
                taskId: task.id,
                attempt,
                error: err instanceof Error ? err.message : String(err),
              });
              if (attempt >= 5) return;
              this.schedule(() => settle(attempt + 1), 5_000 * (attempt + 1));
            }
          };
          settle(0);
        }
      }
      // A root task marks its episode terminal; a re-scoped sub-goal task settles ONLY
      // its joined card (joinEpisodeEnd) so it never prematurely terminates the shared
      // parent episode — the whole-goal episode stays open until the ROOT settles.
      if (isMonitorRootRun) {
        this.monitorLifecycle?.requestEnd(conversationScope, requestFailed);
      } else {
        this.monitorLifecycle?.joinEpisodeEnd(conversationScope, requestFailed, monitorScope);
      }
    }
  }

  private buildUsageRecorder(task: Task): ((usage: TaskUsageEvent) => void) | undefined {
    if (!this._unifiedBudgetManager && !this.daemonBudgetTracker) {
      return undefined;
    }

    return (usage) => {
      // Cache-aware pricing: the cached share of the prompt is billed at a
      // fraction of the input rate (Anthropic reads 0.1x, OpenAI 0.5x), and
      // `model` is the CONCRETE model id when routing knows it — attributing
      // spend to the provider name made per-model costs wrong by construction.
      const costUsd = estimateCostWithCache(usage, usage.provider);
      if (costUsd <= 0) {
        return;
      }
      const model = usage.model ?? usage.provider;
      if (this._unifiedBudgetManager) {
        // An agent's task spends the AGENT's allowance (audit 03.5 / D23):
        // recorded as chat, a capped agent could run background work for ever.
        const source = this.budgetSourceOf(task);
        // Booked spend shrinks the run's reservation, so used + outstanding
        // stays exact instead of counting this cost twice (plan 2.12 / D20).
        const reservationId = this.runReservations.get(String(task.id));
        this._unifiedBudgetManager.recordCost(costUsd, source, {
          model,
          tokensIn: usage.inputTokens,
          tokensOut: usage.outputTokens,
          triggerName: task.triggerName,
          ...(task.agentId ? { agentId: task.agentId } : {}),
          ...(reservationId ? { reservationId } : {}),
          // WHAT THIS PIECE OF WORK COST (plan 6.1): recorded against the task
          // and its campaign, so the delivery package can answer with a number
          // instead of saying no ledger attributes a dollar to it.
          taskId: String(task.id),
          ...(task.campaignId ? { campaignId: task.campaignId } : {}),
        });
        return;
      }
      this.daemonBudgetTracker?.recordCost(costUsd, {
        model,
        tokensIn: usage.inputTokens,
        tokensOut: usage.outputTokens,
        triggerName: task.triggerName,
      });
    };
  }

  /** Whose allowance a task's spend lands on (audit 03.5 / D23). */
  private budgetSourceOf(task: Task): "agent" | "daemon" | "chat" {
    return task.agentId ? "agent" : task.origin === "daemon" ? "daemon" : "chat";
  }

  /**
   * Reserve this run's headroom against the wallet (plan 2.12 / audit 03.1 /
   * D20). The task's own estimate wins when it carries one (`estimatedCostUsd`,
   * a soft field — Task has no typed estimate today); otherwise the configured
   * `budget.taskReservationUsd`. Returns undefined when there is no unified
   * manager to reserve against. Never throws: a wallet that cannot be reserved
   * must park the run until durable admission succeeds.
   */
  private reserveRunBudget(task: Task): string | "refused" | undefined {
    const manager = this._unifiedBudgetManager;
    if (!manager) return undefined;
    if (typeof manager.reserveIfAffordable !== "function") return "refused";
    try {
      // CHECK AND RESERVE TOGETHER (Codex round 8 #1): a run that the wallet
      // cannot carry does not start. `undefined` from the manager means
      // refused, which the caller turns into the same budget wait a drained
      // window produces.
      const id = manager.reserveIfAffordable(this.runEstimateUsd(manager, task), this.budgetSourceOf(task), task.agentId);
      if (id === undefined) return "refused";
      this.runReservations.set(String(task.id), id);
      return id;
    } catch (err) {
      getLoggerSafe().warn("Budget reservation could not be taken for a task run — waiting for budget", {
        taskId: task.id,
        error: err instanceof Error ? err.message : String(err),
      });
      return "refused";
    }
  }

  /** What a run of this task reserves: its own estimate, else the configured default. */
  private runEstimateUsd(manager: UnifiedBudgetManager, task: Task): number {
    const own = (task as Task & { estimatedCostUsd?: number }).estimatedCostUsd;
    return typeof own === "number" && Number.isFinite(own) && own > 0
      ? own
      : manager.getTaskReservationUsd();
  }

  /**
   * Is the wallet still closed to this task's next run? Asks what admission
   * asks — the run's estimate against the global limits AND its agent's or
   * the daemon's sub-limit — because a re-check that read only the global
   * total resumed a mission whose start was then refused again, every hour.
   * Throws when the budget cannot be read; the caller treats that as walled.
   */
  private budgetStillWalls(task: Task): boolean {
    const manager = this._unifiedBudgetManager;
    if (!manager) return false;
    if (manager.isGlobalExceeded()) return true;
    if (typeof manager.canSpend !== "function") return false;
    return !manager.canSpend(this.runEstimateUsd(manager, task), this.budgetSourceOf(task), task.agentId);
  }

  /** Release this run's reservation. Idempotent — the second call finds nothing. */
  private releaseRunBudget(task: Task): void {
    const id = this.runReservations.get(String(task.id));
    if (!id) return;
    this.runReservations.delete(String(task.id));
    try {
      this._unifiedBudgetManager?.release(id);
    } catch (err) {
      getLoggerSafe().warn("Budget reservation could not be released", {
        taskId: task.id,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }

  /** Automatic resumes spent per goal root, with the progress each round reached. */
  private readonly autoResumeState = new Map<string, AutoResumeState>();

  /** Mission-level retries spent per chat+prompt chain (survives tree-less failures). */
  private readonly missionRetries = new Map<string, number>();

  /**
   * Tasks whose keep-alive THIS process armed. The boot re-arm is for keep-alives that died
   * with the previous process; one armed here is pending or has already fired, and arming it
   * a second time resubmits a mission whose retry may already have finished.
   */
  private keepAliveArmedHere: Set<string> | null = new Set<string>();

  /**
   * Task ids a reaper aborted THIS tick. The reaper writes the honest terminal
   * (fail + the keep-alive's "Auto-retry N/10" block) synchronously; the
   * aborted run then rejects on a later microtask and reaches executeTask's
   * catch, whose watchdog settle used to block() a second, weaker terminal
   * over the marker (audited 2026-09-02). The settle consumes the entry and
   * stands down.
   */
  private readonly reapedInflight = new Set<string>();

  /** Settlement hook for the dev-knowledge completion note. The route-level
   *  call sites fire when a background task is merely SUBMITTED (planner
   *  state empty → real-work gate rejects), so the one useful note type never
   *  wrote once while the useless verdict notes wrote over and over. Settlement
   *  is where the run's real outcome lives. */
  private devKnowledgeCompletionHook?: (params: {
    goal: string;
    success: boolean;
    reason?: string;
    taskRunId?: string;
    touchedFiles: readonly string[];
    iterationsUsed: number;
    errorCount: number;
  }) => void;

  setDevKnowledgeCompletionHook(hook: NonNullable<BackgroundExecutor["devKnowledgeCompletionHook"]>): void {
    this.devKnowledgeCompletionHook = hook;
  }

  /**
   * Mission keep-alive: a failed supervisor run on a USER-origin mission is
   * resubmitted automatically on an exponential backoff until it succeeds,
   * the budget runs out, or the retry cap is hit — whichever comes first.
   * Every state change is announced on the channel; the final escalation is
   * a visible report naming the blocker, never a silent row.
   * Returns true when a retry was scheduled (caller must NOT also fail()).
   */
  /**
   * The integration branches that exist before a run starts. A branch in this
   * set was not created by the run, so the run's delivery never merges it.
   * Undefined when the source root cannot be read (not a git repo): nothing is
   * then recorded, and nothing is merged.
   */
  private async snapshotIntegrationBaseline(): Promise<ReadonlySet<string> | undefined> {
    const root = this.projectPath;
    if (!root) return undefined;
    try {
      return new Set(await listIntegrationBranches(root));
    } catch {
      return undefined;
    }
  }

  /**
   * Merge delivered milestone/feature branches into the current branch at the
   * source root. Best-effort: a conflicted or non-fast history is left for the
   * person, with the conflict named in the log — never silently dropped.
   *
   * ONLY branches a run of ours created. This used to merge every local
   * `feature/*` and `milestone/*` into whatever the person had checked out —
   * their own work-in-progress branches included — with blocking git calls on
   * the event loop (TSK-3). A branch is now eligible only when it appeared
   * during a run (absent from that run's `baseline`), and never while it is
   * checked out in some worktree (a run still working on it, or the person).
   */
  private async integrateMilestoneBranches(task: Task, baseline: ReadonlySet<string> | undefined): Promise<void> {
    const root = this.projectPath;
    if (!root) return;
    let checkedOut: Set<string>;
    try {
      if (baseline) {
        for (const branch of await listIntegrationBranches(root)) {
          if (!baseline.has(branch)) this.integrationLedger.add(branch);
        }
      }
      if (this.integrationLedger.size === 0) return; // nothing of ours to integrate
      checkedOut = new Set(
        (await gitAtRoot(root, ["worktree", "list", "--porcelain"]))
          .split("\n")
          .filter((line) => line.startsWith("branch refs/heads/"))
          .map((line) => line.slice("branch refs/heads/".length).trim()),
      );
    } catch (e) {
      getLoggerSafe().warn("Milestone integration failed — delivered branches may be left unmerged", {
        task: task.id,
        error: e instanceof Error ? e.message : String(e),
      });
      return;
    }
    // MERGING IS A BULK WRITE. It ran with no lock at all, after the lease
    // publication had released its own, so a merge could interleave with the
    // next publisher's copy-back (Codex 2026-09-12 S#4).
    const { acquireProjectWriteLock } = await import("../common/project-write-lock.js");
    // A short wait: an unmerged branch stays in the ledger and is picked up by
    // the next delivery, while a long wait here holds the settlement path open.
    const lock = await acquireProjectWriteLock(root, { timeoutMs: 15_000 });
    if (!lock.acquired) {
      getLogger().error("Milestone branch integration skipped — the project write lock could not be taken", {
        taskId: task.id,
      });
      return;
    }
    // What the merges bring in reaches the shared code index (lease-code-index.ts):
    // the files that differ between HEAD before and after, once the lock is free.
    let headBefore: string | undefined;
    try {
      const current = (await gitAtRoot(root, ["rev-parse", "--abbrev-ref", "HEAD"])).trim();
      headBefore = (await gitAtRoot(root, ["rev-parse", "HEAD"])).trim();
      const existing = new Set(await listIntegrationBranches(root));
      for (const branch of [...this.integrationLedger].sort()) {
        if (!existing.has(branch)) {
          this.integrationLedger.delete(branch); // deleted since: nothing left to deliver
          continue;
        }
        if (branch === current || checkedOut.has(branch)) continue;
        const ref = `refs/heads/${branch}`;
        // `merge-base --is-ancestor` answers with its EXIT CODE: 0 = already
        // integrated, 1 = not an ancestor = the branch that needs merging.
        // Audited 2026-09-02: treating exit 1 as a thrown failure made `git
        // merge` unreachable and left 100% of deliveries unmerged.
        let probeStatus: unknown = 0;
        try {
          await gitAtRoot(root, ["merge-base", "--is-ancestor", ref, current]);
        } catch (probeErr) {
          probeStatus = (probeErr as { code?: unknown }).code;
          if (probeStatus !== 1) {
            // Not "unmerged" but "could not tell" — say so rather than merging blind.
            getLoggerSafe().warn("Milestone branch merge state could not be determined", {
              branch, task: task.id, status: probeStatus,
              error: (probeErr instanceof Error ? probeErr.message : String(probeErr)).slice(0, 200),
            });
            continue;
          }
        }
        if (probeStatus === 0) {
          this.integrationLedger.delete(branch);
          continue;
        }
        try {
          // No `-X ours`: it resolved every conflicting hunk in favour of the
          // current branch and then logged "Integrated" — a full integration
          // claimed while the milestone's side was silently discarded. A real
          // conflict now fails into the manual-integration path below.
          await gitAtRoot(root, ["merge", "--no-ff", ref, "-m", `integrate ${branch} (post-delivery)`]);
          this.integrationLedger.delete(branch);
          getLoggerSafe().info("Integrated delivered milestone branch", { branch, task: task.id });
        } catch (e) {
          const msg = e instanceof Error ? e.message : String(e);
          getLoggerSafe().warn("Milestone branch needs manual integration (conflict)", {
            branch, task: task.id, error: msg.slice(0, 200),
          });
          try {
            await gitAtRoot(root, ["merge", "--abort"]);
          } catch { /* nothing to abort */ }
        }
      }
    } catch (e) {
      // This used to be a DEBUG "skipped" — invisible at the default log level
      // while delivered work stayed stranded. A failure here is a failure.
      getLoggerSafe().warn("Milestone integration failed — delivered branches may be left unmerged", {
        task: task.id,
        error: e instanceof Error ? e.message : String(e),
      });
    } finally {
      lock.release();
    }
    if (headBefore === undefined) return;
    // The index a lease manager registered for this checkout; none registered (no
    // workspace isolation, no code index) leaves the merged files to the next full index.
    let merged: string[] = [];
    try {
      const headAfter = (await gitAtRoot(root, ["rev-parse", "HEAD"])).trim();
      if (headAfter !== headBefore) merged = await filesChangedBetween(root, headBefore, headAfter);
    } catch (e) {
      getLoggerSafe().warn("Files merged from delivered branches could not be listed — the code index catches up at the next full index", {
        task: task.id,
        error: e instanceof Error ? e.message : String(e),
      });
    }
    await indexChangedFiles(checkoutCodeIndex(root), root, merged, MILESTONE_INTEGRATION);
  }

  /**
   * Settle tasks whose workspace directory no longer exists. The
   * inactivity-based reaper cannot catch these: every rejected tool call
   * still registers as progress, so a task flailing against a deleted lease
   * looks busy forever (measured 2026-08-27: 40+ minutes of path-guard
   * rejections on a sprint task whose lease dir had vanished). Failing
   * with the honest cause routes through mission keep-alive, which
   * resubmits onto a fresh workspace.
   */
  private reapLostWorkspaces(): void {
    if (!this.taskManager) return;
    for (const [taskId, workspacePath] of [...this.inflightWorkspacePaths]) {
      if (existsSync(workspacePath)) continue;
      const reason = `workspace directory is gone: ${workspacePath}`;
      this.inflightWorkspacePaths.delete(taskId);
      if (!this.inflight.has(taskId)) {
        // A run that is not a task this process executes — a supervisor
        // node's own worktree. There is no row to fail (fail() on its run id
        // emitted task:failed for an id that matches nothing): stop the run
        // itself. runWorkerEnvelope settles it failed on this abort — the
        // runner alone would read it as a benign cancel and keep "completed".
        const run = this.inflightWorkspaceRuns.get(taskId);
        this.inflightWorkspaceRuns.delete(taskId);
        getLoggerSafe().warn("Reaping run whose workspace vanished", { runId: taskId, workspacePath, aborted: Boolean(run) });
        if (run && !run.signal.aborted) run.abort(new Error(`Reaped: ${reason}.`));
        continue;
      }
      getLoggerSafe().warn("Reaping task whose workspace vanished", { taskId, workspacePath });
      try {
        const controller = this.inflight.get(taskId);
        if (controller && !controller.signal.aborted) {
          this.reapedInflight.add(String(taskId));
          controller.abort(new Error(`Reaped: ${reason}.`));
        }
        this.taskManager.fail(taskId, `Reaped: ${reason}.`);
      } catch { /* already settled */ }
      const task = this.taskManager.getStatus(taskId);
      if (task) {
        this.scheduleMissionKeepAlive(task as Task, reason);
      }
    }
  }

  /** Executing tasks whose last progress is older than this are considered wedged. */
  private static readonly STUCK_TASK_MS = 60 * 60_000;
  /** Longest a keep-alive trusts one outage horizon before re-measuring it (see scheduleMissionKeepAlive). */
  static readonly COOLDOWN_REPOLL_MS = 15 * 60_000;

  private reapStuckTasks(): void {
    if (!this.taskManager) return;
    const stuck = (this.taskManager.listStuckExecuting?.(BackgroundExecutor.STUCK_TASK_MS) ?? []) as ReadonlyArray<
      import("./types.js").Task
    >;
    for (const task of stuck) {
      // The reaper measures the runs THIS process owns. A row still
      // "executing" from a process that died is not wedged — no process was
      // running it — and startup recovery pauses it so the campaign resubmits
      // without charging an attempt. Measured 2026-09-08 21:11:54: the first
      // reaper tick after a boot (whose stage-runtime was still loading) reaped
      // the previous process's sprint as "no progress signal for 60 minutes",
      // and the campaign charged attempt 2 for a run nobody had been running.
      if (!this.inflight.has(String(task.id))) {
        getLoggerSafe().info("Reaper left a task alone — not executing in this process (recovery owns it)", {
          taskId: task.id,
          updatedAt: new Date(task.updatedAt).toISOString(),
        });
        continue;
      }
      const reason = `no progress signal for ${Math.round(BackgroundExecutor.STUCK_TASK_MS / 60_000)} minutes`;
      getLoggerSafe().warn("Reaping stuck executing task", { taskId: task.id, reason });
      // Queue continuation first: if more work for this chat is already
      // waiting, do not resubmit — the pending task IS the continuation.
      const hasPending = (this.taskManager.listTasks(task.chatId, 10) ?? []).some(
        (t) => t.status === "pending",
      );
      try {
        // Abort the execution FIRST so the promise settles and its `.finally`
        // releases the slot + conversation lock. `fail()` alone only flipped
        // the DB row: the wedged task kept running, `running` stayed elevated
        // forever, and every later task for that chat was starved.
        const controller = this.inflight.get(task.id);
        if (controller && !controller.signal.aborted) {
          // Mark BEFORE aborting: the settle path reads this on the microtask
          // the abort rejection lands on, and must find the reaper's terminal
          // already written rather than write its own over it.
          this.reapedInflight.add(String(task.id));
          controller.abort(new Error(`Reaped: ${reason}.`));
        }
        this.taskManager.fail(task.id, `Reaped: ${reason}.`);
      } catch { /* already settled */ }
      if (!hasPending) {
        this.scheduleMissionKeepAlive(task, reason);
      }
    }
  }

  /**
   * @param opts.spendAttempt false when the caller is not reporting a mission
   *   FAILURE — a process restart, which must not be charged to the ten-retry
   *   failure budget. See the restart handling below.
   * @param opts.budgetWait true when the caller has already measured the
   *   wallet as closed to this run (admission refused it, or a re-check found
   *   it still walled): parked on the budget window, never retried as a failure.
   */
  /**
   * Set when the last keep-alive call ESCALATED — it wrote "MISSION STOPPED"
   * (or a budget wait) as the task's own outcome. A caller that then writes
   * its own block or failure erases the stop, and a restart re-arms a mission
   * whose escalation is no longer on the row (Codex 2026-09-11 O#14).
   */
  private keepAliveEscalated = false;

  private scheduleMissionKeepAlive(
    task: Task,
    reason: string,
    opts?: { spendAttempt?: boolean; budgetWait?: boolean },
  ): boolean {
    this.keepAliveEscalated = false;
    if (!this.taskManager || task.origin !== "user") return false;
    const spendAttempt = opts?.spendAttempt !== false;
    // An ask_user block is a QUESTION awaiting a person, not a failure to
    // retry. Auto-resubmitting would re-ask the same question into the void
    // (measured 2026-08-24): deliver it to the channel and wait.
    if (/ask_user/i.test(reason)) {
      const gateAsk = /gate|repeated|health/i.test(reason);
      const message = gateAsk
        ? "Paused after repeated failures. Reply with guidance (what to change or try) and the work continues from that point."
        : "Paused on a question for you. Reply here with your answer and the work continues from that exact point.";
      try {
        this.taskManager.appendTaskNotice(task.id, message);
      } catch { /* visibility best-effort */ }
      return false;
    }
    // Key on the retry lineage's ROOT id, which is stable across rounds. The
    // old key hashed the prompt — but every retry resubmits with a replay
    // preface prepended, so the key changed each round, the attempt counter
    // reset to 0 forever, and the backoff never grew past its floor. Measured
    // 2026-08-27: a fresh full decomposition every 30–60s, plan file after
    // plan file, cap never reached.
    const key = `mission:${this.lineageRootTaskId(task)}`;
    const attempt = this.missionRetries.get(key) ?? 0;
    // An UNANSWERABLE budget is treated as spent: the predicate reads storage,
    // and letting it throw out of here took the whole keep-alive with it —
    // the mission was left with no appointment at all (Codex 2026-09-12 Q#2).
    let budgetExceeded: boolean;
    try {
      // Called from inside the run's own settle, before its finally releases:
      // the run's own reservation must not read as "the wallet is full" (D20).
      budgetExceeded = opts?.budgetWait === true || (this._unifiedBudgetManager?.isGlobalExceeded({
        ignoreReservationId: this.runReservations.get(String(task.id)),
      }) ?? false);
    } catch (err) {
      getLoggerSafe().warn("Budget could not be read while parking a mission — treating it as exceeded", {
        taskId: task.id,
        error: err instanceof Error ? err.message : String(err),
      });
      budgetExceeded = true;
    }
    let decision = decideMissionKeepAlive(attempt, { budgetExceeded });
    // A RESTART IS NOT A FAILURE, so it cannot be the thing that gives up.
    // Measured live 2026-09-11: three boots (11:54:22, 12:24:51, 12:44:57),
    // each re-arming the same mission, walked the counter 8 → 9 → 10 and the
    // third one escalated — "MISSION STOPPED — needs you … Last blocker:
    // keep-alive re-armed after restart". The mission had not failed once in
    // that hour; the auto-updater restarting the daemon had. Ten restarts now
    // cost no retries, and only a real blocker escalates. Unbounded
    // resubmission is not the alternative risk: the retry fires after the
    // backoff (10 min at the cap), so a process that dies sooner than that
    // never resubmits at all. A BUDGET stop still reports — that one is the
    // product contract, not a verdict about this mission.
    if (decision.action === "report" && !spendAttempt && !budgetExceeded) {
      decision = { action: "retry", attempt, backoffMs: missionRetryBackoffMs(attempt) };
    }

    if (decision.action === "report") {
      this.keepAliveEscalated = true;
      this.missionRetries.delete(key);
      try {
        this.taskManager.appendTaskNotice(
          task.id,
          `MISSION STOPPED — needs you. ${decision.reportReason} Last blocker: ${reason.slice(0, 200)}` +
            // A BUDGET stop is a WAIT, and the next boot has to be able to
            // tell it from a stop that needs a person: the hourly re-check
            // timer dies with the process, and the boot re-arm skips anything
            // that says MISSION STOPPED, so a restart before the window
            // drained lost the mission for good (Codex 2026-09-11 F#7).
            (budgetExceeded ? ` ${BUDGET_WAIT_MARKER}` : ""),
        );
      } catch { /* visibility best-effort */ }
      // A BUDGET stop is a rolling-window condition, not a terminal one: the
      // 24h window drains and the money is back — but the stop used to be
      // one-shot, so a multi-day campaign that tripped the wall at hour 30
      // stayed stopped forever. Re-check hourly and resume when it clears.
      if (budgetExceeded) {
        // …and the row must SAY it is waiting. The caller treats `false` as
        // "not kept alive" and marks the task failed, which the boot re-arm
        // does not look at — so the hourly timer died with the process and a
        // mission that stopped on the budget never came back (Codex
        // 2026-09-11 M#9).
        try {
          this.taskManager.block(
            task.id,
            `Mission parked on the budget window. ${BUDGET_WAIT_MARKER} Last blocker: ${reason.slice(0, 160)}`,
          );
        } catch { /* the notice above still stands */ }
        this.keepAliveArmedHere?.add(String(task.id));
        this.schedule(() => {
          try {
            // EVERY probe on this path can throw — the budget predicate reads
            // storage — and the empty catch below took the last scheduled
            // recovery with it, parking the mission until a restart (Codex
            // 2026-09-12 Q#2). An unanswerable probe re-parks instead.
            let walled: boolean;
            try {
              walled = this.budgetStillWalls(task);
            } catch (err) {
              getLoggerSafe().warn("Budget re-arm could not read the budget — parking the mission again", {
                taskId: task.id,
                error: err instanceof Error ? err.message : String(err),
              });
              walled = true;
            }
            if (walled) {
              // Still walled — re-checks again, as the wait it just measured:
              // re-asking the global total alone read a sub-limit wall as a
              // failure to retry (tasks-supervisor#1).
              this.scheduleMissionKeepAlive(task, reason, { budgetWait: true });
              return;
            }
            getLoggerSafe().info("Budget window drained — resuming stopped mission", { taskId: task.id });
            // A resubmission that returns nothing is not a resumption: the
            // callback used to end there, with the task still carrying the
            // budget-wait block and no timer left (Codex 2026-09-11 O#15).
            // A THROW IS THE SAME OUTCOME AS NOTHING. The null case was
            // handled and a transient storage error still fell into the empty
            // catch below, taking the last scheduled recovery with it (Codex
            // 2026-09-12 P#18).
            let resumed: unknown = null;
            try {
              resumed = this.taskManager?.retryTask(task.id) ?? null;
            } catch (err) {
              getLoggerSafe().warn("Budget re-arm could not resubmit — parking the mission again", {
                taskId: task.id,
                error: err instanceof Error ? err.message : String(err),
              });
            }
            if (!resumed) this.scheduleMissionKeepAlive(task, reason);
          } catch (err) {
            // Nothing on this path may end without another appointment.
            getLoggerSafe().warn("Budget re-arm threw — parking the mission again", {
              taskId: task.id,
              error: err instanceof Error ? err.message : String(err),
            });
            try { this.scheduleMissionKeepAlive(task, reason); } catch { /* the mission is beyond recovery here */ }
          }
        }, 60 * 60_000);
        return true;
      }
      return false;
    }

    this.missionRetries.set(key, spendAttempt ? decision.attempt + 1 : decision.attempt);
    // A retry fired into an all-provider cooldown is a guaranteed burn: the
    // resubmitted task dies in its planning call before doing any work.
    // Measured overnight 2026-08-27: the keep-alive fed doomed decompositions
    // every 30–60s for over an hour while both providers sat cooled. When every
    // tracked provider is cooling, wait out the soonest recovery instead.
    // …but never TRUST that horizon for longer than a re-poll. The wait is
    // computed once from the soonest cooldownUntil — a quota 429 with a
    // next-day reset, or a credential bench, yields hours — and the timer
    // was a single setTimeout, so capacity coming back early (a key rotated,
    // the header wrong, a member recovering on its probe) never woke the
    // mission. Measured 2026-09-10 11:47: a 6.5-minute outage that had
    // cleared by 11:50 scheduled a 28 551 621 ms (7.9 h) retry. Wait at most
    // COOLDOWN_REPOLL_MS, then re-measure; a re-poll that finds the chain
    // still cooling re-parks WITHOUT spending a retry attempt.
    const cooldownWaitMs = this.allProvidersCoolingDownMs();
    const cooldownWaitCapped = cooldownWaitMs > BackgroundExecutor.COOLDOWN_REPOLL_MS;
    const effectiveBackoffMs = Math.max(
      decision.backoffMs,
      Math.min(cooldownWaitMs, BackgroundExecutor.COOLDOWN_REPOLL_MS),
    );
    try {
      // The block TEXT is the only place the attempt count survives a
      // process death (see scheduleKeepAliveRearm), so a re-arm that spends
      // no attempt has to persist the unchanged count explicitly — the
      // "Auto-retry n/m" marker reads as the retry being made, not as the
      // failure budget.
      const shown = Math.min(decision.attempt + 1, MAX_MISSION_RETRIES);
      // The blocker text is a provider's or a worker's words; it may not
      // contain the scheduler's own bookkeeping sentence (Codex E#10).
      const saidReason = (stripRetryMachinery(reason.slice(0, 160)) || reason.slice(0, 160))
        .replace(/failure retries still at \d+\/\d+/gi, "failure retries (redacted)");
      const carry = spendAttempt
        ? ""
        : ` Restart re-arm — failure retries still at ${decision.attempt}/${MAX_MISSION_RETRIES}.`;
      this.taskManager.block(
        task.id,
        `Transient failure — ${saidReason}. Auto-retry ${shown}/${MAX_MISSION_RETRIES} in ~${Math.round(effectiveBackoffMs / 1000)}s.${carry}`,
      );
    } catch { /* block-marking is cosmetic here */ }
    this.keepAliveArmedHere?.add(String(task.id));
    this.schedule(() => {
      // Someone else may have already resubmitted this mission while the
      // backoff ran — the campaign layer reacts to the same settlement on its
      // own clock, and its grace window can expire before this timer fires
      // (measured live 2026-08-28 14:13: campaign resubmit at +90s, this
      // retry at +120s → two tasks writing the same sprint). An ACTIVE task
      // on this chat with the same prompt root IS the mission continuing;
      // a second copy only double-writes the repo.
      // Compare ROOT prompts, not raw prefixes: every replayed task starts
      // with the same 164-char retry preface, so a prefix compare matched all
      // retried missions to each other. The lineage root's prompt is the real
      // mission identity.
      const rootPromptOf = (t: { id: string; prompt: string }): string => {
        try {
          const rootId = (this.taskManager as { findLineageRootId?: (id: string) => string | null })
            .findLineageRootId?.(t.id);
          const root = rootId && rootId !== t.id ? this.taskManager?.getStatus?.(rootId) : null;
          return ((root as { prompt?: string } | null)?.prompt ?? t.prompt).slice(0, 160);
        } catch {
          return t.prompt.slice(0, 160);
        }
      };
      // A CANCELLED tip means someone stopped this mission on purpose — the
      // campaign cancels its lineages when it finishes, and reviving them
      // resubmits work against a project the campaign has already delivered
      // (measured live 2026-09-03: revivals after delivery, each able to write
      // to the project the user was inspecting).
      // A deliberate stop outranks a keep-alive.
      try {
        // The ANCESTRY, not just the tip: a continuation that minted a fresh
        // task after the cancel would otherwise walk around this guard
        // (audited 2026-09-03).
        // Still cooling at the re-poll: this wake was a measurement, not an
        // attempt. Give the attempt back and park again on the fresh horizon.
        if (cooldownWaitCapped && this.allProvidersCoolingDownMs() > 0) {
          this.missionRetries.set(key, decision.attempt);
          getLoggerSafe().info("Mission keep-alive re-polled the outage — still cooling, parking again without spending an attempt", {
            taskId: task.id,
            attempt: decision.attempt,
            remainingMs: this.allProvidersCoolingDownMs(),
          });
          // …and it re-parks under the SAME terms it was scheduled on. Audited
          // by Codex 2026-09-11 E#5: the re-poll called back with the default,
          // so a restart re-arm waiting out a long outage spent the attempt it
          // had just been given back, and at the cap the poll itself printed
          // "MISSION STOPPED — needs you" without any retry having run.
          this.scheduleMissionKeepAlive(task, reason, { spendAttempt });
          return;
        }
        if (this.isLineageCancelled(task)) {
          const tip = this.lineageTipOf(task);
          this.missionRetries.delete(key);
          getLoggerSafe().info("Mission keep-alive retry abandoned — the lineage was cancelled", {
            taskId: task.id,
            tipId: (tip as { id?: string } | null | undefined)?.id,
          });
          return;
        }
      } catch { /* status unreadable — fall through to the ordinary guards */ }
      const promptRoot = rootPromptOf(task);
      const alreadyContinued = (this.taskManager?.listTasks?.(task.chatId, 10) ?? []).some(
        (t) =>
          t.id !== task.id &&
          ["pending", "planning", "executing"].includes(t.status) &&
          rootPromptOf(t) === promptRoot,
      );
      if (alreadyContinued) {
        // The COUNT STAYS. Audited by Codex 2026-09-11 E#4: this deleted the
        // key, and the continuation shares this lineage's key — so a recovery
        // handoff during the backoff refilled the budget, and the mission's
        // next real failure was "Auto-retry 1/10" after eight of them. A
        // continuation is the mission continuing, not a new mission.
        getLoggerSafe().info("Mission keep-alive retry skipped — the mission was already resubmitted elsewhere", {
          taskId: task.id,
          attemptsSpent: this.missionRetries.get(key) ?? 0,
        });
        return;
      }
      const retried = (() => {
        try {
          return this.taskManager?.retryTask(task.id);
        } catch {
          return null;
        }
      })();
      if (!retried) {
        // A resubmission that CANNOT HAPPEN is a failure of this attempt, and
        // it must both PERSIST and be able to end. Audited by Codex
        // 2026-09-11 E#9 (the count was deleted here, so a store refusing
        // every insert retried once per boot forever) and G#2 (the count was
        // then only APPENDED as a notice, while the restart reader takes it
        // from the block text — so every boot read the old number and the
        // promised stop never came, and nothing rescheduled without a
        // restart). Going back through scheduleMissionKeepAlive does both: it
        // writes the count into the block text and arms the next attempt, and
        // it escalates by itself at the cap.
        getLoggerSafe().warn("Mission keep-alive could not resubmit — charging the attempt and re-arming", {
          taskId: task.id,
          attemptsSpent: this.missionRetries.get(key) ?? decision.attempt,
        });
        this.scheduleMissionKeepAlive(task, `could not resubmit after backoff — ${reason.slice(0, 150)}`);
      }
    }, effectiveBackoffMs);
    getLoggerSafe().info("Mission keep-alive scheduled", {
      taskId: task.id, attempt: decision.attempt + 1, backoffMs: effectiveBackoffMs, reason: reason.slice(0, 120),
      ...(cooldownWaitMs > 0 ? { waitingOutProviderCooldownMs: cooldownWaitMs } : {}),
    });
    return true;
  }

  /**
   * Milliseconds until the soonest CURRENT provider-chain member's cooldown
   * expires — but only when every member is cooling (a retry has no one to
   * run on). Zero when anyone is available.
   *
   * Scoped to the current chain on purpose: the registry is a historical
   * graveyard (revoked keys from removed providers, aliases of the same
   * chain), and measuring against EVERY entry would wait forever on dead
   * providers nobody can run on. Measured overnight 2026-08-27: an OpenAI
   * 429-cooldown and an opencode 401-cooldown coexisted with a healthy
   * "chain" alias — the naive all-entries check read the alias as an escape
   * hatch and fired doomed retries anyway.
   */
  private allProvidersCoolingDownMs(): number {
    return sharedAllProvidersCoolingDownMs();
  }

  /**
   * The task at the root of a retry/replan lineage. retryGoalRoot and
   * replanGoalRoot both submit a new task with parentId set, so walking the
   * parent chain finds the mission the whole lineage belongs to — which is
   * what the auto-resume budget is actually bounded on.
   */
  /**
   * The highest retry count recorded anywhere in this task's ancestry.
   *
   * A restart's own notice replaces the result that carried the count, so the
   * row recovery reads says nothing about the budget (Codex 2026-09-11 M#8).
   */
  private retryCountFromLineage(task: Task): number {
    let highest = 0;
    // ANCESTORS ONLY: this row's own count is read by the caller, which knows
    // the precedence between the carry and the retry marker.
    // NO DEPTH CUTOFF — a count nine ancestors past an arbitrary limit was
    // recovered as zero (Codex 2026-09-11 O#12). A visited set is what keeps
    // a malformed chain from looping.
    const seen = new Set<string>([task.id]);
    let current = task.parentId
      ? ((this.taskManager?.getStatus(task.parentId) ?? null) as { id?: string; parentId?: string; result?: string } | null)
      : null;
    while (current && !seen.has(String(current.id ?? ""))) {
      seen.add(String(current.id ?? ""));
      const text = String(current.result ?? "");
      // THE ANCHORED CARRY, exactly as the live path reads it: a blocker whose
      // prose merely contains the bookkeeping sentence ("Verifier echoed:
      // Restart re-arm — failure retries still at 0/10") must not set the
      // budget (Codex 2026-09-11 E#10, O#12).
      const carry = /Auto-retry \d+\/\d+ in ~\d+s\. Restart re-arm — failure retries still at (\d+)\/\d+\./.exec(text);
      const marker = /Auto-retry (\d+)\/\d+ in ~\d+s/.exec(text);
      const count = carry?.[1] ? Number(carry[1]) : marker?.[1] ? Number(marker[1]) : 0;
      highest = Math.max(highest, count);
      if (!current.parentId) break;
      current = (this.taskManager?.getStatus(current.parentId) ?? null) as typeof current;
    }
    return highest;
  }

  /**
   * WHICH MISSION a task belongs to, for restart re-arm dedupe. The goal root
   * when there is one; otherwise the root prompt WITHOUT the progress block
   * every retry appends — the whole prompt, not its first 160 characters:
   * two missions sharing a template header (the same GDD preamble) were one
   * to the dedupe, and the older stayed blocked for good (audit 02.6,
   * 2026-09-13). The paused branch compared a prefix against a value that
   * could be a goal id; every branch uses this one function now.
   */
  private missionIdentity(task: Task, rootPrompt: string | undefined): string {
    if (task.goalRootId) return `goal:${task.goalRootId}`;
    const prompt = (rootPrompt ?? task.prompt).split("\n\nPREVIOUS ATTEMPT PROGRESS (")[0] ?? "";
    return `prompt:${prompt.trim()}`;
  }

  private lineageRootTaskId(task: Task): string {
    // THE STORAGE WALKS THE WHOLE CHAIN. The bounded walk below stopped after
    // fifty parents and returned that intermediate ancestor, so every further
    // generation got a different "root" — a different budget key — and no
    // retry budget could ever be exhausted: 20 rounds, 20 keys, one attempt
    // each (Codex 2026-09-11 M#11). A long-lived mission reaches fifty links
    // in a day of retries.
    const persisted = (this.taskManager as { findLineageRootId?: (id: string) => string | null } | undefined)
      ?.findLineageRootId?.(task.id);
    if (persisted) return persisted;
    // A VISITED SET, not a depth cap: an arbitrary limit returned a different
    // "root" for consecutive descendants, and each got its own budget (Codex
    // 2026-09-11 M#11, O#22).
    let current: { id: string; parentId?: string } = task;
    const walked = new Set<string>([current.id]);
    while (current.parentId) {
      const parent = this.taskManager?.getStatus(current.parentId) ?? null;
      if (!parent || walked.has(parent.id)) break;
      walked.add(parent.id);
      current = parent;
    }
    return current.id;
  }

  /**
   * Pick a partially-finished goal tree back up instead of leaving it blocked.
   *
   * A measured run stopped here with most of its nodes unfinished and a person asleep.
   * prepareTreeForRetry keeps what completed and resets the rest, so a resume
   * costs only the work that failed. decideAutoResume holds the bounds.
   */
  /** The newest task in this task's retry/replan lineage, if readable. */
  private lineageTipOf(task: { id: string }): { id?: string; status?: string } | null {
    try {
      return (
        (this.taskManager as {
          findLatestLineageTask?: (id: string) => { id?: string; status?: string } | null;
        } | undefined)?.findLatestLineageTask?.(this.lineageRootTaskId(task as Task)) ?? null
      );
    } catch {
      return null;
    }
  }

  /**
   * True when ANY task in this lineage was cancelled — a deliberate stop that
   * every automatic continuation must respect.
   *
   * Checking only the TIP was not enough: once a continuation minted a new
   * task after the cancel, the tip was that fresh task and the chain walked
   * straight around the guard. Measured live 2026-09-03 at 10:45, a sixth
   * resurrection of a delivered campaign's sprint, three cancels deep. A
   * cancel anywhere in the ancestry retires the whole lineage.
   */
  private isLineageCancelled(task: { id: string; parentId?: string }): boolean {
    // Every lookup is optional-called and the whole walk is guarded: a task
    // manager without getStatus must degrade to "not cancelled", never throw
    // into the settle path (a missing optional call turned this into a
    // blocked task's error message, 2026-09-03).
    try {
      if (this.lineageTipOf(task)?.status === "cancelled") return true;
      type Row = { id: string; status?: string; parentId?: string; cancelReason?: string };
      const read = (id: string): Row | null =>
        (this.taskManager?.getStatus?.(id as TaskId) as Row | null | undefined) ?? null;
      let current: Row | null = {
        ...(read(task.id) ?? {}),
        ...task,
      };
      for (let depth = 0; current && depth < 50; depth++) {
        const row = read(current.id);
        // An ancestor the campaign cancelled only to resubmit the milestone as
        // this lineage's next attempt is history, not a stop order. Measured
        // 2026-09-08 15:19: attempt 1 of a revived sprint descended from four
        // such cancels, and its keep-alive retry was abandoned in 30 s.
        const superseded =
          (current.cancelReason ?? row?.cancelReason) === "superseded" && current.id !== task.id;
        if ((current.status ?? row?.status) === "cancelled" && !superseded) return true;
        const parentId: string | undefined = current.parentId ?? row?.parentId;
        if (!parentId) break;
        current = read(parentId);
      }
    } catch { /* unreadable lineage — fall through to the ordinary guards */ }
    return false;
  }

  /**
   * How many nodes of this goal tree are complete, across every round. The
   * dispatch count cannot answer it: a retry does not re-dispatch work that
   * already succeeded.
   */
  private completedNodeCount(rootId: string): number | undefined {
    try {
      const tree = this.goalStorage?.getTree?.(rootId as GoalNodeId);
      if (!tree) return undefined;
      let done = 0;
      for (const [, node] of tree.nodes) if (node.status === "completed") done++;
      return done;
    } catch {
      return undefined;
    }
  }

  private autoResumeBlockedGoal(
    task: Task,
    tree: { rootId: string } | undefined,
    succeeded: number,
    nodeOutcomes: readonly string[] = [],
    /** What the user is told about the run. Blocked here, before acting, so it can say what happens next. */
    stopped: string,
  ): void {
    if (!tree?.rootId || !this.taskManager) return;
    const rootId = tree.rootId;
    const block = (next?: GoalResumeNext): void => this.taskManager?.block(task.id, withGoalResume(stopped, next, task.prompt));

    // A CANCELLED lineage is a deliberate stop and outranks every automatic
    // continuation. The mission keep-alive learned this on 2026-09-03; the
    // goal auto-resume did not, so a delivered campaign's work came back
    // through "Replanning a stalled goal" instead.
    if (this.isLineageCancelled(task)) {
      block();
      getLoggerSafe().info("Goal auto-resume abandoned — the lineage was cancelled", {
        taskId: task.id,
        goalRootId: rootId,
      });
      return;
    }

    // An ask_user block is a QUESTION awaiting a person: neither replay nor replan
    // can answer it, and a replan resets the budget below (measured 2026-08-26:
    // 35 blocked tasks at ~23s cadence). Block + question go out as ONE message.
    if (nodeOutcomes.some((outcome) => /ask_user/i.test(outcome))) {
      announceBlockedOnce(this.taskManager, task.id, () => {
        block();
        try {
          this.taskManager?.appendTaskNotice(
            task.id,
            "Paused on a question for you. Reply here with your answer and the work continues from that exact point.",
          );
        } catch { /* visibility is best-effort */ }
      });
      getLogger().warn("Goal paused on a question for the user — auto-resume skipped", {
        goalRootId: rootId,
      });
      return;
    }

    // A tree-level retry or replan fired into a full provider outage is a
    // guaranteed burn that also SPENDS the resume/replan budget on nothing:
    // the resubmitted task dies in its first planning call. Measured live
    // 2026-08-29 00:59: three fresh tasks in 47 seconds, each instantly
    // failing on "All providers are in cooldown", replan budget gone before
    // the cooldown was a minute old. The mission keep-alive already waits out
    // the soonest provider recovery — hand the mission to it with the budget
    // intact.
    const outageWaitMs = this.allProvidersCoolingDownMs();
    if (outageWaitMs > 0) {
      block();
      getLogger().info("Goal auto-resume deferred — all providers cooling down", {
        goalRootId: rootId,
        waitMs: outageWaitMs,
      });
      this.scheduleMissionKeepAlive(task, "All providers are in cooldown");
      return;
    }

    // The retry budget belongs to the mission's LINEAGE, not one goal tree:
    // retry/replan submit a new task (parentId-linked) whose decomposition
    // mints a fresh goal root, so keying the budget on rootId reset it every
    // round and made the loop unbounded — measured 2026-08-26, one lineage
    // produced 35 blocked tasks at a ~23s cadence and drove both providers
    // into cooldown.
    const budgetKey = this.lineageRootTaskId(task);
    const state = this.autoResumeState.get(budgetKey) ?? {
      attempts: 0,
      replans: 0,
      previousSucceeded: 0,
    };
    // CUMULATIVE progress, not this dispatch's. Completed nodes are excluded
    // from a retry's dispatch, so a round that finished B after A was already
    // done reported the same "1 succeeded" as the round before it — read as
    // no progress, which threw the executable tree away and replanned from a
    // prose summary (Codex 2026-09-11 F#8). The tree knows how many of its
    // nodes are complete; ask it, and fall back to the dispatch count when
    // no storage is wired.
    const completedInTree = this.completedNodeCount(rootId);
    const progressed = completedInTree ?? succeeded;
    const decision = decideAutoResume(state, progressed);

    if (decision.action === "stop") {
      getLogger().warn("Blocked goal left for a person", {
        goalRootId: rootId,
        attempts: state.attempts,
        replans: state.replans,
        reason: decision.reason,
      });
      this.autoResumeState.delete(budgetKey);
      announceBlockedOnce(this.taskManager, task.id, () => {
        block();
        // Tree-level retries are spent — escalate to MISSION level, which keeps
        // feeding the original prompt back in on the slow clock until success,
        // budget, or cap. The channel hears every step either way.
        if (this.scheduleMissionKeepAlive(task, decision.reason)) {
          return;
        }
        try {
          this.taskManager?.appendTaskNotice(
            task.id,
            `Goal stopped after ${state.attempts} resume(s) and ${state.replans} replan(s): ${decision.reason}. ` +
              `This needs you — send instructions fixing the blocker.`,
          );
        } catch {
          // Visibility is best-effort; the task stays blocked either way.
        }
      });
      return;
    }

    const replanning = decision.action === "replan";
    const next = { action: decision.action, attempt: replanning ? state.replans + 1 : state.attempts + 1 };
    this.autoResumeState.set(budgetKey, {
      attempts: replanning ? state.attempts : state.attempts + 1,
      replans: replanning ? state.replans + 1 : state.replans,
      previousSucceeded: progressed,
    });
    getLogger().info(
      replanning
        ? "Replanning a stalled goal instead of replaying it"
        : "Resuming blocked goal without waiting for a person",
      {
        goalRootId: rootId,
        attempt: next.attempt,
        reason: decision.reason,
      },
    );
    block(next);
    const taskManager = this.taskManager;
    submitPromisedResume(
      () => (replanning ? taskManager.replanGoalRoot(rootId, nodeOutcomes) : taskManager.retryGoalRoot(rootId)),
      (notice) => taskManager.appendTaskNotice(task.id, notice),
      (error) => getLogger().error("Automatic resume failed to resubmit the goal", {
        goalRootId: rootId,
        action: decision.action,
        error: error instanceof Error ? error.message : String(error),
      }),
    );
  }


}
