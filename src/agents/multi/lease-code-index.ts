/**
 * The shared code index, after something changes the checkout's files.
 *
 * One code index serves every run of the process. Bootstrap builds it from
 * the checkout, and since #138 a run in a lease indexes that checkout too,
 * never its own copy. Nothing re-indexed when a lease PUBLISHED: the only
 * callers of indexProject/indexFile were bootstrap (at start) and rag_index.
 * Measured (board task #140, lease-code-index.test.ts): right after a commit
 * that wrote a new file and changed another, the root run's code_search
 * found no trace of the new file, and answered with the changed file's old
 * content. Board task #141 measured the same for the two other paths that
 * write the checkout in bulk: an undo of published changes left the undone
 * code answering, and a crashed run's lease salvaged at the next start was
 * not searchable.
 *
 * THE ONE POINT. indexChangedFiles is where a change to the checkout's files
 * reaches the index. Every bulk writer hands it the files it changed:
 *   - a lease's commit(), from its own result (indexPublishedFiles);
 *   - the boot salvage of crashed leases, once for all it committed;
 *   - an undo of published changes (workspace-change-review.ts applyUndo);
 *   - the git merge of a run's delivered milestone/feature branches into the
 *     checkout (background-executor.ts integrateMilestoneBranches), with the
 *     files that differ between HEAD before and after the merges (#142);
 *   - the campaign's writes of its own acceptance checks (board task #143):
 *     their commit (campaign-manager.ts commitAcceptance), the acceptance
 *     gate's restore and removal of them (acceptanceGateDeps), and the
 *     restore before the envelope commit (acceptance-checkout.ts). These
 *     name every file the folder held before or after the write
 *     (AcceptanceFolderWrites);
 *   - a run's own file tools (file_write, file_edit, file_delete,
 *     file_rename, file_delete_directory) when the run works in the checkout
 *     itself, with no lease (indexRunFileChanges, #144).
 * tree-change-index-tripwire.test.ts fails when a function that writes the
 * project (it takes the project write lock, publishes a lease, or asks the
 * path guard for a write target) does not call it, so a new writer cannot
 * skip it unseen.
 *
 * WHAT IS ON DISK DECIDES. A writer names the files it touched; each is read
 * from the checkout when the update runs: a file that is there is indexed
 * with its bytes, one that is gone is dropped. A conflict, a refused file or
 * a failed write never reached the checkout and is not named; a deletion left
 * in place (`removed`) is not named either, and the file stays indexed.
 *
 * #138's path rule: the key is the checkout's own path (a lease's owner file
 * names the checkout, leaseOwnerRootOf) and the content is read from the
 * checkout, so the key is the one bootstrap's indexProject gave the file and
 * no lease bytes are stored under it.
 *
 * A commit into ANOTHER lease (a delegate seeded from its caller's lease)
 * changes nothing in the checkout: the index is left alone, and those files
 * come in when that lease publishes.
 *
 * ORDER: the index is updated after the writer has let go of the project
 * write lock (embedding is slow, and sibling writers queue on that lock). A
 * failure is a warning: never a rollback, and never an entry in a commit's
 * `failed`, which every caller reads as lost work and keeps the lease for.
 * The checkout is the truth; the index is a copy of it that the next full
 * index rebuilds. The update is awaited, so the run that published and the
 * runs after it search the new code; but only up to INDEX_WAIT_MS, so a
 * stuck embedding provider cannot hold a writer (it finishes in the
 * background, and says so). The index itself applies the updates of one file
 * in the order they were asked for (RAGPipeline, inTurn).
 *
 * WHERE THE UNDO FINDS THE INDEX. The undo runs in the dashboard, which
 * holds no index. A lease manager built with one registers it for the
 * checkout it publishes into (registerCheckoutCodeIndex), and the undo asks
 * for the checkout's index (checkoutCodeIndex). The milestone merge asks the
 * same way: the background executor holds no index of its own.
 */

import { existsSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { resolve } from "node:path";
import { leaseOwnerRootOf, projectRelativeTarget } from "../../security/path-guard.js";
import { isRagIndexableFile, type IRAGPipeline } from "../../rag/rag.interface.js";
import { getLoggerSafe } from "../../utils/logger.js";
import type { WorkspaceCommitResult } from "./workspace-commit-result.js";

/** The part of the code index a change to the checkout updates. */
export type PublishedCodeIndex = Pick<IRAGPipeline, "indexFile" | "removeFile">;

/** How long a writer waits for the index before it returns and lets the update finish on its own. */
export const INDEX_WAIT_MS = 30_000;

/** What changed the checkout, in the words its logs use. */
export interface TreeChange {
  /** Read after "after": "a lease publication". */
  readonly event: string;
  /** What returns, or stands, while the index lags: "the publication". */
  readonly subject: string;
}

export const LEASE_PUBLICATION: TreeChange = { event: "a lease publication", subject: "the publication" };
export const LEASE_SALVAGE: TreeChange = { event: "the salvage of a crashed run's lease", subject: "the salvage" };
export const CHANGE_REVIEW_UNDO: TreeChange = { event: "an undo of published changes", subject: "the undo" };
export const MILESTONE_INTEGRATION: TreeChange = { event: "a merge of delivered milestone branches", subject: "the merge" };
export const ACCEPTANCE_CHECKS: TreeChange = { event: "a write of the campaign's acceptance checks", subject: "the write" };
export const RUN_FILE_TOOL: TreeChange = { event: "a run's file tool", subject: "the tool" };

/**
 * How long a file tool waits for the index. One file is one embedding call,
 * well under this; a stuck provider must not hold every write of a run for
 * INDEX_WAIT_MS.
 */
export const FILE_TOOL_INDEX_WAIT_MS = 5_000;

/** `deleted` entries read "<path> — <reason>" (WorkspaceCommitResult.deleted). */
const REASON_SEPARATOR = " — ";

function deletedPath(entry: string): string {
  const at = entry.indexOf(REASON_SEPARATOR);
  return at === -1 ? entry : entry.slice(0, at);
}

const message = (err: unknown): string => (err instanceof Error ? err.message : String(err));

/** Checkout (resolved) → the indexes registered for it; the last one answers. */
const CHECKOUT_INDEXES = new Map<string, Array<{ readonly index: PublishedCodeIndex }>>();

/** `index` is the code index of `checkout` until the returned function is called. */
export function registerCheckoutCodeIndex(checkout: string, index: PublishedCodeIndex): () => void {
  const key = resolve(checkout);
  const entry = { index };
  CHECKOUT_INDEXES.set(key, [...(CHECKOUT_INDEXES.get(key) ?? []), entry]);
  return () => {
    const left = (CHECKOUT_INDEXES.get(key) ?? []).filter((registered) => registered !== entry);
    if (left.length > 0) CHECKOUT_INDEXES.set(key, left);
    else CHECKOUT_INDEXES.delete(key);
  };
}

/** The code index registered for `checkout`, if a lease manager with one serves it. */
export function checkoutCodeIndex(checkout: string): PublishedCodeIndex | undefined {
  return CHECKOUT_INDEXES.get(resolve(checkout))?.at(-1)?.index;
}

/** The files a commit changed in its target: what it wrote, and the deletions it applied. */
export function publishedPaths(result: WorkspaceCommitResult): string[] {
  return [...result.written, ...result.deleted.map(deletedPath)];
}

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
  // Published into another lease: the checkout did not change.
  if (leaseOwnerRootOf(target) !== undefined) return;
  const checkout = leaseOwnerRootOf(leasePath) ?? resolve(target);
  await indexChangedFiles(index, checkout, publishedPaths(result), LEASE_PUBLICATION, waitMs);
}

/**
 * A run's file tool changed `touched`: every file it wrote, moved or removed,
 * as the path guard resolved it (absolute) or as the call named it. The one
 * place that decides whether that reached the checkout: the index is the one
 * registered for the run's own root, and only a checkout has one (a lease
 * manager registers it for the checkout it serves). A run in a lease writes
 * its copy, whose root has none: those files reach the index when the lease
 * publishes (indexPublishedFiles). The key is the checkout's own spelling,
 * whichever one the guard returned (projectRelativeTarget). Never throws.
 */
export async function indexRunFileChanges(
  run: { readonly projectPath: string },
  touched: readonly string[],
  waitMs: number = FILE_TOOL_INDEX_WAIT_MS,
): Promise<void> {
  const index = checkoutCodeIndex(run.projectPath);
  if (!index) return;
  // Filtered first: a directory delete names up to 2000 files, and each mapping reads the disk.
  const changed = touched
    .filter(isRagIndexableFile)
    .map((path) => projectRelativeTarget(run.projectPath, path))
    .filter((rel): rel is string => rel !== undefined);
  await indexChangedFiles(index, run.projectPath, changed, RUN_FILE_TOOL, waitMs);
}

/**
 * THE point where a change to `checkout`'s files reaches `index` (see the
 * module comment). `changed` are paths relative to the checkout, every file
 * the writer wrote or removed; what is on disk decides. Never throws.
 */
export async function indexChangedFiles(
  index: PublishedCodeIndex | undefined,
  checkout: string,
  changed: readonly string[],
  change: TreeChange,
  waitMs: number = INDEX_WAIT_MS,
): Promise<void> {
  if (!index) return;
  const rels = [...new Set(changed.filter(isRagIndexableFile))];
  if (rels.length === 0) return;
  const root = resolve(checkout);

  let timer: NodeJS.Timeout | undefined;
  const waited = new Promise<"waited">((done) => {
    timer = setTimeout(() => done("waited"), waitMs);
    timer.unref?.();
  });
  const update = updateIndex(index, root, rels, change);
  try {
    if ((await Promise.race([update, waited])) === "waited") {
      getLoggerSafe().warn(`Code index update still running after ${change.event} — ${change.subject} returns now, the update finishes on its own`, {
        checkout: root,
        waitedMs: waitMs,
        files: rels.length,
      });
    }
  } finally {
    clearTimeout(timer);
  }
}

async function updateIndex(
  index: PublishedCodeIndex,
  checkout: string,
  rels: readonly string[],
  change: TreeChange,
): Promise<"updated"> {
  const present = rels.filter((rel) => existsSync(resolve(checkout, rel)));
  const gone = rels.filter((rel) => !present.includes(rel));
  const failures: string[] = [];
  let indexed = 0;
  let dropped = 0;
  for (const rel of present) {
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
  for (const rel of gone) {
    try {
      await index.removeFile(resolve(checkout, rel));
      dropped++;
    } catch (err) {
      failures.push(`${rel}: ${message(err)}`);
    }
  }
  if (failures.length > 0) {
    getLoggerSafe().warn(`Files changed by ${change.event} did not reach the code index — ${change.subject} stands; the next full index brings them in`, {
      checkout,
      failures,
    });
  } else {
    getLoggerSafe().info(`Code index updated from ${change.event}`, { checkout, indexed, dropped });
  }
  return "updated";
}
