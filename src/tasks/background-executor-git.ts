/**
 * git at the project's source root, for the background executor's
 * integration of a run's delivered branches (integrateMilestoneBranches).
 * Moved out of background-executor.ts, which may not grow (file-size
 * contract).
 */

import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

/** Branch names a delivery may integrate — and only when a run of ours created them. */
const INTEGRATION_BRANCH_RE = /^(milestone|feature)\//;

/** git at the source root, off the event loop. Rejects on a non-zero exit (err.code = exit status). */
export async function gitAtRoot(root: string, args: readonly string[]): Promise<string> {
  const { stdout } = await execFileAsync("git", ["-C", root, ...args], {
    encoding: "utf8",
    timeout: 30_000,
    windowsHide: true,
  });
  return stdout;
}

/** The local branches that match the integration pattern, by short name. */
export async function listIntegrationBranches(root: string): Promise<string[]> {
  const out = await gitAtRoot(root, ["for-each-ref", "--format=%(refname)", "refs/heads/"]);
  return out
    .split("\n")
    .map((ref) => ref.trim().replace(/^refs\/heads\//, ""))
    .filter((branch) => INTEGRATION_BRANCH_RE.test(branch));
}

/**
 * Every file that differs between two commits, relative to `root` (not to
 * the repository's top level), added, changed or removed. A rename is named
 * twice, by its old path and its new one; `-z` keeps a non-ASCII path
 * unquoted.
 */
export async function filesChangedBetween(root: string, from: string, to: string): Promise<string[]> {
  const out = await gitAtRoot(root, ["diff", "--name-only", "-z", "--no-renames", "--relative", from, to]);
  return out.split("\0").filter((rel) => rel.length > 0);
}

/** What git leaves in its directory while each of these waits for the person to finish it. */
const UNFINISHED: ReadonlyArray<readonly [marker: string, operation: string]> = [
  ["MERGE_HEAD", "merge"],
  ["rebase-merge", "rebase"],
  ["rebase-apply", "rebase"],
  ["CHERRY_PICK_HEAD", "cherry-pick"],
  ["REVERT_HEAD", "revert"],
];

/** The operation somebody left unfinished in this checkout, or null. */
async function unfinishedOperation(root: string): Promise<string | null> {
  for (const [marker, operation] of UNFINISHED) {
    const path = (await gitAtRoot(root, ["rev-parse", "--git-path", marker])).trim();
    if (existsSync(resolve(root, path))) return operation;
  }
  return null;
}

/**
 * `git merge --no-ff` of one delivered branch into the checkout. It does not
 * start over an unfinished merge, rebase, cherry-pick or revert, and it aborts
 * only a merge it started itself: the abort after a refused merge used to
 * discard the conflict resolutions of the person's own.
 */
export async function mergeDeliveredBranch(root: string, branch: string): Promise<void> {
  const busy = await unfinishedOperation(root);
  if (busy) throw new Error(`a ${busy} is unfinished in ${root}; ${branch} waits for the next delivery`);
  try {
    // No `-X ours`: it resolved every conflicting hunk in favour of the
    // current branch and then logged "Integrated" — a full integration
    // claimed while the milestone's side was silently discarded. A real
    // conflict fails into the caller's manual-integration path.
    await gitAtRoot(root, ["merge", "--no-ff", `refs/heads/${branch}`, "-m", `integrate ${branch} (post-delivery)`]);
  } catch (error) {
    if ((await unfinishedOperation(root)) === "merge") await gitAtRoot(root, ["merge", "--abort"]).catch(() => {});
    throw error;
  }
}
