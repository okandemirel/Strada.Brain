/**
 * The campaign's acceptance checks in the checkout, outside the 11k-line
 * campaign manager (docs/contracts/file-size.md).
 *
 * Every write of the checks reaches the shared code index through its one
 * point (lease-code-index.ts indexChangedFiles), after the write and after
 * any project write lock is let go; AcceptanceFolderWrites names the files.
 */

import { execFileSync } from "node:child_process";
import { existsSync, readdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { ACCEPTANCE_CHECKS, checkoutCodeIndex, indexChangedFiles } from "../agents/multi/lease-code-index.js";
import { getLoggerSafe } from "../utils/logger.js";
import { restoreAcceptance } from "./acceptance-files.js";
import { ACCEPTANCE_DIR, type AcceptanceSource } from "./scope-types.js";

/** Every file under the acceptance folder now, and the folder's meta, project-relative. Never throws. */
function acceptanceFolderFiles(projectRoot: string): string[] {
  const root = resolve(projectRoot);
  const out: string[] = [];
  if (existsSync(join(root, ...`${ACCEPTANCE_DIR}.meta`.split("/")))) out.push(`${ACCEPTANCE_DIR}.meta`);
  const walk = (rel: string): void => {
    let entries;
    try {
      entries = readdirSync(join(root, ...rel.split("/")), { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      if (entry.isDirectory()) walk(`${rel}/${entry.name}`);
      else out.push(`${rel}/${entry.name}`);
    }
  };
  walk(ACCEPTANCE_DIR);
  return out;
}

/**
 * The files the acceptance folder held before or after each write, for the
 * code index. A write's own report is not enough: a folder it removes whole
 * (removeEphemeral, a nested folder a restore deletes) is one entry there,
 * and a write that throws half-way reports nothing. What is on disk when the
 * index updates decides; a file named but unchanged costs a hash compare.
 */
export class AcceptanceFolderWrites {
  private readonly seen = new Set<string>();

  constructor(private readonly projectRoot: string) {}

  /** Run `write`, noting the folder's files before and after it, whether it returns or throws. */
  around<T>(write: () => T): T {
    this.note();
    try {
      return write();
    } finally {
      this.note();
    }
  }

  /** Every file noted since the last take. */
  take(): string[] {
    const files = [...this.seen];
    this.seen.clear();
    return files;
  }

  private note(): void {
    for (const rel of acceptanceFolderFiles(this.projectRoot)) this.seen.add(rel);
  }
}

/**
 * On, before the envelope commit: the stored checks over whatever the folder
 * holds, so the commit and the measurement both see the system's bytes. What
 * differed — and any worker file outside the folder that could answer for a
 * check — is returned as tamper. Nothing is written for a campaign that has
 * no committed checks yet: that first write is the checks' own commit.
 */
export async function restoreCommittedAcceptance(
  projectRoot: string,
  campaignId: string,
  stored: { readonly sources: readonly AcceptanceSource[]; readonly error?: string },
): Promise<string[]> {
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
  const writes = new AcceptanceFolderWrites(projectRoot);
  try {
    return writes.around(() => restoreAcceptance(projectRoot, stored.sources, "committed")).tamper;
  } catch (err) {
    getLoggerSafe().warn("The acceptance checks could not be restored before the milestone commit", {
      id: campaignId,
      error: err instanceof Error ? err.message : String(err),
    });
    return [];
  } finally {
    await indexChangedFiles(checkoutCodeIndex(projectRoot), projectRoot, writes.take(), ACCEPTANCE_CHECKS);
  }
}
