/**
 * Replay of the commits a worker made inside a submodule of its lease.
 */

import { existsSync } from "node:fs";
import { basename, join } from "node:path";
import { isFrameworkPackagePath } from "../../security/framework-package-path.js";
import { getLoggerSafe } from "../../utils/logger.js";
import { allMadeIn } from "./lease-head-log.js";
import type { WorkspaceCommandRunner } from "./workspace-lease-manager.js";

/** The paths of the lease's submodules, as its .gitmodules names them. */
export async function listSubmodulePaths(commandRunner: WorkspaceCommandRunner, workspacePath: string, timeoutMs: number): Promise<string[]> {
  if (!existsSync(join(workspacePath, ".gitmodules"))) return [];
  const listing = await commandRunner({
    command: "git",
    args: ["-C", workspacePath, "config", "--file", ".gitmodules", "--get-regexp", "^submodule\\..*\\.path$"],
    cwd: workspacePath,
    timeoutMs,
  });
  if (listing.exitCode !== 0) return [];
  return listing.stdout
    .split("\n")
    .map((line) => line.trim().split(/\s+/).slice(1).join(" "))
    .filter(Boolean);
}

/**
 * Commits the agent made INSIDE a submodule of its worktree (2026-09-10).
 *
 * The parent replay (workspace-lease-manager.ts) skips gitlink entries (mode 160000) — a pointer is
 * not the agent's file — and a worktree's submodule checkout has its own git
 * dir under .git/worktrees/<lease>/modules, so the commits it holds were
 * never reachable from the project's submodule and died with the worktree.
 * A framework developed side by side with a project (Strada.Core as a
 * submodule) lost every fix the agent made to it.
 *
 * For each submodule the lease checked out: fetch its commits into the
 * project's submodule repository, and move that repository's HEAD (and
 * index) to the lease's head when the project's head is an ancestor of it —
 * the copy-back already wrote the files, this records the history. The
 * parent's gitlink is left as an uncommitted change for the next project
 * commit, and named in the log. A submodule whose heads have diverged is
 * skipped and said so; nothing is force-moved.
 *
 * Only commits made in the lease after its baseline move the project. When the
 * project's submodule no longer holds that baseline (the user dropped or
 * rewrote a commit the lease was built on), the baseline is unknown, or the
 * lease took in a commit the project's submodule does not hold, the lease's
 * head is kept on a salvage branch there and HEAD stays.
 */
export async function replaySubmoduleCommits(
  commandRunner: WorkspaceCommandRunner,
  sourceRoot: string,
  workspacePath: string,
  timeoutMs: number,
  baselines: Readonly<Record<string, string>> | undefined,
): Promise<Array<{ path: string; replayed: number; note?: string }>> {
  const out: Array<{ path: string; replayed: number; note?: string }> = [];
  const paths = await listSubmodulePaths(commandRunner, workspacePath, timeoutMs);
  for (const subPath of paths) {
    const leaseSub = join(workspacePath, subPath);
    const projectSub = join(sourceRoot, subPath);
    if (!existsSync(join(leaseSub, ".git")) || !existsSync(join(projectSub, ".git"))) continue;
    const run = (cwd: string, args: string[]) =>
      commandRunner({ command: "git", args: ["-C", cwd, ...args], cwd, timeoutMs });
    const leaseHead = (await run(leaseSub, ["rev-parse", "--verify", "HEAD"])).stdout.trim();
    const projectHead = (await run(projectSub, ["rev-parse", "--verify", "HEAD"])).stdout.trim();
    const baseline = baselines?.[subPath];
    if (!leaseHead || !projectHead || leaseHead === projectHead || leaseHead === baseline) continue;
    // A framework submodule is upstream's code at a recorded commit: an
    // agent's commits in it are not moved into the project (WP-1.2).
    if (isFrameworkPackagePath(subPath)) {
      out.push({ path: subPath, replayed: 0, note: "a Strada framework package — agent commits in it are not replayed" });
      getLoggerSafe().warn("Lease submodule commits NOT replayed — a Strada framework package", { submodule: subPath });
      continue;
    }
    const keepAside = async (why: string): Promise<void> => {
      const branch = `lease-salvage/${basename(workspacePath)}`;
      const kept = await run(projectSub, ["-c", "protocol.file.allow=always", "fetch", "-q", leaseSub, `+${leaseHead}:refs/heads/${branch}`]);
      const where = kept.exitCode === 0 ? `kept on ${branch}` : `could not be kept: ${kept.stderr.trim().slice(0, 160)}`;
      out.push({ path: subPath, replayed: 0, note: `${why} — the lease's submodule commits were not replayed; ${where}` });
      getLoggerSafe().warn("Lease submodule commits NOT replayed", { submodule: subPath, why, branch, kept: kept.exitCode === 0 });
    };
    if (baseline === undefined || (await run(projectSub, ["merge-base", "--is-ancestor", baseline, projectHead])).exitCode !== 0) {
      await keepAside(baseline === undefined
        ? "where the lease's commits start is unknown"
        : "the project's submodule no longer holds the commit the lease was built on");
      continue;
    }
    const ahead = await run(leaseSub, ["rev-list", "--reverse", `${projectHead}..${leaseHead}`]);
    const shas = ahead.exitCode === 0 ? ahead.stdout.split(/\s+/).filter(Boolean) : [];
    if (shas.length === 0) {
      out.push({ path: subPath, replayed: 0, note: "the lease's submodule head is not ahead of the project's — nothing to replay" });
      continue;
    }
    const behind = await run(leaseSub, ["merge-base", "--is-ancestor", projectHead, leaseHead]);
    if (behind.exitCode !== 0) {
      out.push({ path: subPath, replayed: 0, note: `the project's submodule head ${projectHead.slice(0, 8)} moved away from the lease's base — ${shas.length} commit(s) left in the lease's submodule` });
      getLoggerSafe().warn("Lease submodule commits NOT replayed — heads diverged", { submodule: subPath, commits: shas.length });
      continue;
    }
    if (!(await allMadeIn(commandRunner, leaseSub, shas, timeoutMs))) {
      await keepAside("the lease's submodule holds commits that were not made in it and that the project's does not");
      continue;
    }
    const fetched = await run(projectSub, ["-c", "protocol.file.allow=always", "fetch", "-q", leaseSub, leaseHead]);
    if (fetched.exitCode !== 0) {
      out.push({ path: subPath, replayed: 0, note: `fetch from the lease's submodule failed: ${fetched.stderr.trim().slice(0, 160)}` });
      getLoggerSafe().warn("Lease submodule commits NOT replayed — fetch failed", { submodule: subPath, stderr: fetched.stderr.trim().slice(0, 200) });
      continue;
    }
    // HEAD and index follow; the working tree was written by the copy-back.
    const moved = await run(projectSub, ["reset", "-q", "--mixed", leaseHead]);
    if (moved.exitCode !== 0) {
      out.push({ path: subPath, replayed: 0, note: `could not move the project's submodule head: ${moved.stderr.trim().slice(0, 160)}` });
      continue;
    }
    out.push({ path: subPath, replayed: shas.length });
    getLoggerSafe().info("Lease submodule commits replayed into the project's submodule", {
      submodule: subPath,
      commits: shas.length,
      head: leaseHead.slice(0, 8),
      note: "the parent's submodule pointer is left as an uncommitted change for the next project commit",
    });
  }
  return out;
}
