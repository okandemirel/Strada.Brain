/**
 * The commits a git-worktree lease holds: which of them are the worker's, and
 * the salvage branch that keeps those the project did not receive.
 */

import { basename } from "node:path";
import { getLoggerSafe } from "../../utils/logger.js";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

/** Author of the lease's seed commit; the one commit in a lease that is never the agent's. */
export const LEASE_SEED_EMAIL = "lease@strada.local";

export interface LeaseCommit {
  readonly sha: string;
  readonly authorName: string;
  readonly authorEmail: string;
  readonly message: string;
}

/**
 * The lease's own commits, oldest first — and whether every one of them
 * could be READ (`onUnreadable`). The seed commit (the project's uncommitted
 * state, authored by the lease itself) is not the agent's and is left out.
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
  onUnreadable: () => void = () => {},
): Promise<LeaseCommit[]> {
  const git = (args: string[]) => run({ command: "git", args: ["-C", workspacePath, ...args], cwd: workspacePath, timeoutMs });
  const list = await git(["rev-list", "--reverse", "HEAD", "--not", "--branches", "--tags", "--remotes"]);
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
 * source repo is all it takes to keep them. Best-effort, never blocks removal.
 */
export async function preserveLeaseCommits(
  run: WorkspaceCommandRunner,
  projectRoot: string,
  workspacePath: string,
  timeoutMs: number,
  replayed: ReadonlySet<string> = new Set(),
): Promise<void> {
  try {
    const commits = await listLeaseCommits(run, workspacePath, timeoutMs);
    const stranded = commits.filter((c) => !replayed.has(c.sha));
    if (stranded.length === 0) return;
    const sha = stranded[stranded.length - 1]!.sha;
    const branch = `lease-salvage/${basename(workspacePath)}`;
    const result = await run({ command: "git", args: ["-C", projectRoot, "branch", "--force", branch, sha], cwd: projectRoot, timeoutMs });
    if (result.exitCode === 0) {
      getLoggerSafe().info("Preserved lease commits on a salvage branch", {
        branch,
        commits: stranded.length,
        replayedIntoProject: replayed.size,
      });
    }
  } catch {
    // Preservation is best-effort; removal proceeds regardless.
  }
}
