/**
 * The identity of a delivery round's failure, beside the campaign manager that
 * charges its budget by it.
 */

/** Marks a signature built from structured kinds rather than from prose. */
export const STRUCTURED_SIGNATURE_PREFIX = "kinds:";

/**
 * WHICH GATES failed, from the gates' own outcomes.
 *
 * The delivery budget is charged per distinct failure, so the identity of a
 * failure may not be read out of the sentences the gates write: a frame count
 * inside a sentence, a word like "driver" appearing in an explanation, or a
 * truncation at 220 characters all changed the identity while the game stayed
 * exactly as broken (Codex 2026-09-11 I#1, K#3, K#4, K#5). Flags cannot be
 * paraphrased. Sorted, so the set is the identity.
 */
export function deliveryFailureKinds(flags: {
  testsNotRun: boolean;
  testsFiltered: boolean;
  compileBroken: boolean;
  compileNotRun: boolean;
  playthroughMissing: boolean;
  playthroughStale: boolean;
  playthroughRefused: boolean;
  /** The run could not drive the game at all (no driver, no scene, no session). */
  playthroughUndriveable: boolean;
  /** It drove nothing: zero actions recorded. */
  playthroughNoActions: boolean;
  /** It captured no frames, so nothing was seen. */
  playthroughNoFrames: boolean;
  buildBroken: boolean;
  buildNotRun: boolean;
  playerMissing: boolean;
  playerBroken: boolean;
  claimsBroken: boolean;
  structureRefused: boolean;
  queuedGaps: boolean;
  /** The game crashed, threw or quit on the device it was installed on. */
  deviceBroken?: boolean;
  /** A platform the document asked for that no successful build named (L#10). */
  targetUnbuilt: boolean;
  /** Scope gate (on): GDD rows still failing the system's checks at delivery. */
  scopeRowsFailing?: boolean;
  /** Scope gate (on): rows whose system check could not be made to work. */
  scopeChecksFaulted?: boolean;
  /** Scope gate (on): the final acceptance run was not admitted. */
  scopeUnmeasured?: boolean;
}): string[] {
  return Object.entries(flags)
    .filter(([, on]) => on === true)
    .map(([kind]) => kind)
    .sort();
}
