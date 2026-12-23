/**
 * How an approved failure report settles.
 *
 * The verifier approves an honest failure report once nothing gates it, and
 * the visibility boundary calls it terminal only when it names a blocker the
 * user can act on. Every other report took the approved path with no status,
 * so "I could not get this to compile" closed its task as completed. The
 * verdict is read here, from what the verifier measured.
 */
import {
  normalizeReport,
  reportsSuccess,
  statesLeftUndone,
  UNDONE_REPORTS,
  withoutAsides,
  withoutOwnFailurePhrases,
} from "./own-failure-phrases.js";
import {
  draftClaimsWorkDone,
  isTerminalFailureReport,
  WORK_TASK_TYPES,
  type VerifierPipelineResult,
} from "./verifier-pipeline.js";
import type { InteractionBoundaryDecision } from "./visibility-boundary.js";

export { isTerminalFailureReport };

/** Checks that, still open under a failure report, say the work itself is broken. */
const BROKEN_CHECKS: ReadonlySet<string> = new Set(["build", "unity-console", "same-error-repeat"]);

/** The run saying, about itself, that it did not do the work. */
const RUN_ADMITS_FAILURE =
  /\b(?:i|we)\s+(?:could\s+not|couldn'?t|can'?t|cannot|was\s+unable|were\s+unable|am\s+unable|are\s+unable|was\s+not\s+able|were\s+not\s+able|failed|did\s+not\s+manage|didn'?t\s+manage)\b|(?:^\W*|[.!?:;]\s+)unable\s+to\b|\b(?:task|run|work)\s+is\s+(?:still\s+)?blocked\b/;

function reportSettlesFailed(result: VerifierPipelineResult, draft: string): boolean {
  const { evidence, checks } = result;
  if (result.decision !== "approve" || !evidence?.hasTerminalFailureReport) return false;
  // Something was changed and is still measured broken.
  const broken = evidence.recentFailures.length > 0
    || checks.some((check) => check.status === "issues" && BROKEN_CHECKS.has(check.name));
  if (evidence.mutationStepCount > 0 && broken) return true;
  // Or a work task whose report claims no work at all. A diagnosis ("the build
  // failed because …") admits nothing about the run and stays an answer.
  if (!WORK_TASK_TYPES.has(evidence.task.type)) return false;
  const text = normalizeReport(draft);
  if (statesLeftUndone(text)) return true; // reported work does not answer "the bug is not fixed"
  const rest = withoutOwnFailurePhrases(text);
  return (rest !== text || [RUN_ADMITS_FAILURE, ...UNDONE_REPORTS].some((pattern) => pattern.test(text)))
    && !draftClaimsWorkDone(rest);
}

/**
 * The run saying, about itself, that the work did not get done. Narrower than
 * RUN_ADMITS_FAILURE, which is read only for tasks already known to be work:
 * this one reads any report, where "we cannot call this from a thread" explains
 * something and admits nothing. "error: unable to resolve …" quotes a tool, so
 * a colon does not open the run's own sentence, and "blocked on the main
 * thread" describes the code. The Turkish verbs take any object ("cihazda test
 * yapamadım"), so theirs has to be the work itself.
 */
const OWN_WORK_NOT_DONE =
  /\b(?:i\s+(?:could\s+not|couldn'?t|cannot|can'?t|was\s+unable\s+to|am\s+unable\s+to|was\s+not\s+able\s+to|failed\s+to|did\s+not\s+manage\s+to|didn'?t\s+manage\s+to)|we\s+(?:could\s+not|couldn'?t|were\s+unable\s+to|failed\s+to))\s+(?:\w+ly\s+)?(?:finish|complete|implement|fix|resolve|deliver|create|write|apply|add|build|do\s+(?:it|this|the))\b|\b(?:i\s+am|i'm|(?:task|run|work)\s+is)\s+(?:still\s+)?blocked\b(?!\s+on\s+the\b)|(?:^\W*|[.!?;]\s+|\n\s*)unable\s+to\s+(?:finish|complete|implement|fix|resolve|deliver)\b|(?<!(?:başta|önce)[^.!?\n]*)(?:tamamlayamadım|bitiremedim|(?:bunu|işi|görevi|isteneni|istediğini|hatayı|sorunu)\s+(?:yapamadım|oluşturamadım|çözemedim))/u;

/**
 * Whether a report says its own run did not do the work. A run that changed
 * something and reports other work as done is not read as a failed one.
 */
export function reportAdmitsFailure(draft: string, changed: boolean): boolean {
  const text = withoutAsides(normalizeReport(draft), draftClaimsWorkDone);
  return OWN_WORK_NOT_DONE.test(text) && !(changed && draftClaimsWorkDone(withoutOwnFailurePhrases(text)));
}

/**
 * Whether a report says a piece of work stands undone, in any person. Read only
 * for work that should have left a change: in a diagnosis "the bug is still not
 * fixed upstream" is the answer, not a failure to give it.
 */
export function reportLeavesUndone(draft: string, changed: boolean): boolean {
  const text = withoutAsides(normalizeReport(draft), draftClaimsWorkDone);
  const rest = withoutOwnFailurePhrases(text);
  return statesLeftUndone(text) || (rest !== text && !(changed && (draftClaimsWorkDone(rest) || reportsSuccess(rest))));
}

/** The boundary's decision, turned terminal when the report it would surface is a failed run's. */
export function settleFailureReport(
  result: VerifierPipelineResult,
  draft: string | null | undefined,
  decision: InteractionBoundaryDecision,
): InteractionBoundaryDecision {
  if (decision.kind !== "final_answer" || !decision.visibleText || !reportSettlesFailed(result, draft ?? "")) {
    return decision;
  }
  return { ...decision, kind: "terminal_failure", reason: "The run reported that the work did not succeed." };
}
