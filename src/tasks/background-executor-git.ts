/**
 * git at the project's source root, for the background executor's
 * integration of a run's delivered branches (integrateMilestoneBranches).
 * Moved out of background-executor.ts, which may not grow (file-size
 * contract).
 */

import { execFile } from "node:child_process";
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
