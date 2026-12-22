/**
 * The success and continuation words that sit INSIDE a phrase about the run's
 * own failure. "I was unable to complete the task" and "the crash could not be
 * fixed" name no success, yet `complete` and `fixed` read as one.
 *
 * Narrow on purpose: the subject has to be the run (I / we, a bare sentence
 * opening) or the thing it was working on. "The player couldn't complete level
 * 3" and "the door cannot be opened" are statements about the game.
 */
const OUTCOME_VERB =
  "(?:complete[d]?|fix(?:ed)?|resolve[d]?|implement(?:ed)?|deliver(?:ed)?|ship(?:ped)?|analy[sz]e[d]?|investigate[d]?)";
const ADVERB = "(?:\\s+(?:fully|yet|completely|entirely|actually|even))?";
const CANNOT = "(?:could\\s+not|couldn'?t|cannot|can'?t)";

const WORK_ITEM = "(?:task|work|request|crash|bug|error|issue|failure|build|problem|change|migration|refactor|test)s?";

const OWN_FAILURE_PHRASE = new RegExp(
  [
    // "I could not …", "we were unable to …"
    `\\b(?:i|we)\\s+(?:${CANNOT}|(?:was|were|am|are)\\s+(?:unable|not\\s+able)\\s+to|failed\\s+to|did\\s+not|didn'?t)`,
    // "Unable to …" opening a sentence
    `(?<=^\\W*|[.!?:;]\\s+)(?:unable|failed)\\s+to`,
    // "the crash could not be …"
    `\\b${WORK_ITEM}\\s+(?:still\\s+)?${CANNOT}${ADVERB}\\s+be`,
    // "the tests never completed", "the task is not complete"
    `\\b${WORK_ITEM}\\s+(?:(?:is|was|are|were|has|have|had|still)\\s+)*(?:never|not)(?:\\s+been)?`,
  ].map((lead) => `${lead}${ADVERB}\\s+${OUTCOME_VERB}\\b`).join("|"),
  "g",
);

/** `normalized` (lower-cased) without the phrases that report the run's own failure. */
export function withoutOwnFailurePhrases(normalized: string): string {
  return normalized.replace(OWN_FAILURE_PHRASE, " ");
}

/** "…, but the crash still could not be fixed": work was done, and what it was for was not. */
export const LEFT_UNDONE = new RegExp(
  `\\bbut\\s+(?:the\\s+)?${WORK_ITEM}\\s+(?:still\\s+)?${CANNOT}${ADVERB}\\s+be${ADVERB}\\s+${OUTCOME_VERB}\\b`,
);
