/**
 * Whether a mission timer that just fired still speaks for its mission.
 *
 * A keep-alive, a budget-window wait and a staggered restart re-arm all hold a
 * task row from the moment they were scheduled. By the time they fire the row
 * may have been retried by hand, resumed, finished or replaced by a later
 * attempt, and resubmitting it then runs the same work a second time.
 * (A cancel is judged by lineage-state.ts.)
 */
import { ACTIVE_STATUSES, TaskStatus, type TaskId } from "./types.js";

type Row = { id?: string; status?: string; result?: string; error?: string };

/** Why the woken timer must do nothing, or null when it may continue the mission. */
export function staleWakeReason(manager: unknown, task: { id: string }, tip: Row | null): string | null {
  try {
    const row = (manager as { getStatus?: (id: TaskId) => Row | null | undefined } | null | undefined)
      ?.getStatus?.(task.id as TaskId);
    // A scheduled mission waits as `blocked`: anything else means somebody else took the row over.
    if (row?.status !== undefined && row.status !== TaskStatus.blocked) return `the task is ${row.status} now`;
    if (tip?.id && tip.id !== task.id) {
      // A later attempt that runs, finished or recorded an outcome of its own carries the mission.
      const decided = tip.status === TaskStatus.completed
        || ACTIVE_STATUSES.has(tip.status as TaskStatus)
        || Boolean(tip.result || tip.error);
      if (decided) return `a later attempt carries the mission (${tip.id}, ${tip.status})`;
    }
  } catch { /* unreadable status: the caller's ordinary guards still apply */ }
  return null;
}
