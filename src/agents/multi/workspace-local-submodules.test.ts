/**
 * A submodule on a local path must still reach the agent's workspace.
 *
 * Strada.Core and Strada.MCP are developed side by side with the game, so the
 * supported setup wires them as submodules pointing at local directories. Since
 * the CVE-2022-39253 mitigation, git refuses to clone a submodule over the
 * `file` transport unless `protocol.file.allow` says otherwise — and it
 * deliberately ignores the setting when it comes from repository config, so
 * there is nothing a user can put in their own project to fix it. The value has
 * to be supplied on the command line.
 *
 * initSubmodules() ran a bare `git submodule update --init --recursive`, so
 * every such project got a workspace with an empty Packages/Submodules: no
 * Strada.Core, no base classes, no framework at all.
 *
 * Measured: a from-scratch run reported "transport 'file' not allowed", carried
 * on regardless, and produced modules written against a framework that was not
 * there. It stayed hidden for a while because a project whose submodules are not
 * yet committed gets them copied in by syncUncommittedState instead — commit the
 * project, and the only path left is the clone that fails.
 *
 * Passing the flag is scoped to this one internal operation on the user's own
 * configured project — the same tree the agent is about to read and write.
 */

import { describe, it, expect, beforeAll } from "vitest";
import { mkdtempSync, mkdirSync, writeFileSync, existsSync, readFileSync, rmSync } from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";
import { join } from "node:path";
import os from "node:os";
import { createLogger } from "../../utils/logger.js";
import { WorkspaceLeaseManager, type WorkspaceCommandRunner } from "./workspace-lease-manager.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const git = (cwd: string, ...args: string[]): string =>
  execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: "t",
      GIT_AUTHOR_EMAIL: "t@t",
      GIT_COMMITTER_NAME: "t",
      GIT_COMMITTER_EMAIL: "t@t",
    },
  });

/** A repo standing in for Strada.Core: real content, on a local path. */
function frameworkRepo(): string {
  const root = mkdtempSync(join(os.tmpdir(), "lease-framework-"));
  mkdirSync(join(root, "Runtime"), { recursive: true });
  writeFileSync(join(root, "Runtime", "ModuleConfig.cs"), "// framework\n");
  git(root, "init", "-q", "-b", "main");
  git(root, "add", "-A");
  git(root, "commit", "-qm", "framework");
  return root;
}

/** A project carrying that framework as a local-path submodule, fully committed. */
function projectWithLocalSubmodule(framework: string, subPath = "Packages/Submodules/Strada.Core"): string {
  const root = mkdtempSync(join(os.tmpdir(), "lease-localsub-"));
  mkdirSync(join(root, "Assets"), { recursive: true });
  writeFileSync(join(root, "Assets", "Game.cs"), "// game\n");
  git(root, "init", "-q", "-b", "main");
  git(root, "add", "-A");
  git(root, "commit", "-qm", "initial");
  git(
    root,
    "-c",
    "protocol.file.allow=always",
    "submodule",
    "add",
    "-q",
    framework,
    subPath,
  );
  // Committed: syncUncommittedState has nothing to copy, so the submodule
  // checkout is the only way the framework can reach the workspace.
  git(root, "add", "-A");
  git(root, "commit", "-qm", "add framework");
  return root;
}

describe("commits the agent makes inside a submodule reach the project (2026-09-10)", () => {
  // A package of the game's own, developed beside it. A Strada framework
  // package is the exception (WP-1.2), below.
  it("replays them into the project's submodule and leaves its git pointer intact", async () => {
    const framework = frameworkRepo();
    const root = projectWithLocalSubmodule(framework, "Packages/Submodules/LevelTools");
    const sub = join("Packages", "Submodules", "LevelTools");
    const projectPointer = git(root, "-C", join(root, sub), "rev-parse", "--git-dir").trim();

    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
    });
    const lease = await manager.acquireLease({ preferGitWorktree: true });
    expect(lease.kind).toBe("git-worktree");
    const leaseSub = join(lease.path, sub);
    writeFileSync(join(leaseSub, "Runtime", "Fix.cs"), "// a framework fix made during the sprint\n");
    git(leaseSub, "add", "-A");
    git(leaseSub, "commit", "-qm", "fix(framework): module config null check");
    const leaseHead = git(leaseSub, "rev-parse", "HEAD").trim();

    const result = await lease.commit();
    // Reported under git's own name for the submodule, as .gitmodules spells it.
    expect(result.commitsReplayed?.submodules).toEqual([{ path: "Packages/Submodules/LevelTools", replayed: 1 }]);
    // The project's submodule now holds the commit, and its working tree the file.
    expect(git(join(root, sub), "rev-parse", "HEAD").trim()).toBe(leaseHead);
    expect(git(join(root, sub), "log", "--oneline", "-1")).toContain("fix(framework): module config null check");
    expect(existsSync(join(root, sub, "Runtime", "Fix.cs"))).toBe(true);
    // Its `.git` still points at the PROJECT's module store, not the worktree's.
    expect(git(root, "-C", join(root, sub), "rev-parse", "--git-dir").trim()).toBe(projectPointer);
    // The parent sees the pointer move as an uncommitted change.
    expect(git(root, "status", "--porcelain", "--", sub)).toMatch(/^ M /);
    await lease.release();
  });

  // WP-1.2: a Strada framework package is upstream's code at a recorded
  // commit. An agent's commit in it is neither replayed nor copied back; the
  // project's submodule stays where it was, and the report says why.
  it("does not replay or copy back an agent's commit inside a Strada framework submodule", async () => {
    const framework = frameworkRepo();
    const root = projectWithLocalSubmodule(framework);
    const sub = join("Packages", "Submodules", "Strada.Core");
    const projectHead = git(join(root, sub), "rev-parse", "HEAD").trim();

    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
    });
    const lease = await manager.acquireLease({ preferGitWorktree: true });
    const leaseSub = join(lease.path, sub);
    writeFileSync(join(leaseSub, "Runtime", "Fix.cs"), "// a framework patch made during the sprint\n");
    git(leaseSub, "add", "-A");
    git(leaseSub, "commit", "-qm", "fix(framework): patch it locally");

    const result = await lease.commit();

    expect(result.commitsReplayed?.submodules).toEqual([
      { path: "Packages/Submodules/Strada.Core", replayed: 0, note: expect.stringContaining("framework package") },
    ]);
    expect(git(join(root, sub), "rev-parse", "HEAD").trim()).toBe(projectHead);
    expect(existsSync(join(root, sub, "Runtime", "Fix.cs"))).toBe(false);
    expect(result.refusedFrameworkPackage).toEqual([join(sub, "Runtime", "Fix.cs")]);
    await lease.release();
  });
});

describe("a workspace for a project with local-path submodules", () => {
  it("contains the submodule's content", async () => {
    const framework = frameworkRepo();
    const root = projectWithLocalSubmodule(framework);

    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
    });
    const lease = await manager.acquireLease({ preferGitWorktree: true });
    expect(lease.kind, "this only means anything on the worktree path").toBe("git-worktree");

    expect(
      existsSync(join(lease.path, "Packages", "Submodules", "Strada.Core", "Runtime", "ModuleConfig.cs")),
      "the agent's workspace has no framework — it will write against an API that is not there",
    ).toBe(true);

    await lease.release();
  });
});

describe("seeding a project whose submodule holds uncommitted work", () => {
  const sub = join("Packages", "Submodules", "LevelTools");

  function dirtyProject(): string {
    const library = frameworkRepo();
    // Clones take their line endings from the machine's git (CRLF on Windows).
    writeFileSync(join(library, ".gitattributes"), "* -text\n");
    git(library, "add", "-A");
    git(library, "commit", "-qm", "line endings");
    const root = projectWithLocalSubmodule(library, "Packages/Submodules/LevelTools");
    writeFileSync(join(root, sub, "Runtime", "ModuleConfig.cs"), "// the user's work in the library\n");
    return root;
  }

  async function leaseOf(root: string) {
    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
    });
    return manager.acquireLease({ preferGitWorktree: true });
  }

  it("leaves git working in the lease, with the user's work in the baseline commit", async () => {
    const root = dirtyProject();
    writeFileSync(join(root, "Assets", "Game.cs"), "// the user's work in the game\n");
    const lease = await leaseOf(root);
    expect(lease.kind).toBe("git-worktree");

    expect(readFileSync(join(lease.path, sub, "Runtime", "ModuleConfig.cs"), "utf8")).toBe("// the user's work in the library\n");
    git(lease.path, "add", "-A");
    expect(git(lease.path, "show", "HEAD:Assets/Game.cs")).toBe("// the user's work in the game\n");
    // The lease's submodule keeps its own git directory, not the project's pointer.
    expect(git(join(lease.path, sub), "rev-parse", "HEAD").trim()).toBe(git(join(root, sub), "rev-parse", "HEAD").trim());
    expect(git(join(lease.path, sub), "rev-parse", "--show-cdup").trim()).toBe("");
    await lease.release();
  });

  // `submodule add` of a clone that is already there leaves its `.git` a directory.
  it("works when the project's submodule keeps its git directory inside it", async () => {
    const library = frameworkRepo();
    const root = mkdtempSync(join(os.tmpdir(), "lease-localsub-"));
    git(root, "init", "-q", "-b", "main");
    git(root, "clone", "-q", library, join(root, sub));
    git(root, "-c", "protocol.file.allow=always", "submodule", "add", "-q", library, "Packages/Submodules/LevelTools");
    git(root, "add", "-A");
    git(root, "commit", "-qm", "library added from a clone");
    writeFileSync(join(root, sub, "Runtime", "Mine.cs"), "// the user's new file\n");

    const lease = await leaseOf(root);
    expect(lease.kind).toBe("git-worktree");
    git(lease.path, "add", "-A");
    expect(existsSync(join(lease.path, sub, "Runtime", "Mine.cs"))).toBe(true);
    await lease.release();
  });

  it("keeps an embedded repository a repository in the lease", async () => {
    const root = mkdtempSync(join(os.tmpdir(), "lease-embedded-"));
    mkdirSync(join(root, "Assets"), { recursive: true });
    writeFileSync(join(root, "Assets", "Game.cs"), "// game\n");
    git(root, "init", "-q", "-b", "main");
    git(root, "add", "-A");
    git(root, "commit", "-qm", "initial");
    git(root, "clone", "-q", frameworkRepo(), join(root, "Packages", "Tool"));

    const lease = await leaseOf(root);
    expect(git(join(lease.path, "Packages", "Tool"), "rev-parse", "--show-cdup").trim()).toBe("");
    await lease.release();
  });
});

// `submodule add` without a commit: the lease's HEAD has no gitlink there, so no
// checkout was made and the submodule was seeded as plain files. A commit of one
// of them then replaced the project's gitlink with them.
describe("a submodule the project added but has not committed", () => {
  const sub = "Packages/Kit";

  function projectWithFreshSubmodule(): string {
    const library = frameworkRepo();
    // Clones take their line endings from the machine's git (CRLF on Windows).
    writeFileSync(join(library, ".gitattributes"), "* -text\n");
    writeFileSync(join(library, "Runtime", "Dropped.cs"), "// dropped by the user\n");
    git(library, "add", "-A");
    git(library, "commit", "-qm", "line endings");
    const root = mkdtempSync(join(os.tmpdir(), "lease-freshsub-"));
    writeFileSync(join(root, "Game.cs"), "// game\n");
    git(root, "init", "-q", "-b", "main");
    git(root, "add", "-A");
    git(root, "commit", "-qm", "initial");
    git(root, "-c", "protocol.file.allow=always", "submodule", "add", "-q", library, sub);
    writeFileSync(join(root, sub, "Runtime", "ModuleConfig.cs"), "// the user's work in the kit\n");
    rmSync(join(root, sub, "Runtime", "Dropped.cs"));
    return root;
  }

  const managerFor = (root: string, commandRunner?: WorkspaceCommandRunner): WorkspaceLeaseManager =>
    new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
      ...(commandRunner ? { commandRunner } : {}),
    });

  it("is a checkout of its own in the lease, standing where the project's does", async () => {
    const root = projectWithFreshSubmodule();
    const lease = await managerFor(root).acquireLease({ preferGitWorktree: true });
    expect(lease.kind).toBe("git-worktree");
    const leaseSub = join(lease.path, sub);

    expect(git(leaseSub, "rev-parse", "--show-cdup").trim()).toBe("");
    expect(git(leaseSub, "rev-parse", "HEAD")).toBe(git(join(root, sub), "rev-parse", "HEAD"));
    expect(git(leaseSub, "status", "--porcelain")).toBe(git(join(root, sub), "status", "--porcelain"));
    // Nothing in the lease can push into the user's checkout.
    expect(git(leaseSub, "remote").trim()).toBe("");
    await lease.release();
  });

  it("stays a submodule in the project when the worker commits in it", async () => {
    const root = projectWithFreshSubmodule();
    const gitlink = git(root, "ls-files", "-s", "--", sub);
    expect(gitlink).toMatch(/^160000 /);
    const lease = await managerFor(root).acquireLease({ preferGitWorktree: true });
    const leaseSub = join(lease.path, sub);
    writeFileSync(join(leaseSub, "Runtime", "Fix.cs"), "// a fix made during the run\n");
    git(leaseSub, "add", "Runtime/Fix.cs");
    git(leaseSub, "commit", "-qm", "fix(kit): null check");

    const result = await lease.commit();

    expect(result.commitsReplayed?.submodules).toEqual([{ path: sub, replayed: 1 }]);
    expect(git(root, "ls-files", "-s", "--", sub)).toBe(gitlink);
    expect(git(root, "ls-tree", "-r", "HEAD", "--", sub)).toBe("");
    expect(git(root, "submodule", "status")).toContain(sub);
    expect(git(join(root, sub), "log", "--oneline", "-1")).toContain("fix(kit): null check");
    expect(readFileSync(join(root, sub, "Runtime", "Fix.cs"), "utf8")).toBe("// a fix made during the run\n");
    await lease.release();
  });

  it("is leased as a copy when the submodule's checkout cannot be made", async () => {
    const root = projectWithFreshSubmodule();
    const lease = await managerFor(root, async ({ command, args, cwd, env }) => {
      const done = args.includes("clone")
        ? { status: 1, stdout: "", stderr: "fatal: could not clone" }
        : spawnSync(command, args, { cwd, encoding: "utf8", env: env ?? process.env });
      return { exitCode: done.status ?? 1, stdout: done.stdout, stderr: done.stderr, timedOut: false, durationMs: 1 };
    }).acquireLease({ preferGitWorktree: true });

    expect(lease.kind).toBe("temp-copy");
    expect(readFileSync(join(lease.path, sub, "Runtime", "ModuleConfig.cs"), "utf8")).toBe("// the user's work in the kit\n");
    await lease.release();
  });
});
