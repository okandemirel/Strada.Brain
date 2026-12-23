/**
 * What a finished run showed, apart from the status it settled with: whether
 * its report says the work was not done, and whether it changed anything. The
 * verdict filed for the run's model is judged against this (design section 5).
 */

import { MUTATION_TOOLS, PROGRESS_MUTATION_TOOLS } from "../../autonomy/constants.js";
import { reportAdmitsFailure } from "../../autonomy/failure-settlement.js";
import { draftClaimsWorkDone } from "../../autonomy/verifier-pipeline.js";

export interface RunEvidence {
  /** The report says, of the run itself, that the work was not done. */
  readonly admits: boolean;
  /** "unknown": a tool ran that may have changed something (a shell, an engine tool). */
  readonly changed: "yes" | "no" | "unknown";
  /** The report claims completed work, and does not carry that work as code. */
  readonly claims: boolean;
}

export function runEvidence(
  report: string,
  toolTrace: ReadonlyArray<{ readonly toolName: string; readonly success: boolean }>,
  touchedFiles: readonly string[],
): RunEvidence {
  const ran = toolTrace.filter((call) => call.success).map((call) => call.toolName);
  const changed = touchedFiles.length > 0 || ran.some((name) => PROGRESS_MUTATION_TOOLS.has(name))
    ? "yes"
    : ran.some((name) => MUTATION_TOOLS.has(name) || name.startsWith("unity_"))
      ? "unknown"
      : "no";
  return {
    admits: reportAdmitsFailure(report, changed !== "no"),
    changed,
    claims: draftClaimsWorkDone(report) && !report.includes("```"),
  };
}
