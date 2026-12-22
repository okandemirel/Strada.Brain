/**
 * The commits a git-worktree lease holds: which of them are the worker's, and
 * the salvage branch that keeps those the project did not receive.
 */

import { statSync } from "node:fs";
import { basename, join } from "node:path";
import { getLoggerSafe } from "../../utils/logger.js";
import type { LeaseBaseline } from "./lease-seed-sidecar.js";
import { readHead } from "./lease-seed-revision.js";
import { listSubmodulePaths } from "./lease-submodule-replay.js";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

export { leaseHoldsOnlyItsOwn, reflogOnEnv } from "./lease-head-log.js";

/** Author of the lease's seed commit; the one commit in a lease that is never the agent's. */
export const LEASE_SEED_EMAIL = "lease@strada.local";

export interface LeaseCommit {
  readonly sha: string;
  readonly authorName: string;
  readonly authorEmail: string;
  readonly message: string;
}

/**
 * Where the worker's commits start: the lease's HEAD once seeding is over, seed
 * commit included, and that of each submodule it checked out.
 */
export async function readLeaseBaseline(run: WorkspaceCommandRunner, workspacePath: string, timeoutMs: number): Promise<LeaseBaseline | undefined> {
  const commit = await readHead(run, workspacePath);
  if (commit === undefined) return undefined;
  const submodules: Record<string, string> = {};
  for (const subPath of await listSubmodulePaths(run, workspacePath, timeoutMs)) {
    const head = await readHead(run, join(workspacePath, subPath));
    if (head !== undefined) submodules[subPath] = head;
  }
  return { commit, submodules };
}

/**
 * The lease's own commits, oldest first — and whether every one of them
 * could be READ (`onUnreadable`). The seed commit (the project's uncommitted
 * state, authored by the lease itself) is not the agent's and is left out.
 *
 * Only what came after `baseline`. "On no branch" alone also named the
 * user's own commits that they amended, rebased away or dropped while the lease
 * ran, and replay put them back. The list can still hold such commits: without a
 * baseline (a lease seeded by an older version), or when the lease merged or
 * fast-forwarded to the user's branch during the run. It is fit for a salvage
 * branch as it stands; replay also asks `leaseHoldsOnlyItsOwn`.
 *
 * A `git show` that failed used to drop its commit from the list, so a
 * two-commit series looked like a one-commit series and the replay published
 * the prefix with `skipped: 0` (Codex 2026-09-12 T#4). An unreadable commit
 * is not an absent commit.
 *
 * This used to be `rev-list --count HEAD --not --all`, which always answers
 * 0: `--all` includes HEAD itself, so no commit is ever "not in --all".
 * Measured 2026-09-10 in a live project's repository: worker commits from
 * the day before dangling in the object store, zero salvage branches, zero
 * "Preserved lease commits" log lines — the salvage had never fired once.
 */
export async function listLeaseCommits(
  run: WorkspaceCommandRunner,
  workspacePath: string,
  timeoutMs: number,
  baseline: string | undefined,
  onUnreadable: () => void = () => {},
): Promise<LeaseCommit[]> {
  const git = (args: string[]) => run({ command: "git", args: ["-C", workspacePath, ...args], cwd: workspacePath, timeoutMs });
  const list = await git(["rev-list", "--reverse", "HEAD", "--not", ...(baseline ? [baseline] : []), "--branches", "--tags", "--remotes"]);
  if (list.exitCode !== 0) return [];
  const commits: LeaseCommit[] = [];
  for (const sha of list.stdout.split(/\s+/).filter(Boolean)) {
    const show = await git(["show", "-s", "--format=%an%x00%ae%x00%B", sha]);
    if (show.exitCode !== 0) {
      onUnreadable();
      continue;
    }
    const [authorName = "", authorEmail = "", ...rest] = show.stdout.split("\0");
    if (authorEmail === LEASE_SEED_EMAIL) continue;
    commits.push({ sha, authorName, authorEmail, message: rest.join("\0").trim() });
  }
  return commits;
}

/**
 * Keep commits the agent made inside the worktree reachable.
 *
 * A worktree is created --detach, so "commit per logical unit" prompts
 * produce commits on a detached HEAD that become unreachable the moment the
 * worktree is removed — a sprint's whole commit history silently garbage-
 * collectable. The objects already live in the shared store; a branch in the
 * source repo is all it takes to keep them. Never throws; false means commits
 * the project did not receive could not be put on the branch.
 */
export async function preserveLeaseCommits(
  run: WorkspaceCommandRunner,
  projectRoot: string,
  workspacePath: string,
  timeoutMs: number,
  baseline: string | undefined,
  replayed: ReadonlySet<string> = new Set(),
): Promise<boolean> {
  try {
    // A temp copy has no commits of its own, and git run in it may answer for a repository around it.
    if (!statSync(join(workspacePath, ".git"), { throwIfNoEntry: false })?.isFile()) return true;
    const commits = await listLeaseCommits(run, workspacePath, timeoutMs, baseline);
    const stranded = commits.filter((c) => !replayed.has(c.sha));
    if (stranded.length === 0) return true;
    const sha = stranded[stranded.length - 1]!.sha;
    const branch = `lease-salvage/${basename(workspacePath)}`;
    const result = await run({ command: "git", args: ["-C", projectRoot, "branch", "--force", branch, sha], cwd: projectRoot, timeoutMs });
    if (result.exitCode === 0) {
      getLoggerSafe().info("Preserved lease commits on a salvage branch", {
        branch,
        commits: stranded.length,
        replayedIntoProject: replayed.size,
      });
      return true;
    }
    getLoggerSafe().warn("Could not put lease commits on a salvage branch", { branch, commits: stranded.length, stderr: result.stderr.trim().slice(0, 200) });
  } catch (err) {
    getLoggerSafe().warn("Could not preserve lease commits", { workspacePath, error: err instanceof Error ? err.message : String(err) });
  }
  return false;
}

/** The lease's CURRENT sha for each path; undefined = could not be read. */
export async function hashLeasePaths(
  run: WorkspaceCommandRunner,
  workspacePath: string,
  paths: readonly string[],
  timeoutMs: number,
): Promise<Map<string, string | undefined>> {
  const out = new Map<string, string | undefined>();
  const hash = async (chunk: readonly string[]): Promise<boolean> => {
    const hashed = await run({
      command: "git",
      args: ["-C", workspacePath, "hash-object", "--", ...chunk],
      cwd: workspacePath,
      timeoutMs,
      maxOutput: 4 * 1024 * 1024,
    });
    if (hashed.exitCode !== 0) return false;
    const shas = hashed.stdout.trim().split("\n").map((l) => l.trim());
    if (shas.length !== chunk.length) return false;
    chunk.forEach((path, at) => out.set(path, shas[at]?.length === 40 ? shas[at] : undefined));
    return true;
  };
  // One unreadable path fails its whole batch. Asking again ONE AT A TIME
  // turned a 26 000-path tree with one bad file per batch into 26 260 git
  // invocations; halving the failed batch finds the bad paths in log time
  // (Codex 2026-09-12 Q#7).
  const resolve = async (chunk: readonly string[]): Promise<void> => {
    if (chunk.length === 0 || await hash(chunk)) return;
    if (chunk.length === 1) {
      out.set(chunk[0]!, undefined);
      return;
    }
    const half = Math.floor(chunk.length / 2);
    await resolve(chunk.slice(0, half));
    await resolve(chunk.slice(half));
  };
  for (let i = 0; i < paths.length; i += 100) {
    await resolve(paths.slice(i, i + 100));
  }
  return out;
}

/** One path a lease commit changed. */
export interface LeaseDiffEntry {
  readonly mode: string;
  readonly sha: string;
  readonly path: string;
  readonly status: string;
  /** A gitlink on either side — a pointer, not one of the agent's files. */
  readonly submodule: boolean;
}

/** What each lease commit changed, read ONCE for the whole series; undefined for one that could not be read. */
export async function readCommitDiffs(
  run: WorkspaceCommandRunner,
  workspacePath: string,
  commits: readonly LeaseCommit[],
  timeoutMs: number,
): Promise<Map<string, LeaseDiffEntry[] | undefined>> {
  const perCommit = new Map<string, LeaseDiffEntry[] | undefined>();
  for (const commit of commits) {
    const raw = await run({
      command: "git",
      args: ["-C", workspacePath, "diff-tree", "--no-commit-id", "--no-renames", "--root", "-r", "-z", "--raw", commit.sha],
      cwd: workspacePath,
      timeoutMs,
      maxOutput: 64 * 1024 * 1024,
    });
    if (raw.exitCode !== 0) { perCommit.set(commit.sha, undefined); continue; }
    const fields = raw.stdout.split("\0");
    const entries: LeaseDiffEntry[] = [];
    for (let i = 0; i + 1 < fields.length; i += 2) {
      const m = /^:(\d{6}) (\d{6}) [0-9a-f]+ ([0-9a-f]+) ([A-Z])/.exec(fields[i]!);
      const path = fields[i + 1]!;
      if (!m || !path) continue;
      entries.push({ mode: m[2]!, sha: m[3]!, status: m[4]!, path, submodule: m[1] === "160000" || m[2] === "160000" });
    }
    perCommit.set(commit.sha, entries);
  }
  return perCommit;
}
