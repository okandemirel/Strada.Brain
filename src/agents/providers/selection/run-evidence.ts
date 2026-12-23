/**
 * What a finished run showed, apart from the status it settled with: whether
 * its report says the work was not done, and whether it changed anything. The
 * verdict filed for the run's model is judged against this (design section 5).
 */

import { MUTATION_TOOLS, PROGRESS_MUTATION_TOOLS } from "../../autonomy/constants.js";
import { reportAdmitsFailure, reportLeavesUndone } from "../../autonomy/failure-settlement.js";

/**
 * The run saying it did a piece of work: "I added…", a report that opens on the
 * verb, or "done". Not any past tense: an answer about a project says what was
 * created, removed and what works without claiming any of it.
 */
const OWN_CLAIM =
  /(?:(?:^|[.!?:\n])[\s>*\-\d.)]*|\b(?:i|we)(?:'ve|\s+have)?\s+(?:\w+ly\s+)?)(?:implemented|created|added|wrote|written|built|fixed|refactored|renamed|updated|migrated|wired|integrated|generated|set\s+up|hooked\s+up|completed)\b|^\W*(?:done|tamamlandı|bitti)\b|(?:yaptım|ekledim|düzelttim|oluşturdum|tamamladım)/iu;

export interface RunEvidence {
  /** The report says, of the run itself, that it could not do the work. */
  readonly admits: boolean;
  /** The report says a piece of the work stands undone. */
  readonly undone: boolean;
  /** "unknown": a tool ran that may have changed something (a shell, an engine tool). */
  readonly changed: "yes" | "no" | "unknown";
  /** The report claims work of its own, and does not carry that work as code. */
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
    undone: reportLeavesUndone(report, changed !== "no"),
    changed,
    claims: OWN_CLAIM.test(report) && !report.includes("```"),
  };
}
