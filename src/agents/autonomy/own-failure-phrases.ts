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

/** "I could not …" in any of the ways the run says it of itself. */
const OWN_INABILITY =
  `\\b(?:i|we)\\s+(?:${CANNOT}|(?:was|were|am|are)\\s+(?:unable|not\\s+able)\\s+to|failed\\s+to|did\\s+not|didn'?t)`;

/** What an inability can be about while the assigned work stands done. */
const ASIDE_ACTIVITY = [
  // a search that came up empty, never "any way to fix it"
  "(?:find|see|spot|detect|notice|observe|identify)\\s+(?:anything|any|other|another|further|more|additional)\\b(?!\\s+(?:way|means)\\b)",
  "repro(?:duce)?\\b",
  "(?:try|test|check|play|verify|run|see)\\s+(?:(?:it|this|that|them|the\\s+[\\w-]+)\\s+)?on\\s+(?:(?:a|an|the|any|real|actual|physical|older|other)\\s+)*(?:device|phone|tablet|hardware|console|handset)s?\\b",
  "(?:think\\s+of|tell|say|guarantee|promise|rule\\s+out)\\b",
].join("|");

/** An aside and the rest of its clause, which names only what the aside was about. */
const ASIDE_STATEMENT = new RegExp(
  `${OWN_INABILITY}${ADVERB}\\s+(?:${ASIDE_ACTIVITY})(?:(?!\\b(?:i|we|but)\\b)[^.!?;\\n])*`,
  "g",
);

/** "I couldn't fix it that way, so I rewrote it": the other way in the same sentence. */
const WORKED_AROUND = new RegExp(
  `${OWN_INABILITY}(?:(?![.!?](?:\\s|$))[\\s\\S])*?\\b(?:so|instead),?\\s+(?:i|we)\\s+`
    + "(?:rewrote|rebuilt|reworked|reimplemented|replaced|switched|swapped|implemented|wrote|built|used|moved|restructured)\\b",
);

/** The draft saying the thing asked for is there. */
const DELIVERY_REPORTED: readonly RegExp[] = [
  /^\W*(?:done|finished|complete)\b\s*(?:[.!:,;—-]|$)/,
  /\b(?:is|are)\s+(?:now\s+)?(?:finished|complete|done|working|in(?=\s*(?:[.;,!]|$)))(?![\w-])/,
  /\bnow\s+(?:loads|works|compiles|builds|runs|renders|starts)\b/,
];

const CHECKS_REPORTED_GREEN =
  /\b(?:tests?|suite|build)\s+(?:all\s+)?(?:pass(?:es|ed)?\b|(?:is|are)\s+(?:now\s+|all\s+)?(?:green|passing)\b)/;

export function draftReportsDelivery(normalized: string): boolean {
  return DELIVERY_REPORTED.some((pattern) => pattern.test(normalized));
}

/**
 * `normalized` without the inabilities that leave the work done: an aside, or a
 * way that was given up for one that then succeeded. Only a draft that reports
 * the work done has asides; "I could not reproduce the crash" alone is its
 * whole outcome.
 */
export function withoutAsides(normalized: string, claimsWork: (draft: string) => boolean): string {
  const succeeded = (text: string) => draftReportsDelivery(text) || CHECKS_REPORTED_GREEN.test(text);
  const workedAround = WORKED_AROUND.exec(normalized);
  const rest = workedAround && succeeded(normalized.slice(workedAround.index + workedAround[0].length))
    ? normalized.replace(WORKED_AROUND, " ")
    : normalized;
  const withoutStatements = rest.replace(ASIDE_STATEMENT, " ");
  return succeeded(withoutStatements) || claimsWork(withoutStatements) ? withoutStatements : rest;
}
