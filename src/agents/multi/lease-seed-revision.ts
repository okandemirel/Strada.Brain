/**
 * The revision a lease's content is judged against: reading HEAD, and asking
 * whether the project still holds what that revision held.
 */

import { existsSync } from "node:fs";
import { join, sep } from "node:path";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

/** The checkout's HEAD commit, or undefined when it is not a git checkout. */
export async function readHead(run: WorkspaceCommandRunner, root: string): Promise<string | undefined> {
  // Only a git checkout has a HEAD; a plain directory (or a lease derived
  // from another lease) consults git for nothing.
  if (!existsSync(join(root, ".git"))) return undefined;
  try {
    const r = await run({ command: "git", args: ["-C", root, "rev-parse", "HEAD"], cwd: root, timeoutMs: 15_000 });
    const sha = r.stdout.trim();
    return r.exitCode === 0 && /^[0-9a-f]{40}$/.test(sha) ? sha : undefined;
  } catch {
    return undefined;
  }
}

/**
 * How the project's copy compares to the commit the lease was taken from.
 *
 * True "same" means the project's current bytes at `rel` equal what that
 * commit held — the file's mtime moved, its content did not. "unknown" is its
 * own answer: a file the seed commit does not hold (an untracked or gitignored
 * one, or no git at all) can neither confirm nor contradict a stamp, and the
 * caller decides which way that cuts.
 *
 * Compared as object ids, never as bytes. `git show` hands back the blob as
 * git STORES it, while the working tree holds it as checked out: with
 * core.autocrlf=true (the Git for Windows default) every unchanged text file
 * read as "different", and a binary asset never survived the trip through a
 * UTF-8 stdout string. `hash-object --path` applies the filters `git add`
 * would, so "same" means exactly "git sees no change here".
 */
export async function seedHeadVerdict(
  run: WorkspaceCommandRunner,
  sourceRoot: string,
  seedHead: string | undefined,
  rel: string,
  target: string,
): Promise<"same" | "different" | "unknown"> {
  if (!seedHead) return "unknown";
  const path = rel.split(sep).join("/");
  const git = (args: string[]) => run({ command: "git", args: ["-C", sourceRoot, ...args], cwd: sourceRoot, timeoutMs: 15_000 });
  try {
    const [atSeed, now] = await Promise.all([
      git(["rev-parse", "--verify", "--quiet", `${seedHead}:${path}`]),
      git(["hash-object", `--path=${path}`, "--", target]),
    ]);
    if (atSeed.exitCode !== 0 || now.exitCode !== 0) return "unknown";
    const seedId = atSeed.stdout.trim();
    const nowId = now.stdout.trim();
    if (!/^[0-9a-f]{40,64}$/.test(seedId) || !/^[0-9a-f]{40,64}$/.test(nowId)) return "unknown";
    return seedId === nowId ? "same" : "different";
  } catch {
    return "unknown";
  }
}
