/**
 * Which of a design document's counts is the game's own level count.
 *
 * A document counts many things with the words for levels: what one level
 * holds, the size of a tutorial or a demo, and the game it ships.
 */

/** Waves and rounds are often parts of a level: a count of levels, stages or puzzles outranks them. */
export const MINOR_UNIT_RE = /(?:rounds|waves)$/i;

const ONE_OF = String.raw`(?:level|stage|match|round|run|game|session|puzzle|fight|battle)(?![\w-])`;
/** ", and the game ships": another subject, so what follows is not inside "each level". */
const NEW_SUBJECT = String.raw`(?:,\s*(?:(?:and|but|while)\s+)?|\b(?:and|but|while)\s+)(?:(?:the|our|this)\s+(?:full\s+)?(?:game|campaign|release)\b|we\b|there\b)`;
/** "Each level has 5 waves": what ONE of them holds, not what the game ships. */
const HOLDS_PARTS_RE = new RegExp(
  String.raw`\b(?:(?:each|every|per)\s+${ONE_OF}|an?\s+(?:level|stage|match|round|run|session|puzzle|fight|battle)\s+(?:has|is|contains|consists|holds|features|includes|spawns)\b)(?:(?!${NEW_SUBJECT})[^.;])*$`,
  "i",
);
/** "5 waves per level". */
const PER_ONE_AHEAD_RE = new RegExp(String.raw`^\s*(?:per|in\s+(?:each|every|an?))\s+${ONE_OF}`, "i");

/** Is this figure what one level or match holds? */
export function countsWhatOneHolds(clauseBefore: string, after: string): boolean {
  return HOLDS_PARTS_RE.test(clauseBefore) || PER_ONE_AHEAD_RE.test(after);
}

/** A tutorial's or a demo's size, named before the figure: "the demo includes 2 levels". */
const A_SUBSET_RE = /\b(?:tutorial|demo|prologue|trial|prototype|vertical\s+slice)\b(?!.*\b(?:and|plus|besides)\b)/i;

export function countsASubset(clauseBefore: string, matched: string): boolean {
  return A_SUBSET_RE.test((clauseBefore.split(",").pop() ?? "") + matched);
}

/**
 * The one count the delivery is held to: the largest of what the game itself
 * ships, levels, stages or puzzles before waves or rounds.
 */
export function gameLevelCount<T extends { readonly value: number; readonly at: number }>(
  counts: readonly T[],
  /** Values stated for the game itself, not for a tutorial or a demo. */
  ofTheGame: ReadonlySet<number>,
  /** Values counted as something other than waves or rounds. */
  whole: ReadonlySet<number>,
): T {
  const narrow = (from: readonly T[], to: ReadonlySet<number>): readonly T[] => {
    const kept = from.filter((c) => to.has(c.value));
    return kept.length > 0 ? kept : from;
  };
  return narrow(narrow(counts, ofTheGame), whole).reduce((max, c) => (c.value > max.value || (c.value === max.value && c.at < max.at) ? c : max));
}
