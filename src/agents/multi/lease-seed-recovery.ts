/**
 * The seed a salvage judges a crashed lease by, when the previous version wrote
 * it: that sidecar names no revision that can be trusted, because the HEAD it
 * recorded was read after seeding and may hold a commit the lease never got.
 */

import { statSync } from "node:fs";
import { join } from "node:path";
import { LEASE_SEED_EMAIL } from "./lease-commit-list.js";
import { readHeadLog } from "./lease-head-log.js";
import { seedHeadVerdict, UNVOUCHED } from "./lease-seed-revision.js";
import type { PersistedLeaseSeed, SeedStamp } from "./lease-seed-sidecar.js";
import { listSubmodulePaths } from "./lease-submodule-replay.js";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

/**
 * A worktree lease still says what it was given: its checkout, or the seed
 * commit on top of it. A seeded file is judged by content against that, whether
 * or not a stamp moved, because a commit made during seeding moves none. When
 * the lease can no longer say, every change it holds is kept for review.
 *
 * A temp copy copied the working tree itself, so its stamps already answer.
 */
export async function recoverSeed(
  run: WorkspaceCommandRunner,
  projectRoot: string,
  workspacePath: string,
  seed: PersistedLeaseSeed | undefined,
  timeoutMs: number,
): Promise<PersistedLeaseSeed | undefined> {
  if (!seed?.revisionUnrecorded || !statSync(join(workspacePath, ".git"), { throwIfNoEntry: false })?.isFile()) return seed;
  const moves = await readHeadLog(run, workspacePath, timeoutMs);
  const checkout = moves.at(-1);
  // Without the entry `git worktree add` wrote, the log does not reach back to what was given.
  const given = checkout?.subject === ""
    ? [...moves].reverse().find((m) => m.authorEmail === LEASE_SEED_EMAIL && m.subject.startsWith("commit: lease seed:"))?.sha ?? checkout.sha
    : undefined;
  const held = given
    ? await pathsTheProjectChanged(run, projectRoot, workspacePath, given, seed.leaseSeed, timeoutMs)
    : [...seed.leaseSeed.keys()];
  const sourceSeed = new Map(seed.sourceSeed);
  for (const rel of held) sourceSeed.set(rel, UNVOUCHED);
  return { ...seed, seedHead: given, sourceSeed };
}

/** The seeded paths where the project no longer holds what `given` does, submodules included. */
async function pathsTheProjectChanged(
  run: WorkspaceCommandRunner,
  projectRoot: string,
  workspacePath: string,
  given: string,
  leaseSeed: ReadonlyMap<string, SeedStamp>,
  timeoutMs: number,
): Promise<string[]> {
  const git = (cwd: string, args: string[]) =>
    run({ command: "git", args: ["-C", cwd, ...args], cwd, timeoutMs, maxOutput: 64 * 1024 * 1024 });
  const checkouts: Array<[prefix: string, revision: string]> = [["", given]];
  for (const subPath of await listSubmodulePaths(run, workspacePath, timeoutMs)) {
    const pointer = await git(workspacePath, ["rev-parse", "--verify", "--quiet", `${given}:${subPath}`]);
    checkouts.push([subPath, pointer.stdout.trim()]);
  }
  const held: string[] = [];
  for (const [prefix, revision] of checkouts) {
    const root = join(projectRoot, prefix);
    const diff = await git(root, ["diff", "--name-only", "--no-renames", "-z", revision, "--"]);
    if (diff.exitCode !== 0) {
      const under = join(prefix, "/");
      held.push(...[...leaseSeed.keys()].filter((rel) => !prefix || rel.startsWith(under)));
      continue;
    }
    for (const path of diff.stdout.split("\0").filter(Boolean)) {
      const rel = join(prefix, path);
      // The diff also names a file git does not track there, so each one is confirmed by its bytes.
      if (leaseSeed.has(rel) && (await seedHeadVerdict(run, root, revision, path, join(projectRoot, rel))) !== "same") held.push(rel);
    }
  }
  return held;
}
