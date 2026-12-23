/**
 * The trial (design section 5): a passed newcomer has no record, so it is tried
 * on low-risk work only. Every fifth low-risk pick of a kind goes to one trial
 * model, until it is weak there or has ten verdicts without becoming good.
 *
 * Only a cheap-tier delegation and a supervisor node that is not critical ask
 * for one. A task run made from a chat message never does: every message is a
 * task run, so the owner's own "thanks" would reach an unproven model.
 */

import type { WorkloadType } from "../provider-behavioral-profiles.js";
import type { VerdictRecord } from "./model-verdicts.js";

export const TRIAL_EVERY = 5;
export const TRIAL_MAX_VERDICTS = 10;

/** Counts the low-risk picks of each kind. In memory: a restart starts the count again. */
export class TrialCounter {
  private readonly picks = new Map<WorkloadType, number>();

  /** True for every fifth call of a kind. */
  due(kind: WorkloadType): boolean {
    const next = (this.picks.get(kind) ?? 0) + 1;
    this.picks.set(kind, next % TRIAL_EVERY);
    return next === TRIAL_EVERY;
  }
}

/** Unproven or mixed, with room left. A good one is chosen on its record instead. */
export function stillOnTrial(verdicts: VerdictRecord | undefined): boolean {
  if (!verdicts) return true;
  return verdicts.n < TRIAL_MAX_VERDICTS && (verdicts.label === "unproven" || verdicts.label === "mixed");
}

/** The one with the most verdicts first (finish one before starting the next), newest release on a tie. */
export function byTrialOrder(
  a: { readonly n: number; readonly releaseDate?: string },
  b: { readonly n: number; readonly releaseDate?: string },
): number {
  return b.n - a.n || (b.releaseDate ?? "").localeCompare(a.releaseDate ?? "");
}
