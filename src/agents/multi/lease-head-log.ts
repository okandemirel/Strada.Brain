/**
 * What a checkout's HEAD reflog says: the commits its HEAD has pointed at, and
 * what moved it there.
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
