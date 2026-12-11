/**
 * The campaign's acceptance checks in the checkout, outside the 11k-line
 * campaign manager (docs/contracts/file-size.md).
 */

import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { getLoggerSafe } from "../utils/logger.js";
import { restoreAcceptance } from "./acceptance-files.js";
import { ACCEPTANCE_DIR, type AcceptanceSource } from "./scope-types.js";

/**
 * On, before the envelope commit: the stored checks over whatever the folder
 * holds, so the commit and the measurement both see the system's bytes. What
 * differed — and any worker file outside the folder that could answer for a
 * check — is returned as tamper. Nothing is written for a campaign that has
 * no committed checks yet: that first write is the checks' own commit.
 */
export function restoreCommittedAcceptance(
  projectRoot: string,
  campaignId: string,
  stored: { readonly sources: readonly AcceptanceSource[]; readonly error?: string },
): string[] {
  if (stored.error !== undefined || stored.sources.length === 0) return [];
  // Checks stored while the gate ran in shadow were never committed: their
  // absence is not tamper. The checks' own commit writes them.
  let committed: boolean;
  try {
    committed = execFileSync("git", ["-C", projectRoot, "ls-files", "--", ACCEPTANCE_DIR], { encoding: "utf8", timeout: 20_000 }).trim() !== "";
  } catch {
    committed = existsSync(join(projectRoot, ...ACCEPTANCE_DIR.split("/")));
  }
  if (!committed) return [];
  try {
    return restoreAcceptance(projectRoot, stored.sources, "committed").tamper;
  } catch (err) {
    getLoggerSafe().warn("The acceptance checks could not be restored before the milestone commit", {
      id: campaignId,
      error: err instanceof Error ? err.message : String(err),
    });
    return [];
  }
}
