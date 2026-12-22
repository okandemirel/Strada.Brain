/**
 * How an approved failure report settles.
 *
 * The verifier approves an honest failure report once nothing gates it, and
 * the visibility boundary calls it terminal only when it names a blocker the
 * user can act on. Every other report took the approved path with no status,
 * so "I could not get this to compile" closed its task as completed. The
 * verdict is read here, from what the verifier measured.
 */
import { draftReportsDelivery, normalizeReport, statesLeftUndone, UNDONE_REPORTS, withoutOwnFailurePhrases } from "./own-failure-phrases.js";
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
    && !draftClaimsWorkDone(rest)
    && !draftReportsDelivery(rest);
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
