/**
 * The shared code index, after a workspace lease publishes.
 *
 * One code index serves every run of the process. Bootstrap builds it from
 * the checkout, and since #138 a run in a lease indexes that checkout too,
 * never its own copy. Nothing re-indexed when a lease PUBLISHED: the only
 * callers of indexProject/indexFile were bootstrap (at start) and rag_index.
 * Measured (board task #140, lease-code-index.test.ts): right after a commit
 * that wrote a new file and changed another, the root run's code_search
 * found no trace of the new file, and answered with the changed file's old
 * content.
 *
 * So the lease's commit() hands its own result here, and nothing else is
 * read: what it wrote into the checkout is indexed, what it deleted from the
 * checkout is dropped. A conflict, a refused file or a failed write never
 * reached the checkout and is not in `written`; a lease released without a
 * commit never gets here; a deletion left in place (`removed`) leaves a file
 * that is still in the checkout, and still indexed.
 *
 * #138's path rule: the key is the checkout's own path (the lease's owner
 * file names the checkout, leaseOwnerRootOf) and the content is read from the
 * checkout, so the key is the one bootstrap's indexProject gave the file and
 * no lease bytes are stored under it.
 *
 * A commit into ANOTHER lease (a delegate seeded from its caller's lease)
 * changes nothing in the checkout: the index is left alone, and those files
 * come in when that lease publishes.
 *
 * ORDER: the index is updated after the commit has finished and let go of the
 * project write lock (embedding is slow, and sibling commits queue on that
 * lock). A failure is a warning: never a rollback, and never an entry in
 * `failed`, which every caller reads as lost work and keeps the lease for.
 * The checkout is the truth; the index is a copy of it that the next full
 * index rebuilds. The update is awaited, so the run that called commit() and
 * the runs after it search the published code; but only up to
 * INDEX_WAIT_MS, so a stuck embedding provider cannot hold a run's
 * publication (it finishes in the background, and says so).
 */

import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { leaseOwnerRootOf } from "../../security/path-guard.js";
import { isRagIndexableFile, type IRAGPipeline } from "../../rag/rag.interface.js";
import { getLoggerSafe } from "../../utils/logger.js";
import type { WorkspaceCommitResult } from "./workspace-commit-result.js";

/** The part of the code index a publication updates. */
export type PublishedCodeIndex = Pick<IRAGPipeline, "indexFile" | "removeFile">;

/** How long commit() waits for the index before it returns and lets the update finish on its own. */
export const INDEX_WAIT_MS = 30_000;

/** `deleted` entries read "<path> — <reason>" (WorkspaceCommitResult.deleted). */
const REASON_SEPARATOR = " — ";

function deletedPath(entry: string): string {
  const at = entry.indexOf(REASON_SEPARATOR);
  return at === -1 ? entry : entry.slice(0, at);
}

const message = (err: unknown): string => (err instanceof Error ? err.message : String(err));

/**
 * Bring `index` up to date with what a lease commit published into `target`.
 * `leasePath` is the lease's own directory (its owner file names the
 * checkout). Never throws.
 */
export async function indexPublishedFiles(
  index: PublishedCodeIndex | undefined,
  leasePath: string,
  target: string,
  result: WorkspaceCommitResult,
  waitMs: number = INDEX_WAIT_MS,
): Promise<void> {
  if (!index) return;
  const written = result.written.filter(isRagIndexableFile);
  const deleted = result.deleted.map(deletedPath).filter(isRagIndexableFile);
  if (written.length === 0 && deleted.length === 0) return;
  // Published into another lease: the checkout did not change.
  if (leaseOwnerRootOf(target) !== undefined) {
    getLoggerSafe().debug("Code index left alone: the lease published into another lease, whose own publication indexes the files", { target });
    return;
  }
  const checkout = leaseOwnerRootOf(leasePath) ?? resolve(target);

  let timer: NodeJS.Timeout | undefined;
  const waited = new Promise<"waited">((done) => {
    timer = setTimeout(() => done("waited"), waitMs);
    timer.unref?.();
  });
  const update = updateIndex(index, checkout, written, deleted);
  try {
    if ((await Promise.race([update, waited])) === "waited") {
      getLoggerSafe().warn("Code index update still running after a lease publication — the publication returns now, the update finishes on its own", {
        checkout,
        waitedMs: waitMs,
        files: written.length + deleted.length,
      });
    }
  } finally {
    clearTimeout(timer);
  }
}

async function updateIndex(
  index: PublishedCodeIndex,
  checkout: string,
  written: readonly string[],
  deleted: readonly string[],
): Promise<"updated"> {
  const failures: string[] = [];
  let indexed = 0;
  let dropped = 0;
  for (const rel of written) {
    // One failure is usually the provider, and every next file would wait on
    // it too: the rest are named as not indexed instead.
    if (failures.length > 0) {
      failures.push(`${rel}: not attempted after the failure above`);
      continue;
    }
    const file = resolve(checkout, rel);
    try {
      await index.indexFile(file, await readFile(file, "utf8"));
      indexed++;
    } catch (err) {
      failures.push(`${rel}: ${message(err)}`);
    }
  }
  for (const rel of deleted) {
    const file = resolve(checkout, rel);
    // Back in the checkout since the commit (another writer): it stays indexed.
    if (existsSync(file)) continue;
    try {
      await index.removeFile(file);
      dropped++;
    } catch (err) {
      failures.push(`${rel}: ${message(err)}`);
    }
  }
  if (failures.length > 0) {
    getLoggerSafe().warn("Published files did not reach the code index — the publication stands; they become searchable at the next full index", {
      checkout,
      failures,
    });
  } else {
    getLoggerSafe().info("Code index updated from a lease publication", { checkout, indexed, dropped });
  }
  return "updated";
}
