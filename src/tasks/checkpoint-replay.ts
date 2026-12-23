/**
 * Replaying a checkpoint by hand (`/retry`, `/continue`, a plain "continue"):
 * what the chat is told, and whether the replay may run at all.
 */
import { AsyncLocalStorage } from "node:async_hooks";
import { getLoggerSafe } from "../utils/logger.js";
import { ACTIVE_STATUSES, TaskStatus, type Task, type TaskId } from "./types.js";
import type { PendingTaskCheckpoint, TaskCheckpointStore } from "./task-checkpoint-store.js";

/** The task reads a replay needs. Optional: a runtime without them replays as before. */
export interface ReplayTasks {
  getStatus?(taskId: TaskId): Task | null;
  findLineageRootId?(taskId: TaskId): TaskId | null;
  findLatestLineageTask?(rootId: TaskId): Task | null;
  setAsideBlocked?(taskId: TaskId): void;
}

/** The newest attempt of the task a run id belongs to; null for a run no task row backs. */
export function latestAttempt(tasks: ReplayTasks, runId: string): Task | null {
  // A supervised step checkpoints as `<taskId>:<nodeId>`.
  const owner = runId.split(":", 1)[0] as TaskId;
  const row = tasks.getStatus?.(owner) ?? null;
  if (!row) return null;
  return tasks.findLatestLineageTask?.(tasks.findLineageRootId?.(owner) ?? owner) ?? row;
}

/**
 * The newest checkpoint of the chat that still has work behind it. A row whose
 * task has since completed or been cancelled is deleted on the way: replaying
 * it would redo delivered work, or bring a stopped run back.
 */
export async function replayableCheckpoint(
  store: Pick<TaskCheckpointStore, "loadLatest" | "clear">,
  tasks: ReplayTasks,
  chatId: string,
  userId: string | undefined,
): Promise<PendingTaskCheckpoint | null> {
  for (;;) {
    const cp = userId ? await store.loadLatest(chatId, userId) : await store.loadLatest(chatId);
    if (!cp) return null;
    const status = latestAttempt(tasks, cp.taskId)?.status;
    if (status !== TaskStatus.completed && status !== TaskStatus.cancelled) return cp;
    await store.clear(cp.taskId);
  }
}

/**
 * Delete a task's checkpoints, and its earlier attempts', when it completes or
 * is cancelled. A cancel that only hands the work to a resubmission keeps them.
 */
export function forgetFinishedCheckpoints(
  tasks: ReplayTasks & { on(event: string, listener: (taskId: TaskId) => void): unknown },
  store: Pick<TaskCheckpointStore, "clearRun">,
): void {
  const forget = (taskId: TaskId): void => {
    const seen = new Set<string>();
    let id: TaskId | undefined = taskId;
    while (id && !seen.has(id)) {
      seen.add(id);
      void store.clearRun(id).catch((error: unknown) => {
        getLoggerSafe().warn("Checkpoint of a finished task could not be cleared", { taskId, error: String(error) });
      });
      id = tasks.getStatus?.(id)?.parentId;
    }
  };
  tasks.on("task:completed", forget);
  tasks.on("task:cancelled", (taskId) => {
    if (tasks.getStatus?.(taskId)?.cancelReason !== "superseded") forget(taskId);
  });
}

/**
 * Rows a replay by hand holds while it runs, counted per task manager. In
 * memory on purpose: a process that dies mid-replay leaves the row blocked,
 * and the restart re-arm takes it up again.
 */
const held = new WeakMap<object, Map<TaskId, number>>();

/** True while a replay by hand is running this task's work. */
export function replayInFlight(tasks: unknown, taskId: string): boolean {
  return typeof tasks === "object" && tasks !== null && held.get(tasks)?.has(taskId as TaskId) === true;
}

function hold(tasks: ReplayTasks, taskId: TaskId): () => void {
  const rows = held.get(tasks) ?? new Map<TaskId, number>();
  held.set(tasks, rows.set(taskId, (rows.get(taskId) ?? 0) + 1));
  return () => {
    const left = (rows.get(taskId) ?? 1) - 1;
    if (left > 0) rows.set(taskId, left);
    else rows.delete(taskId);
  };
}

/** What a dispatched replay answers: `carried` settles once its run is over. */
export type ReplayStart =
  | { status: "resumed"; carried: Promise<boolean> }
  | { status: "not_found" | "error"; reason?: string };

/**
 * A replay by hand takes the mission over, but only by completing it. The
 * blocked row is held while the replay runs, and set aside (as /retry without
 * a checkpoint does) once the run has completed, so that its pending automatic
 * retry and the restart re-arm do not run the same work again. A replay that
 * did not start or did not complete leaves the row to them.
 */
export async function replayByHand(
  tasks: ReplayTasks,
  runId: string,
  start: () => Promise<ReplayStart>,
): Promise<ReplayStart> {
  const latest = latestAttempt(tasks, runId);
  const release = latest ? hold(tasks, latest.id) : (): void => {};
  let started = false;
  try {
    const result = await start();
    if (result.status === "resumed") {
      started = true;
      void result.carried
        .then((carried) => {
          if (carried && latest) tasks.setAsideBlocked?.(latest.id);
        })
        .catch((error: unknown) => {
          getLoggerSafe().warn("Replayed task could not be set aside", { runId, error: String(error) });
        })
        .finally(release);
    }
    return result;
  } finally {
    if (!started) release();
  }
}

const replayRun = new AsyncLocalStorage<{ completed: boolean }>();

/** Runs a replay and answers whether the last run it reported had completed. */
export async function observeReplay(run: () => Promise<void>): Promise<boolean> {
  const outcome = { completed: false };
  await replayRun.run(outcome, run);
  return outcome.completed;
}

/** The interactive driver says how its run ended. Outside a replay nobody asks. */
export function noteReplayedRun(completed: boolean): void {
  const outcome = replayRun.getStore();
  if (outcome) outcome.completed = completed;
}

/**
 * Give a replay that failed its checkpoint back, under the id that links it to
 * the task row. One the failed run saved for itself (a budget stop) replaces
 * the old one, so the same work is not left on offer twice.
 */
export async function restoreFailedReplay(
  store: Pick<TaskCheckpointStore, "loadLatest" | "clear">,
  save: (cp: PendingTaskCheckpoint) => Promise<void>,
  cp: PendingTaskCheckpoint,
  dispatchedAt: number,
): Promise<void> {
  const latest = await store.loadLatest?.(cp.chatId, cp.userId);
  const own = latest && latest.timestamp >= dispatchedAt && latest.lastUserMessage === cp.lastUserMessage ? latest : null;
  // Stamped now: `loadLatest` orders by time, and the next /retry is for this one.
  await save({ ...(own ?? cp), taskId: cp.taskId, timestamp: Date.now() });
  if (own && own.taskId !== cp.taskId) await store.clear(own.taskId);
}

/**
 * The attempt that is running (or parked to run, or being replayed by hand)
 * right now, which a replay would duplicate.
 */
export function runningAttempt(tasks: ReplayTasks, runId: string): Task | null {
  const latest = latestAttempt(tasks, runId);
  return latest && (ACTIVE_STATUSES.has(latest.status) || replayInFlight(tasks, latest.id)) ? latest : null;
}

export function stillRunningNotice(task: Task): string {
  // A row that is not active is only "running" while a replay by hand holds it.
  if (!ACTIVE_STATUSES.has(task.status)) {
    return `Task \`${task.id}\` is being replayed right now — it was not started a second time. / ` +
      `Görev \`${task.id}\` şu anda yeniden çalıştırılıyor; ikinci kez başlatılmadı.`;
  }
  return `Task \`${task.id}\` is ${task.status} — it was not started a second time. /cancel ${task.id} stops it; /resume ${task.id} continues a paused one. / ` +
    `Görev \`${task.id}\` hâlâ sürüyor (${task.status}); ikinci kez başlatılmadı.`;
}

export function formatCheckpointStage(stage: string): string {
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
export function describeResumeFailure(reason: string | undefined): string {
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

export function truncate(s: string, max: number): string {
  if (!s) return "";
  if (s.length <= max) return s;
  return `${s.slice(0, max - 3)}...`;
}
