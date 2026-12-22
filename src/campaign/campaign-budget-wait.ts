/**
 * A run the wallet stopped is waiting, not failed. The executor parks it with
 * BUDGET_WAIT_MARKER, re-checks every hour and resumes it when the window
 * drains; the campaign holds its sprint (or draft) for that instead of judging
 * it, and the wait is not counted against the sprint's time box.
 */
import { BUDGET_WAIT_MARKER } from "../tasks/budget-wait.js";
import { TaskStatus, type Task, type TaskId } from "../tasks/types.js";
import type { CampaignMilestone } from "./types.js";

/**
 * The executor re-checks hourly and writes the parked row each time. A row
 * untouched for longer than this has lost that appointment (a restart), so the
 * campaign submits the work again itself.
 */
export const BUDGET_RECHECK_HORIZON_MS = 75 * 60_000;

/** The one pending re-check per parked task: every hourly re-park settles again. */
const armed = new WeakMap<object, Map<string, number>>();

export interface BudgetHold {
  readonly tasks: { findLatestLineageTask(taskId: TaskId): Task | null };
  readonly taskId: string | undefined;
  /** The sprint whose time box must not run while it waits; absent for the GDD draft. */
  readonly milestone?: CampaignMilestone;
  readonly status: TaskStatus;
  readonly output: string;
  /** Look at the lineage again after `waitMs`. */
  readonly recheck: (waitMs: number) => void;
  /** Submit the work again, charging nothing. */
  readonly resubmit: (parked: Task) => void;
}

/** True when the settle was a budget wait, and it has been dealt with. */
export function holdForBudget(hold: BudgetHold, now: number = Date.now()): boolean {
  if (hold.status !== TaskStatus.blocked && hold.status !== TaskStatus.failed) return false;
  if (!hold.output.includes(BUDGET_WAIT_MARKER) || hold.taskId === undefined) return false;
  const parked = hold.tasks.findLatestLineageTask(hold.taskId as TaskId);
  if (!parked) return false;
  const staleAt = (parked.updatedAt ?? now) + BUDGET_RECHECK_HORIZON_MS;
  if (hold.milestone) countWait(hold.milestone, parked.id, now);
  if (now >= staleAt) {
    hold.resubmit(parked);
    return true;
  }
  const pending = armed.get(hold.tasks) ?? new Map<string, number>();
  armed.set(hold.tasks, pending);
  if ((pending.get(parked.id) ?? 0) <= now) {
    const waitMs = staleAt - now + 60_000;
    pending.set(parked.id, now + waitMs);
    hold.recheck(waitMs);
  }
  return true;
}

/** Adds the time since this same parked task was last seen waiting. */
function countWait(milestone: CampaignMilestone, taskId: string, now: number): void {
  const clock = milestone.startedAtMs;
  if (clock === undefined) return;
  const last = milestone.budgetWait?.clock === clock ? milestone.budgetWait : undefined;
  const since = last !== undefined && last.taskId === taskId ? now - last.seenAt : 0;
  milestone.budgetWait = { clock, taskId, seenAt: now, waitedMs: (last?.waitedMs ?? 0) + since };
}

/** How long the sprint has been worked on: its time-box clock, less the budget waits on it. */
export function workedMs(milestone: CampaignMilestone, now: number = Date.now()): number {
  const clock = milestone.startedAtMs;
  if (!clock) return 0;
  return now - clock - (milestone.budgetWait?.clock === clock ? milestone.budgetWait.waitedMs : 0);
}
