/**
 * The trial (design section 5): a passed newcomer has no record, so it is tried
 * on low-risk work only. Every fifth low-risk pick of a kind goes to one trial
 * model, until its record lets it replace the current model, is weak, is still
 * mixed after ten verdicts, holds as many verdicts as a record counts, or has
 * had that many turns since the boot.
 *
 * Only a cheap-tier delegation and a supervisor node whose task names no risk
 * ask for one. A task run made from a chat message never does: every message is a
 * task run, so the owner's own "thanks" would reach an unproven model.
 */

import { MAX_EFFECTIVE_SAMPLES } from "../dynamic-behavioral-profiles.js";
import type { WorkloadType } from "../provider-behavioral-profiles.js";
import type { VerdictRecord } from "./model-verdicts.js";

export const TRIAL_EVERY = 5;
export const TRIAL_MAX_VERDICTS = 10;
/**
 * A model that keeps filing nothing stays unproven: its turns on a kind end
 * here, until a restart. A number of its own: the profile store imports this
 * module in a cycle, so its constants cannot be read while this one loads.
 */
export const TRIAL_MAX_RUNS = 30;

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

/**
 * `bar` is the score that lets a newcomer replace the current model. A good one
 * still under it goes on: a few verdicts cannot reach the score of a long good
 * record, so ending there would keep every better model out.
 */
export function stillOnTrial(verdicts: VerdictRecord | undefined, bar: number): boolean {
  if (!verdicts || verdicts.label === "unproven") return true;
  if (verdicts.label === "mixed") return verdicts.n < TRIAL_MAX_VERDICTS;
  return verdicts.label !== "weak" && verdicts.n < MAX_EFFECTIVE_SAMPLES && verdicts.score < bar;
}

/** The one with the most verdicts first (finish one before starting the next), newest release on a tie. */
export function byTrialOrder(
  a: { readonly n: number; readonly releaseDate?: string },
  b: { readonly n: number; readonly releaseDate?: string },
): number {
  return b.n - a.n || (b.releaseDate ?? "").localeCompare(a.releaseDate ?? "");
}
