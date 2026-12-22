/**
 * The seed of a worktree lease: what the project holds that its HEAD does not.
 */

import { cpSync, existsSync, lstatSync, mkdirSync, rmSync } from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { isAtOrInside } from "../../common/path-containment.js";
import { getLoggerSafe } from "../../utils/logger.js";
import { LEASE_SEED_EMAIL } from "./lease-commit-list.js";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

/**
 * Upper bound on uncommitted paths OUTSIDE the project's own content that are
 * copied into a workspace, so a repo with a huge dirty tree of build output
 * cannot turn every lease into a full project copy.
 *
 * The project's content (Assets/, Packages/, ProjectSettings/, src/, the
 * style profile, .gitmodules) is never counted against it. Audited
 * 2026-09-10: the cap used to apply to everything, and a file the lease was
 * not seeded with is one the agent "wrote blind" — its work is quarantined at
 * commit and deleted with the lease. A Unity project routinely carries more
 * than 2000 uncommitted paths under Assets/, so the agent's edits to the
 * paths past the cut were being thrown away.
 */
const MAX_UNCOMMITTED_ENTRIES = 2000;
/** Paths the lease must always be seeded with: the project's own content. */
const PROJECT_CONTENT_RE = /^(?:\.gitmodules$|style\.json$|Assets[/\\]|Packages[/\\]|ProjectSettings[/\\]|src[/\\])/;
/** Ceiling for `git status -z` output; a large Unity project runs to hundreds of KB. */
const GIT_STATUS_MAX_OUTPUT_BYTES = 32 * 1024 * 1024;

interface PorcelainEntry {
  readonly path: string;
  readonly deleted: boolean;
}

/**
 * Parse `git status --porcelain=v1 -uall -z`.
 *
 * NUL-separated rather than line-based because paths may contain newlines, and
 * the line-based form quotes and escapes them instead. Rename and copy entries
 * carry a second NUL-terminated field (the original path) which must be
 * consumed, and whose file has to go from the workspace.
 */
function parsePorcelainZ(stdout: string): PorcelainEntry[] {
  const fields = stdout.split("\0");
  const entries: PorcelainEntry[] = [];

  for (let i = 0; i < fields.length; i++) {
    const field = fields[i];
    if (!field || field.length < 4) continue;
    const x = field[0]!;
    const y = field[1]!;
    const path = field.slice(3);
    if (!path) continue;

    if (x === "R" || x === "C") {
      const original = fields[++i];
      if (original) entries.push({ path: original, deleted: x === "R" });
      entries.push({ path, deleted: false });
      continue;
    }
    entries.push({ path, deleted: x === "D" || y === "D" });
  }

  return entries;
}

/** Git on a submodule's checkout in the lease; a lease without that checkout is not handed out. */
async function inCheckout(run: WorkspaceCommandRunner, cwd: string, args: string[], timeoutMs: number): Promise<void> {
  const result = await run({ command: "git", args: ["-C", cwd, ...args], cwd, timeoutMs });
  if (result.exitCode === 0) return;
  getLoggerSafe().warn("Could not check a submodule out in the worktree — the workspace is copied instead", {
    stderr: result.stderr.trim().slice(0, 200),
  });
  throw new Error("the lease's submodule checkout failed");
}

/** The repository of `source`, cloned to `target` with no file written and no way back to it. */
async function cloneWithoutFiles(run: WorkspaceCommandRunner, source: string, target: string, timeoutMs: number): Promise<void> {
  rmSync(target, { recursive: true, force: true });
  await inCheckout(run, dirname(target), [
    "-c", "protocol.file.allow=always", "clone", "-q", "--no-checkout", "-c", "core.logAllRefUpdates=true", source, target,
  ], timeoutMs);
  // A push from the lease would otherwise write into the project's checkout.
  await inCheckout(run, target, ["remote", "remove", "origin"], timeoutMs);
}

/**
 * Carry the project's uncommitted state into the fresh worktree.
 *
 * `git worktree add ... HEAD` seeds from the last commit, so everything the
 * user has not committed — edits in progress, new files, deletions — is absent
 * from the workspace the agent works in. Asked to fix a bug in a file the user
 * just edited, the agent reads the committed version instead and fixes
 * something that is no longer there.
 *
 * Measured: the supported setup flow runs `git submodule add` for Strada.Core
 * and Strada.MCP and does not commit, so a task started right after setup got
 * a workspace with no .gitmodules and no framework at all — even with the
 * submodule checkout above, which has nothing to check out from a HEAD that
 * predates the install.
 *
 * commit() is unaffected: both seed snapshots are taken after this runs, so a
 * file copied in here and never written to reads as "present at seed time,
 * not agent work" and does not travel back.
 */
export async function syncUncommittedState(seed: {
  run: WorkspaceCommandRunner;
  projectRoot: string;
  leaseRoot: string;
  workspacePath: string;
  timeoutMs: number;
  /** Top-level names the lease neither copies nor commits. */
  leavesOut: (firstSegment: string) => boolean;
}): Promise<void> {
  const { run, projectRoot, leaseRoot, workspacePath, timeoutMs, leavesOut } = seed;
  const result = await run({
    command: "git",
    args: ["-C", projectRoot, "status", "--porcelain=v1", "-uall", "-z"],
    cwd: projectRoot,
    timeoutMs,
    // This output is data, not a log. The default runner keeps the TAIL when
    // output grows past its cap, and a Unity project's `git status -uall` runs
    // to hundreds of kilobytes because Library/ is untracked.
    //
    // Measured: a project with thousands of uncommitted paths had its first
    // entries cut away — .gitmodules, both submodules and every
    // Assets/Modules file — leaving only Library/. The workspace was seeded
    // with Unity's cache and none of the project's code, git exited 0, and
    // nothing reported a thing.
    maxOutput: GIT_STATUS_MAX_OUTPUT_BYTES,
  });

  if (result.exitCode !== 0) {
    getLoggerSafe().warn("Could not read uncommitted project state for the workspace", {
      stderr: result.stderr.trim().slice(0, 300),
      consequence: "the agent sees the last commit, not the user's working tree",
    });
    return;
  }

  // A complete -z listing ends with a NUL. Anything else means the output was
  // cut, and a truncated list would seed a workspace that looks whole.
  if (result.stdout.length > 0 && !result.stdout.endsWith("\0")) {
    getLoggerSafe().warn("Uncommitted project state was truncated; workspace seeded from HEAD only", {
      bytes: result.stdout.length,
      consequence: "the agent may not see files the user has not committed",
    });
    return;
  }

  // Filter through the SAME excludes the seed/commit walks use, BEFORE the
  // budget is applied. Unfiltered, an untracked Unity Library/ (thousands of
  // cache paths, byte-sorted ahead of Packages/) spent the whole budget and
  // the truncation dropped .gitmodules, both submodules and ProjectSettings —
  // the workspace was seeded with cache and none of the project's code.
  const entries = parsePorcelainZ(result.stdout).filter(({ path: rel }) => {
    const firstSegment = rel.split(/[/\\]/, 1)[0];
    if (!firstSegment) return true;
    return !leavesOut(firstSegment);
  });
  // The project's content is always seeded in full; only what lies outside
  // it (stray root files, docs, tool output) is bounded. style.json counts
  // as content: the GDD-derived style profile is written to the project
  // root untracked, and every generator reads it from the lease — dropped,
  // generation silently falls back to stock. (Stable: git's order is kept.)
  const content = entries.filter((e) => PROJECT_CONTENT_RE.test(e.path));
  const other = entries.filter((e) => !PROJECT_CONTENT_RE.test(e.path));
  const applied = [...content, ...other.slice(0, MAX_UNCOMMITTED_ENTRIES)];
  if (entries.length > applied.length) {
    // Never silently truncate: a partially seeded workspace that looks whole
    // is worse than one the log says is partial.
    getLoggerSafe().warn("Project has more uncommitted paths outside its content than the workspace seeds", {
      total: entries.length,
      seeded: applied.length,
      skipped: entries.length - applied.length,
      contentSeededInFull: content.length,
    });
  }

  for (const { path: rel, deleted } of applied) {
    // The lease root can sit inside the project; seeding a workspace with the
    // contents of other workspaces would recurse.
    const source = join(projectRoot, rel);
    const target = join(workspacePath, rel);
    if (isAtOrInside(leaseRoot, source)) continue;

    if (deleted || !existsSync(source)) {
      rmSync(target, { recursive: true, force: true });
      continue;
    }
    mkdirSync(dirname(target), { recursive: true });
    // verbatimSymlinks: a relative link stays relative. Dereferenced, an
    // uncommitted `../Shared` link was rewritten to an absolute path into
    // the REAL project, and the agent's writes through it landed there
    // before any commit (review 2026-09-07).
    // A nested `.git` FILE is a submodule's pointer: copied, it resolves to
    // nothing from the lease (or to the project's own git dir) and git stops
    // working there. A git dir travels only where the lease has no checkout of
    // its own, so an embedded repository stays one.
    const travels = (from: string): boolean =>
      basename(from) !== ".git" || (lstatSync(from).isDirectory() && !existsSync(join(workspacePath, relative(projectRoot, from))));
    // A `.git` file with no checkout under it in the lease: a submodule added
    // but not committed, so HEAD has no gitlink and none was checked out. Seeded
    // as plain files, a commit of them would replace the project's gitlink.
    const pointer = join(source, ".git");
    const unchecked = lstatSync(source).isDirectory() && existsSync(pointer) && lstatSync(pointer).isFile() && !existsSync(join(target, ".git"));
    if (unchecked) await cloneWithoutFiles(run, source, target, timeoutMs);
    cpSync(source, target, { recursive: true, force: true, verbatimSymlinks: true, filter: travels });
    // Its index is HEAD's only now, so the files just copied read as they do in
    // the project, a deleted one included.
    if (unchecked) await inCheckout(run, target, ["reset", "-q"], timeoutMs);
  }

  // The synced working state becomes the worktree's BASELINE commit. Left
  // as uncommitted modifications on the detached HEAD, a routine `git
  // stash` / `checkout -- .` / `reset --hard` by the agent reverted the
  // user's WIP to HEAD with a fresh mtime, and the commit-back copied HEAD
  // over the user's edits as "agent work" (review 2026-09-07).
  if (applied.length > 0) {
    const git = (args: string[]) => run({ command: "git", args: ["-C", workspacePath, ...args], cwd: workspacePath, timeoutMs });
    let step = await git(["add", "-A"]);
    if (step.exitCode === 0) {
      step = await git([
        "-c", "user.name=Strada.Brain lease", "-c", `user.email=${LEASE_SEED_EMAIL}`, "-c", "commit.gpgsign=false",
        // Empty when the only changes are inside a submodule's own checkout.
        "commit", "-q", "--no-verify", "--allow-empty", "--allow-empty-message", "-m",
        "lease seed: the project's uncommitted working state (baseline, never pushed)",
      ]);
    }
    // Without its baseline the lease would hold the user's work uncommitted,
    // one `checkout -- .` away from HEAD, which the commit would copy back.
    if (step.exitCode !== 0) {
      getLoggerSafe().warn("Could not commit the seeded working state in the worktree — the workspace is copied instead", {
        stderr: step.stderr.trim().slice(0, 200),
      });
      throw new Error("the lease's baseline commit failed");
    }
  }
}
