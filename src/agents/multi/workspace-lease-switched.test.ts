/**
 * A worktree lease publishes files, so it may publish only while it stands on
 * the history it was seeded on: after a switch to another branch or commit,
 * every file that differs reads as the worker's own edit.
 */

import { describe, it, expect, beforeAll, afterEach } from "vitest";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import os from "node:os";
import { createLogger } from "../../utils/logger.js";
import { GitBranchTool } from "../tools/git-tools.js";
import { WorkspaceLeaseManager, type WorkspaceLease } from "./workspace-lease-manager.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const env = { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" };
for (const name of ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"]) delete (env as Record<string, string | undefined>)[name];
const git = (cwd: string, ...args: string[]): string => execFileSync("git", args, { cwd, encoding: "utf8", env }).trim();

const made: string[] = [];
const scratch = (prefix: string): string => {
  const dir = mkdtempSync(join(os.tmpdir(), prefix));
  made.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of made.splice(0)) rmSync(dir, { recursive: true, force: true });
});

const note = join("Assets", "Lantern.cs");
const read = (root: string): string => readFileSync(join(root, note), "utf8");

function put(root: string, text: string, message?: string): void {
  mkdirSync(join(root, "Assets"), { recursive: true });
  writeFileSync(join(root, note), text);
  if (message === undefined) return;
  git(root, "add", "-A");
  git(root, "commit", "-qm", message);
}

/** main holds two commits; `older` is the first of them and `ahead` one past main. */
function project(): string {
  const root = scratch("lease-switch-");
  git(root, "init", "-q", "-b", "main");
  writeFileSync(join(root, ".gitattributes"), "* -text\n");
  put(root, "first\n", "first");
  git(root, "branch", "older");
  put(root, "second\n", "second");
  git(root, "switch", "-q", "-c", "ahead");
  put(root, "third\n", "third");
  git(root, "switch", "-q", "main");
  return root;
}

async function leaseOf(root: string): Promise<WorkspaceLease> {
  const manager = new WorkspaceLeaseManager({ projectRoot: root, leaseRoot: scratch("lease-root-") });
  const lease = await manager.acquireLease({ preferGitWorktree: true });
  expect(lease.kind).toBe("git-worktree");
  return lease;
}

const toolContext = (path: string) => ({ projectPath: path, workingDirectory: path, readOnly: false });

describe("a lease switched away from what it was seeded on publishes nothing", () => {
  it.each([
    ["an older branch, over uncommitted work", "older", "the user's work in progress\n"],
    ["a branch ahead, with a clean project", "ahead", undefined],
    ["the commit before the one it started from", "HEAD~1", "the user's work in progress\n"],
  ])("switched to %s", async (_label, target, wip) => {
    const root = project();
    if (wip !== undefined) put(root, wip);
    const before = read(root);
    const lease = await leaseOf(root);
    git(lease.path, "switch", "-q", "--detach", target);

    const result = await lease.commit();

    expect(read(root)).toBe(before);
    expect(result.written).toEqual([]);
    expect(result.failed).toEqual([expect.stringContaining("switched to another branch or commit")]);
    await lease.release();
  });

  it("keeps the commits made before the switch on a salvage branch", async () => {
    const root = project();
    const lease = await leaseOf(root);
    put(lease.path, "the worker's lantern\n", "worker: lantern");
    const made = git(lease.path, "rev-parse", "HEAD");
    git(lease.path, "switch", "-q", "older");

    await lease.commit();
    await lease.release();

    expect(git(root, "branch", "--list", "lease-salvage/*", "--format=%(objectname)")).toBe(made);
    expect(read(root)).toBe("second\n");
  });

  it("refuses work committed on a branch made from an older one", async () => {
    const root = project();
    const lease = await leaseOf(root);
    git(lease.path, "switch", "-q", "-c", "work", "older");
    writeFileSync(join(lease.path, "Assets", "Jar.cs"), "a jar\n");
    git(lease.path, "add", "-A");
    git(lease.path, "commit", "-qm", "worker: jar");

    const result = await lease.commit();

    expect(result.written).toEqual([]);
    expect(read(root)).toBe("second\n");
    await lease.release();
  });

  it.each([
    ["a branch of its own", (at: string) => { git(at, "switch", "-q", "-c", "work"); put(at, "worker\n", "worker: work"); }],
    ["an amended commit", (at: string) => { writeFileSync(join(at, note), "worker\n"); git(at, "commit", "-qa", "--amend", "--no-edit"); }],
    ["a reset and a stash that keep it where it was", (at: string) => {
      put(at, "scratch\n", "worker: scratch");
      git(at, "reset", "-q", "--hard", "HEAD~1");
      put(at, "aside\n");
      git(at, "stash", "-q");
      put(at, "worker\n");
    }],
    ["a look at another branch and back", (at: string) => {
      const start = git(at, "rev-parse", "HEAD");
      git(at, "switch", "-q", "older");
      git(at, "switch", "-q", "--detach", start);
      put(at, "worker\n");
    }],
  ])("still publishes after %s", async (_label, work) => {
    const root = project();
    const lease = await leaseOf(root);
    work(lease.path);

    const result = await lease.commit();

    expect(result.failed).toEqual([]);
    expect(read(root)).toBe("worker\n");
    await lease.release();
  });

  it("git_branch refuses the checkout in a lease, before any file moves", async () => {
    const root = project();
    const lease = await leaseOf(root);

    const result = await new GitBranchTool().execute({ action: "checkout", name: "older" }, toolContext(lease.path));

    expect(result.isError).toBe(true);
    expect(result.content).toContain("git show");
    expect(read(lease.path)).toBe("second\n");
    await lease.release();
  });

  it("git_branch still checks out in the project itself", async () => {
    const root = project();
    const result = await new GitBranchTool().execute({ action: "checkout", name: "older" }, toolContext(root));
    expect(result.isError).toBeFalsy();
    expect(read(root)).toBe("first\n");
  });
});

describe("a submodule switched inside a lease", () => {
  const note2 = join("Packages", "Kit", "Shelf.cs");

  /** A project whose submodule has a branch `older`, one commit behind the recorded one. */
  function projectWithKit(): string {
    const kit = scratch("lease-kit-");
    git(kit, "init", "-q", "-b", "main");
    // Clones take their line endings from the machine's git (CRLF on Windows).
    writeFileSync(join(kit, ".gitattributes"), "* -text\n");
    writeFileSync(join(kit, "Shelf.cs"), "one shelf\n");
    git(kit, "add", "-A");
    git(kit, "commit", "-qm", "one");
    git(kit, "branch", "older");
    writeFileSync(join(kit, "Shelf.cs"), "two shelves\n");
    git(kit, "commit", "-qam", "two");
    const root = project();
    git(root, "-c", "protocol.file.allow=always", "submodule", "add", "-q", kit, "Packages/Kit");
    git(root, "commit", "-qm", "kit");
    return root;
  }

  it("publishes nothing", async () => {
    const root = projectWithKit();
    const lease = await leaseOf(root);
    git(join(lease.path, "Packages", "Kit"), "switch", "-q", "--detach", "origin/older");

    const result = await lease.commit();

    expect(readFileSync(join(root, note2), "utf8")).toBe("two shelves\n");
    expect(result.failed).toEqual([expect.stringContaining("switched to another branch or commit")]);
    await lease.release();
  });

  it("still publishes a commit made on top of the recorded one", async () => {
    const root = projectWithKit();
    const lease = await leaseOf(root);
    const sub = join(lease.path, "Packages", "Kit");
    writeFileSync(join(sub, "Shelf.cs"), "three shelves\n");
    git(sub, "commit", "-qam", "worker: three");

    const result = await lease.commit();

    expect(result.failed).toEqual([]);
    expect(readFileSync(join(root, note2), "utf8")).toBe("three shelves\n");
    await lease.release();
  });
});
