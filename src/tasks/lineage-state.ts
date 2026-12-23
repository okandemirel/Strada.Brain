import type { TaskId } from "./types.js";

type Row = { id: string; status?: string; parentId?: string; cancelReason?: string };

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
export function lineageCancelled(
  manager: unknown,
  task: { id: string; parentId?: string },
  tipOf: () => { status?: string } | null,
): boolean {
  // Every lookup is optional-called and the whole walk is guarded: a task
  // manager without getStatus must degrade to "not cancelled", never throw
  // into the settle path (a missing optional call turned this into a
  // blocked task's error message, 2026-09-03).
  try {
    if (tipOf()?.status === "cancelled") return true;
    const read = (id: string): Row | null =>
      (manager as { getStatus?: (id: TaskId) => Row | null | undefined } | null | undefined)?.getStatus?.(id as TaskId) ?? null;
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
