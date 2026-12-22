/**
 * A worktree lease is published file by file, so what it holds is the worker's
 * work only while it stands on the history it was seeded on. After a switch to
 * another branch or commit, every file that differs reads as the worker's edit,
 * the user's uncommitted work included.
 */

import { basename, join } from "node:path";
import { getLoggerSafe } from "../../utils/logger.js";
import { LEASE_SEED_EMAIL } from "./lease-commit-list.js";
import { readHeadLog, wroteACommit, type HeadMove } from "./lease-head-log.js";
import type { LeaseBaseline } from "./lease-seed-sidecar.js";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

/**
 * Whether HEAD was switched or reset onto a commit the lease neither was seeded
 * with nor made. Read off its reflog, newest first, back to the baseline:
 * commits, merges and rebases build on what was there and are walked through.
 */
function leftItsBaseline(log: readonly HeadMove[], baseline: string): boolean {
  for (let i = 0; i < log.length; ) {
    const move = log[i]!;
    if (move.sha === baseline) return false;
    // A switch that moved nothing (`checkout -b`, `stash`) brought nothing in.
    if (!/^(checkout|reset): /.test(move.subject) || log[i + 1]?.sha === move.sha) {
      i++;
      continue;
    }
    // Back onto a commit of its own: judge what that one was made on.
    const own = log.findIndex((m, at) => at > i && m.sha === move.sha && wroteACommit(m.subject));
    if (own < 0) return true;
    i = own;
  }
  return false;
}

/** Undefined when the lease may be published, else the moves of its HEAD. */
async function switchedAway(run: WorkspaceCommandRunner, workspacePath: string, baseline: string, timeoutMs: number): Promise<HeadMove[] | undefined> {
  const trees = await run({ command: "git", args: ["-C", workspacePath, "rev-parse", "HEAD^{tree}", `${baseline}^{tree}`], cwd: workspacePath, timeoutMs });
  const [now, seeded] = trees.stdout.split(/\s+/);
  // Another commit with the very same files moved nothing.
  if (trees.exitCode === 0 && now !== undefined && now === seeded) return undefined;
  const log = await readHeadLog(run, workspacePath, timeoutMs);
  return leftItsBaseline(log, baseline) ? log : undefined;
}

/**
 * Why a lease must not be published, or undefined when it may. The newest commit
 * made in a refused lease goes onto a salvage branch, because HEAD no longer
 * leads to it and release() would leave it unreachable.
 */
export async function switchedLeaseRefusal(
  run: WorkspaceCommandRunner,
  projectRoot: string,
  workspacePath: string,
  baseline: LeaseBaseline | undefined,
  timeoutMs: number,
): Promise<string | undefined> {
  if (baseline === undefined) return undefined;
  let log = await switchedAway(run, workspacePath, baseline.commit, timeoutMs);
  // A submodule is a checkout of its own, published file by file with the rest.
  for (const [subPath, head] of Object.entries(baseline.submodules)) {
    log ??= (await switchedAway(run, join(workspacePath, subPath), head, timeoutMs)) && [];
  }
  if (!log) return undefined;
  // Its own commits only: a submodule's stay in the lease, which is kept.
  const made = log.find((m) => wroteACommit(m.subject) && m.authorEmail !== LEASE_SEED_EMAIL);
  let kept = "";
  if (made) {
    const branch = `lease-salvage/${basename(workspacePath)}-before-switch`;
    const result = await run({ command: "git", args: ["-C", projectRoot, "branch", "--force", branch, made.sha], cwd: projectRoot, timeoutMs });
    if (result.exitCode === 0) kept = `; its commits are on ${branch}`;
  }
  getLoggerSafe().warn("Lease NOT published — its checkout was switched to another branch or commit", { workspacePath, kept });
  return `(the whole commit): the workspace was switched to another branch or commit, so its files are not this run's work on the project — nothing was published${kept}`;
}
