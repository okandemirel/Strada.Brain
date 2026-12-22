/**
 * The revision a lease's content is judged against: which one the lease was
 * seeded from, and whether the project still holds what that revision held.
 */

import { existsSync } from "node:fs";
import { join, sep } from "node:path";
import type { SeedStamp } from "./lease-seed-sidecar.js";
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

/** A stamp no file matches: the commit has to look at the content. */
export const UNVOUCHED: SeedStamp = { m: -1, s: -1, c: Number.NaN };

/**
 * The revision the lease was really seeded from, settled once seeding is over.
 *
 * Not the project's HEAD at that moment: a commit that lands while the lease is
 * being seeded is in that HEAD and not in the lease, so judging by it called the
 * commit "no change" and the worker's older copy was written over it. A temp
 * copy holds the working tree over `takenFrom`, the HEAD read before the copy.
 * A git worktree's own HEAD, its checkout (`takenFrom`) plus the seed commit,
 * holds what it was given.
 *
 * A commit also moves no file stamp when its changes were already on disk, and
 * the commit reads content only where a stamp moved. So every seeded path the
 * project committed during a worktree's seeding gets a stamp nothing matches.
 */
export async function seededRevision(
  run: WorkspaceCommandRunner,
  lease: {
    readonly sourceRoot: string;
    readonly workspacePath: string;
    readonly worktree: boolean;
    readonly takenFrom: string | undefined;
    readonly leaseSeed: ReadonlyMap<string, SeedStamp>;
    readonly sourceSeed: Map<string, SeedStamp>;
  },
): Promise<string | undefined> {
  const { sourceRoot, workspacePath, takenFrom, leaseSeed, sourceSeed } = lease;
  // Undefined: the source is not a git checkout, and no revision answers for it.
  const headAfterSeed = await readHead(run, sourceRoot);
  if (takenFrom === undefined || headAfterSeed === undefined) return undefined;
  if (!lease.worktree) return takenFrom;
  if (headAfterSeed !== takenFrom) {
    const diff = await run({
      command: "git",
      args: ["-C", sourceRoot, "diff-tree", "-r", "-z", "--name-only", "--no-renames", takenFrom, headAfterSeed],
      cwd: sourceRoot,
      timeoutMs: 60_000,
      maxOutput: 64 * 1024 * 1024,
    });
    // Unreadable: any of them may have been committed.
    const committed = diff.exitCode === 0 ? new Set(diff.stdout.split("\0")) : undefined;
    for (const rel of leaseSeed.keys()) {
      const parts = rel.split(sep);
      // A moved submodule pointer names the directory, not the files in it.
      if (!committed || parts.some((_, at) => committed.has(parts.slice(0, at + 1).join("/")))) {
        sourceSeed.set(rel, UNVOUCHED);
      }
    }
  }
  return readHead(run, workspacePath);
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
