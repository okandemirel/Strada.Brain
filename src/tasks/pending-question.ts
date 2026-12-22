/**
 * A run that stopped to ask something. The stop is named by the run's reason
 * code, never by reading its text: a bare "blocked" is also how an unmet
 * condition arrives, and that one is retried.
 */
import type { TaskManager } from "./task-manager.js";
import type { TaskId } from "./types.js";

/**
 * Written under the question on the task row. It survives a restart, so the
 * boot re-arm knows the block waits on a person and a later reply can be
 * recognised as its answer.
 */
export const QUESTION_NOTICE = "Paused on a question for you. Reply here with your answer and the work continues.";
/** The same, for a run that stopped after repeated failures. */
export const GATE_QUESTION_NOTICE =
  "Paused after repeated failures. Reply with guidance (what to change or try) and the work continues.";

/**
 * For a campaign sprint, which nobody answers: the campaign resubmits it, so it
 * must not ask for a reply. The opening words are the same, so the sprint is
 * still left alone by the keep-alive.
 */
export const CAMPAIGN_QUESTION_NOTICE =
  "Paused on a question. This campaign sprint does not wait for a reply; a retried attempt is told to decide for itself.";

/** The notice a stopped run gets; `gate` for one that stopped after repeated failures. */
export function questionNoticeFor(task: { campaignId?: string }, gate = false): string {
  if (task.campaignId) return CAMPAIGN_QUESTION_NOTICE;
  return gate ? GATE_QUESTION_NOTICE : QUESTION_NOTICE;
}

/** True when the run's reason code says a person has to answer before it can go on. */
export function awaitsAnswer(reason: string | undefined): boolean {
  return reason === "blocked:question" || reason === "blocked:ask_user";
}

/** A question's reason code, inside a stopped plan step's outcome line. */
export const QUESTION_CODE_RE = /ask_user|blocked:question/i;

/**
 * A stopped plan step's blocked reason. A question keeps its code, which the
 * goal path reads, and says what was asked, so the person it waits for sees it.
 */
export function blockedStepReason(reason: string | undefined, output: string | undefined): string {
  if (reason === "blocked:question" && output?.trim()) return `${reason} — ${output.trim()}`;
  return reason ?? output ?? "Worker blocked";
}

/** True when a blocked task's stored text says it stopped on a question. */
export function stoppedOnQuestion(result: string | undefined): boolean {
  return [QUESTION_NOTICE, GATE_QUESTION_NOTICE, CAMPAIGN_QUESTION_NOTICE].some((notice) => result?.includes(notice));
}

/**
 * For a resubmission nobody is watching (a campaign sprint): the previous
 * attempt asked, and no reply is coming.
 */
export function unattendedNote(previous: { result?: string } | null | undefined): string {
  return stoppedOnQuestion(previous?.result)
    ? "\n\nUNATTENDED RUN: the previous attempt stopped to ask a question. Nobody will answer during this build. " +
        "Take the recommended option, or else the most reasonable one, say which in your report, and carry on."
    : "";
}

/**
 * The task a message answers, and the prompt that carries the work on. A reply
 * answers the question asked last in the conversation, whatever was submitted
 * while that run was still working, and answers it once: the continuation it
 * starts closes the question. Campaign sprints are resubmitted by their campaign.
 */
export function continuationFor(
  tasks: Pick<TaskManager, "openQuestion" | "priorProgressSummary">,
  from: { channelType: string; chatId: string; userId?: string; conversationId?: string },
  reply: string,
): { prompt: string; parentId: TaskId } | undefined {
  if (!from.userId) return undefined;
  const conversation = from.conversationId?.trim() || from.chatId;
  const asked = tasks.openQuestion(from.channelType, from.userId, conversation, [QUESTION_NOTICE, GATE_QUESTION_NOTICE]);
  if (!asked) return undefined;
  return {
    parentId: asked.id,
    prompt:
      `${asked.prompt}\n\nEARLIER IN THIS CONVERSATION you stopped working on the request above and asked:\n${asked.result}` +
      `\n\nThe user now replies:\n${reply}\n\nContinue that request with this answer; work already done stands. ` +
      "If the reply is not an answer but a new request, do the new request instead." +
      tasks.priorProgressSummary(asked.id),
  };
}
