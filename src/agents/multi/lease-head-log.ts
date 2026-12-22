/**
 * What a checkout's HEAD reflog says: the commits its HEAD has pointed at, and
 * what moved it there. A lease's worktree is added with the reflog on, and git
 * then keeps writing it whatever the project's configuration says.
 */

import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

export interface HeadMove {
  readonly sha: string;
  readonly authorEmail: string;
  /** What git wrote about the move; empty for the checkout `git worktree add` made. */
  readonly subject: string;
}

/** Newest first; empty when there is no reflog to read. */
export async function readHeadLog(run: WorkspaceCommandRunner, checkout: string, timeoutMs: number): Promise<HeadMove[]> {
  const log = await run({
    command: "git",
    args: ["-C", checkout, "log", "-g", "--format=%H%x00%ae%x00%gs", "HEAD"],
    cwd: checkout,
    timeoutMs,
    maxOutput: 16 * 1024 * 1024,
  });
  if (log.exitCode !== 0) return [];
  return log.stdout.split("\n").filter(Boolean).map((line) => {
    const [sha = "", authorEmail = "", subject = ""] = line.split("\0");
    return { sha, authorEmail, subject };
  });
}

/**
 * A move that wrote a new commit, by what git writes for each. Anything else,
 * a fast-forward included, only pointed HEAD at a commit that already existed.
 */
export function wroteACommit(subject: string): boolean {
  const [action = "", ...rest] = subject.split(": ");
  const what = rest.join(": ");
  if (what === "fast-forward") return false;
  return /^(commit|cherry-pick|revert|am)\b|\((pick|reword|squash|fixup|continue|merge)\)$/.test(action)
    || what.startsWith("Merge made by");
}

/**
 * Whether every one of `shas` was made in `checkout`. False when the reflog
 * does not say so, because the commit may be the user's.
 */
export async function allMadeIn(run: WorkspaceCommandRunner, checkout: string, shas: readonly string[], timeoutMs: number): Promise<boolean> {
  const made = new Set((await readHeadLog(run, checkout, timeoutMs)).filter((m) => wroteACommit(m.subject)).map((m) => m.sha));
  return shas.every((sha) => made.has(sha));
}

/**
 * Whether everything the lease holds past `baseline` and the project's HEAD was
 * made in it. Asked of the project's HEAD, not of every ref: a commit the user
 * moved to another branch is no longer in the project's history, and a worker
 * commit built on it would carry its content back.
 */
export async function leaseHoldsOnlyItsOwn(
  run: WorkspaceCommandRunner,
  projectRoot: string,
  workspacePath: string,
  baseline: string,
  timeoutMs: number,
): Promise<boolean> {
  const head = await run({ command: "git", args: ["-C", projectRoot, "rev-parse", "--verify", "HEAD"], cwd: projectRoot, timeoutMs });
  if (head.exitCode !== 0) return false;
  const past = await run({
    command: "git",
    args: ["-C", workspacePath, "rev-list", "HEAD", "--not", baseline, head.stdout.trim()],
    cwd: workspacePath,
    timeoutMs,
  });
  if (past.exitCode !== 0) return false;
  return allMadeIn(run, workspacePath, past.stdout.split(/\s+/).filter(Boolean), timeoutMs);
}

/** The environment that makes git start a new worktree's HEAD reflog, appended to any config already passed this way. */
export function reflogOnEnv(): Record<string, string | undefined> {
  const at = Number(process.env["GIT_CONFIG_COUNT"] ?? 0) || 0;
  return { ...process.env, GIT_CONFIG_COUNT: String(at + 1), [`GIT_CONFIG_KEY_${at}`]: "core.logAllRefUpdates", [`GIT_CONFIG_VALUE_${at}`]: "true" };
}
