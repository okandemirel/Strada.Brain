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
  "(?:complete[d]?|fix(?:ed)?|resolve[d]?|implement(?:ed)?|deliver(?:ed)?|ship(?:ped)?|analy[sz]e[d]?|investigate[d]?|set\\s+up|hook\\s+up)";
const ADVERB = "(?:\\s+(?:fully|yet|completely|entirely|actually|even))?";
const CANNOT = "(?:could\\s+not|couldn'?t|cannot|can'?t)";

/** "unable to" and "not able to" in every tense and contraction. */
const NOT_ABLE =
  "(?:(?:was|were|am|are)\\s+(?:still\\s+)?(?:unable|not\\s+able)|(?:wasn't|weren't)\\s+able"
  + "|(?:have|has)\\s+(?:still\\s+)?(?:not\\s+been\\s+able|been\\s+unable)|(?:haven't|hasn't)\\s+been\\s+able)\\s+to";

/** "I …" or "we …" followed by any of those, "I'm not able to" included. */
const OWN_NOT_ABLE = `\\b(?:i|we)(?:\\s+(?:still\\s+)?${NOT_ABLE}|(?:'m|'re)\\s+(?:still\\s+)?(?:unable|not\\s+able)\\s+to)`;

/** Where a sentence of the report can open: also under a heading, a label, a blank line or a list mark. */
const REPORT_OPENING =
  "(?<=^\\W*|[.!?:;][*_]*\\s+|\\n[ \\t]*\\n\\W*|\\n[ \\t]*(?:[-*•]|\\d+[.)])[ \\t]+[*_]*|(?:^|\\n)[ \\t]*(?:#{1,6}[ \\t]|\\*\\*)[^\\n]*\\n\\W*)";

/** "I could not …" in any of the ways the run says it of itself. */
const OWN_INABILITY = `(?:${OWN_NOT_ABLE}|\\b(?:i|we)\\s+(?:${CANNOT}|failed\\s+to|did\\s+not|didn'?t))`;

/** "The task was not completed", "the bug isn't fixed": the thing asked for, stated as not done. */
const NOT_DONE =
  `${REPORT_OPENING}(?:the|this)\\s+(?:task|work|request|crash|bug|migration|refactor)\\s+(?:still\\s+)?`
  + "(?:(?:is|was|has|have|had|remains?)\\s+(?:still\\s+)?(?:not|never)|isn't|wasn't|hasn't)(?:\\s+(?:been|yet|fully|completely|entirely|actually))*"
  + "\\s+(?:completed?|fixed|resolved|implemented|delivered|finished)\\b(?!\\s+(?:until|unless|if|when|before|by)\\b)"
  // "was not fixed in the earlier patch; it is now" is history, not this run's outcome
  + "(?![^.!?\\n]{0,60}\\b(?:earlier|previous(?:ly)?|(?:it\\s+is|it's)\\s+now)\\b)";

const WORK_ITEM = "(?:task|work|request|crash|bug|error|issue|failure|build|problem|change|migration|refactor|test)s?";

const OWN_FAILURE_PHRASE = new RegExp(
  [
    // "I could not …", "we were unable to …"
    OWN_INABILITY,
    // "Unable to …" opening a sentence
    `${REPORT_OPENING}(?:unable|failed)\\s+to`,
    // "the crash could not be …"
    `\\b${WORK_ITEM}\\s+(?:still\\s+)?${CANNOT}${ADVERB}\\s+be`,
    // "the tests never completed", "the task is not complete"
    `\\b${WORK_ITEM}\\s+(?:(?:is|was|are|were|has|have|had|still)\\s+)*(?:never|not)(?:\\s+been)?`,
  ].map((lead) => `${lead}${ADVERB}\\s+${OUTCOME_VERB}\\b`).concat(NOT_DONE).join("|"),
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

/**
 * What an inability can be about while the assigned work stands done: observing,
 * checking or showing it. A closed list on purpose. The verbs of work are open
 * ended, and a wrongly failed task is retried where a wrongly completed one
 * ships, so any verb not named here counts against the work.
 */
const ASIDE_ACTIVITY = [
  // a search that came up empty, never "any way to fix it"
  "(?:find|see|spot|detect|notice|observe|identify)\\s+(?:anything|any|other|another|further|more|additional)\\b(?!\\s+(?:way|means)\\b)",
  "(?:repro(?:duce)?|profile|benchmark|measure|hear|listen|watch|preview|judge|assess|inspect|confirm|verify|check|playtest|try|test|think\\s+of|tell|say|guarantee|promise|rule\\s+out)\\b",
  "(?:attach|take|record|capture|include|upload)\\s+(?:(?:a|any|the)\\s+)?(?:screenshot|recording|video|screen\\s+recording)s?\\b",
  "have\\s+(?:a|any)\\s+way\\s+(?:to|of)\\s+(?:watch|see|hear|test|check|verify|run|play)\\w*\\b",
  // trying it on hardware that is not here
  "(?:run|see|play|open|launch|install)\\s+(?:(?:it|this|that|them|the\\s+[\\w-]+)\\s+)?on\\s+(?:(?:a|an|the|any|real|actual|physical|older|other)\\s+)*(?:device|phone|tablet|hardware|console|handset)s?\\b",
].join("|");

/** An aside and the rest of its clause, which names only what the aside was about. */
const ASIDE_STATEMENT = new RegExp(
  `${OWN_INABILITY}(?:\\s+manage\\s+to)?(?:\\s+(?:[a-z]+ly|yet|even|quite|still|just|ever))*\\s+(?:${ASIDE_ACTIVITY})`
    + "(?:(?!\\b(?:i|we|but)\\b)[^.!?;\\n])*",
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

function draftReportsDelivery(normalized: string): boolean {
  return DELIVERY_REPORTED.some((pattern) => pattern.test(normalized));
}

/** The thing asked for reported as there, or the checks as green. */
export function reportsSuccess(normalized: string): boolean {
  return draftReportsDelivery(normalized) || CHECKS_REPORTED_GREEN.test(normalized);
}

/**
 * `normalized` without the inabilities that leave the work done: an aside, or a
 * way that was given up for one that then succeeded. Only a draft that reports
 * the work done has asides; "I could not reproduce the crash" alone is its
 * whole outcome.
 */
export function withoutAsides(normalized: string, claimsWork: (draft: string) => boolean): string {
  const workedAround = WORKED_AROUND.exec(normalized);
  const rest = workedAround && reportsSuccess(normalized.slice(workedAround.index + workedAround[0].length))
    ? normalized.replace(WORKED_AROUND, " ")
    : normalized;
  const withoutStatements = rest.replace(ASIDE_STATEMENT, " ");
  return reportsSuccess(withoutStatements) || claimsWork(withoutStatements) ? withoutStatements : rest;
}

/** Failure statements the word lists miss: contracted or elided "not able to", and "was not completed". */
export const UNDONE_REPORTS: readonly RegExp[] = [
  new RegExp(`${OWN_NOT_ABLE}\\b|\\b(?:i|we)\\s+(?:did\\s+not|didn't)\\s+manage\\s+to\\b|${REPORT_OPENING}(?:(?:wasn't|was\\s+not|haven't\\s+been|have\\s+not\\s+been)\\s+able\\s+to|unable\\s+to)\\b`),
  new RegExp(NOT_DONE),
];

/** Work may be reported and the thing it was for still be stated as not done. */
export function statesLeftUndone(normalized: string): boolean {
  return LEFT_UNDONE.test(normalized) || new RegExp(NOT_DONE).test(normalized);
}

/** A report as the patterns read it: lower-cased, with straight apostrophes. */
export function normalizeReport(text: string): string {
  return text.toLowerCase().replace(/\u2019/g, "'");
}
