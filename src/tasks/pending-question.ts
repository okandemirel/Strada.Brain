/**
 * A run that stopped to ask something. The stop is named by the run's reason
 * code, never by reading its text: a bare "blocked" is also how an unmet
 * condition arrives, and that one is retried.
 */

/**
 * Written under the question on the task row. It survives a restart, so the
 * boot re-arm knows the block waits on a person and a later reply can be
 * recognised as its answer.
 */
export const QUESTION_NOTICE = "Paused on a question for you. Reply here with your answer and the work continues.";
/** The same, for a run that stopped after repeated failures. */
export const GATE_QUESTION_NOTICE =
  "Paused after repeated failures. Reply with guidance (what to change or try) and the work continues.";

/** True when the run's reason code says a person has to answer before it can go on. */
export function awaitsAnswer(reason: string | undefined): boolean {
  return reason === "blocked:question" || reason === "blocked:ask_user";
}

/** True when a blocked task's stored text says it is waiting for a reply. */
export function isWaitingForReply(result: string | undefined): boolean {
  return result !== undefined && (result.includes(QUESTION_NOTICE) || result.includes(GATE_QUESTION_NOTICE));
}

/**
 * For a resubmission nobody is watching (a campaign sprint): the previous
 * attempt asked, and no reply is coming.
 */
export function unattendedNote(previous: { result?: string } | null | undefined): string {
  return isWaitingForReply(previous?.result)
    ? "\n\nUNATTENDED RUN: the previous attempt stopped to ask a question. Nobody will answer during this build. " +
        "Take the recommended option, or else the most reasonable one, say which in your report, and carry on."
    : "";
}
