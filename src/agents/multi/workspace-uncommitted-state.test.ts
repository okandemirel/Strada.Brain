/**
 * The agent must see the project as the user sees it, not as it was last
 * committed.
 *
 * `git worktree add ... HEAD` seeds from the last commit. Everything the user
 * has not committed — an edit in progress, a file just created, one just
 * deleted — is simply absent from the workspace the agent works in. Asked to fix
 * a bug in a file the user just changed, the agent reads the committed version
 * and fixes something that is no longer there.
 *
 * Measured: the supported setup flow runs `git submodule add` for Strada.Core
 * and Strada.MCP and never commits. A task started straight after setup got a
 * workspace with no .gitmodules and no framework — the submodule checkout has
 * nothing to check out from a HEAD that predates the install — and wrote code
 * that imitates a Strada module without referencing its APIs.
 *
 * These run against a real git repository: the whole point is what git actually
 * puts in a worktree, which a mocked runner cannot tell us.
 */

import { describe, it, expect, beforeAll } from "vitest";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync, existsSync, readdirSync } from "node:fs";
import { execFileSync, spawnSync } from "node:child_process";
import { join } from "node:path";
import os from "node:os";
import { createLogger } from "../../utils/logger.js";
import { WorkspaceLeaseManager } from "./workspace-lease-manager.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const git = (cwd: string, ...args: string[]): string =>
  execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" },
  });

/** A repo with one committed file, ready to be made dirty. */
function committedRepo(): string {
  const root = mkdtempSync(join(os.tmpdir(), "lease-dirty-test-"));
  mkdirSync(join(root, "Assets"), { recursive: true });
  writeFileSync(join(root, "Assets", "Player.cs"), "// committed\n");
  git(root, "init", "-q");
  git(root, "add", "-A");
  git(root, "commit", "-qm", "initial");
  return root;
}

async function leaseFor(root: string) {
  const manager = new WorkspaceLeaseManager({
    projectRoot: root,
    leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
  });
  const lease = await manager.acquireLease({ preferGitWorktree: true });
  expect(lease.kind, "these assertions only mean anything on the worktree path").toBe("git-worktree");
  return lease;
}

describe("workspaces carry the user's uncommitted work", () => {
  it("shows an uncommitted edit, not the committed version", async () => {
    const root = committedRepo();
    writeFileSync(join(root, "Assets", "Player.cs"), "// the user's work in progress\n");

    const lease = await leaseFor(root);
    const seen = readFileSync(join(lease.path, "Assets", "Player.cs"), "utf8");

    expect(seen, "the agent is reading the committed version of a file the user edited").toBe(
      "// the user's work in progress\n",
    );
    await lease.release();
  });

  it("shows a file the user created but never committed", async () => {
    // This is the setup-flow case: `git submodule add` writes .gitmodules and
    // the framework, and does not commit.
    const root = committedRepo();
    writeFileSync(join(root, ".gitmodules"), "[submodule \"Strada.Core\"]\n");
    mkdirSync(join(root, "Assets", "New"), { recursive: true });
    writeFileSync(join(root, "Assets", "New", "Lantern.cs"), "// new\n");

    const lease = await leaseFor(root);
    expect(existsSync(join(lease.path, ".gitmodules"))).toBe(true);
    expect(readFileSync(join(lease.path, "Assets", "New", "Lantern.cs"), "utf8")).toBe("// new\n");
    await lease.release();
  });

  it("does not show a file the user deleted", async () => {
    const root = committedRepo();
    rmSync(join(root, "Assets", "Player.cs"));

    const lease = await leaseFor(root);
    expect(existsSync(join(lease.path, "Assets", "Player.cs"))).toBe(false);
    await lease.release();
  });

  it("follows a rename to its new path", async () => {
    const root = committedRepo();
    git(root, "mv", "Assets/Player.cs", "Assets/Character.cs");

    const lease = await leaseFor(root);
    expect(existsSync(join(lease.path, "Assets", "Character.cs"))).toBe(true);
    expect(existsSync(join(lease.path, "Assets", "Player.cs"))).toBe(false);
    await lease.release();
  });

  it("ignores files git is ignoring", async () => {
    // Unity projects carry a large ignored Library/; seeding it into every
    // workspace would make each lease a full project copy.
    const root = committedRepo();
    writeFileSync(join(root, ".gitignore"), "Library/\n");
    mkdirSync(join(root, "Library"), { recursive: true });
    writeFileSync(join(root, "Library", "artifact.bin"), "x".repeat(1000));

    const lease = await leaseFor(root);
    expect(existsSync(join(lease.path, "Library", "artifact.bin"))).toBe(false);
    await lease.release();
  });

  it("does not send seeded uncommitted files back on commit", async () => {
    // The hazard in fixing the above: files copied in at seed time are not the
    // agent's work, and commit() must not treat them as such. An earlier version
    // of commit() made exactly this mistake in reverse and reverted a user's
    // edit to its committed contents.
    const root = committedRepo();
    writeFileSync(join(root, "Assets", "Player.cs"), "// the user's work in progress\n");

    const lease = await leaseFor(root);
    writeFileSync(join(lease.path, "Assets", "Agent.cs"), "// agent output\n");
    const result = await lease.commit();

    // Native separators, as a commit reports them: a "/" literal made the
    // not.toContain below pass vacuously on Windows.
    expect(result.written).toContain(join("Assets", "Agent.cs"));
    expect(result.written).not.toContain(join("Assets", "Player.cs"));
    expect(result.conflicts).toEqual([]);
    // And the user's in-progress edit survived untouched.
    expect(readFileSync(join(root, "Assets", "Player.cs"), "utf8")).toBe(
      "// the user's work in progress\n",
    );
    await lease.release();
  });

  it("asks the runner not to truncate the listing", async () => {
    // The default runner keeps the TAIL once output passes its cap, which is
    // right for logs and wrong for a command whose output IS the data.
    //
    // Measured: a Unity project with thousands of uncommitted paths, nearly all
    // under an untracked Library/, had the head of its listing cut away —
    // .gitmodules, the submodules and every Assets/Modules file went with it.
    // The workspace was seeded with Unity's cache and none of the project's
    // code, git exited 0, and nothing reported it.
    const root = committedRepo();
    writeFileSync(join(root, "Assets", "New.cs"), "// new\n");

    const seen: Array<Record<string, unknown>> = [];
    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
      commandRunner: async (params) => {
        seen.push(params as unknown as Record<string, unknown>);
        const { execFileSync } = await import("node:child_process");
        try {
          const stdout = execFileSync(params.command, params.args, {
            cwd: params.cwd,
            encoding: "utf8",
            maxBuffer: 64 * 1024 * 1024,
          });
          return { stdout, stderr: "", exitCode: 0, timedOut: false, durationMs: 1 };
        } catch {
          return { stdout: "", stderr: "", exitCode: 1, timedOut: false, durationMs: 1 };
        }
      },
    });

    const lease = await manager.acquireLease({ preferGitWorktree: true });

    const statusCall = seen.find((c) => (c["args"] as string[])?.includes("status"));
    expect(statusCall, "no git status call was made").toBeDefined();
    expect(
      Number(statusCall!["maxOutput"]),
      "the status listing was left to the default cap and can be silently cut",
    ).toBeGreaterThan(1_000_000);

    await lease.release();
  });

  it("refuses a truncated listing rather than seeding a partial workspace", async () => {
    // A complete -z listing ends with a NUL. Seeding from a cut one produces a
    // workspace that looks whole and is missing whatever fell off the front.
    const root = committedRepo();
    // The file exists, so a truncated listing naming it WOULD be applied if the
    // guard were off — that is what makes this test able to fail.
    writeFileSync(join(root, "Assets", "Partial.cs"), "// partial\n");

    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
      commandRunner: async (params) => {
        if ((params.args ?? []).includes("status")) {
          // Tail of a longer listing: no trailing NUL.
          return {
            stdout: "?? Assets/Partial.cs",
            stderr: "",
            exitCode: 0,
            timedOut: false,
            durationMs: 1,
          };
        }
        const { execFileSync } = await import("node:child_process");
        try {
          const stdout = execFileSync(params.command, params.args, {
            cwd: params.cwd,
            encoding: "utf8",
            maxBuffer: 64 * 1024 * 1024,
          });
          return { stdout, stderr: "", exitCode: 0, timedOut: false, durationMs: 1 };
        } catch {
          return { stdout: "", stderr: "", exitCode: 1, timedOut: false, durationMs: 1 };
        }
      },
    });

    const lease = await manager.acquireLease({ preferGitWorktree: true });

    // Nothing from the truncated listing was applied.
    expect(existsSync(join(lease.path, "Assets", "Partial.cs"))).toBe(false);

    await lease.release();
  });
});

// Each test writes 2,100 files and runs git over them: past the 2,000-path
// budget is the point, so the count cannot shrink. The Windows runner took
// 25 s for one of them in a passing run and over 30 s in others, so these two
// get their own limit instead of the suite's 30 s.
const SEED_BUDGET_TIMEOUT_MS = 120_000;

describe("the seed budget never cuts the project's own content (audited 2026-09-10: edits past the 2000-path cut were quarantined, then deleted with the lease)", { timeout: SEED_BUDGET_TIMEOUT_MS }, () => {
  it("seeds every uncommitted Assets/ path, and an agent edit to the last of them commits back", async () => {
    const root = committedRepo();
    mkdirSync(join(root, "Assets", "Big"), { recursive: true });
    for (let i = 0; i < 2100; i++) writeFileSync(join(root, "Assets", "Big", `f${i}.txt`), `v${i}\n`);
    const lease = await leaseFor(root);
    try {
      expect(existsSync(join(lease.path, "Assets", "Big", "f2099.txt"))).toBe(true);
      writeFileSync(join(lease.path, "Assets", "Big", "f2099.txt"), "edited by the agent\n");
      const result = await lease.commit();
      expect(result.conflicts).not.toContain(join("Assets", "Big", "f2099.txt"));
      expect(readFileSync(join(root, "Assets", "Big", "f2099.txt"), "utf8")).toBe("edited by the agent\n");
    } finally {
      await lease.release();
      // The repo is left for the per-run TMPDIR teardown (vitest.global-setup):
      // on Linux CI git keeps writing under .git after the worktree removal
      // returns, and an immediate rm hit ENOTEMPTY even with retries
      // (measured 2026-09-10, twice).
    }
  });

  it("still bounds what lies outside the project's content", async () => {
    const root = committedRepo();
    mkdirSync(join(root, "notes"), { recursive: true });
    for (let i = 0; i < 2100; i++) writeFileSync(join(root, "notes", `n${i}.md`), `n${i}\n`);
    const lease = await leaseFor(root);
    try {
      const seeded = readdirSync(join(lease.path, "notes")).length;
      expect(seeded).toBe(2000); // git lists paths lexicographically; the count is what is bounded
    } finally {
      await lease.release();
      // The repo is left for the per-run TMPDIR teardown (vitest.global-setup):
      // on Linux CI git keeps writing under .git after the worktree removal
      // returns, and an immediate rm hit ENOTEMPTY even with retries
      // (measured 2026-09-10, twice).
    }
  });
});


describe("a worktree whose baseline commit cannot be made is not handed out", () => {
  /** The real git, except that the named subcommand fails in the lease. */
  async function leaseWithFailing(root: string, subcommand: "add" | "commit") {
    const leaseRoot = mkdtempSync(join(os.tmpdir(), "lease-root-"));
    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot,
      commandRunner: async ({ command, args, cwd, env }) => {
        const inLease = args[1] !== root && args.includes(subcommand) && !args.includes("worktree");
        const done = inLease
          ? { status: 1, stdout: "", stderr: "fatal: could not " + subcommand }
          : spawnSync(command, args, { cwd, encoding: "utf8", env: env ?? process.env });
        return { exitCode: done.status ?? 1, stdout: done.stdout, stderr: done.stderr, timedOut: false, durationMs: 1 };
      },
    });
    return manager.acquireLease({ preferGitWorktree: true });
  }

  it.each(["add", "commit"] as const)("falls back to a copy when git %s fails, leaving no half-made worktree", async (subcommand) => {
    const root = committedRepo();
    writeFileSync(join(root, "Assets", "Player.cs"), "// the user's work in progress\n");

    const lease = await leaseWithFailing(root, subcommand);

    expect(lease.kind).toBe("temp-copy");
    expect(existsSync(join(lease.path, ".git"))).toBe(false);
    expect(git(root, "worktree", "list").trim().split("\n")).toHaveLength(1);
    expect(readFileSync(join(lease.path, "Assets", "Player.cs"), "utf8")).toBe("// the user's work in progress\n");
    await lease.release();
  });

  // A dirty submodule is a status entry with nothing to stage in the parent.
  it("keeps the worktree when the uncommitted state leaves nothing to stage", async () => {
    const library = committedRepo();
    const root = committedRepo();
    git(root, "-c", "protocol.file.allow=always", "submodule", "add", "-q", library, "Packages/Kit");
    git(root, "add", "-A");
    git(root, "commit", "-qm", "kit");
    writeFileSync(join(root, "Packages", "Kit", "Assets", "Player.cs"), "// the user's work in the kit\n");

    const lease = await leaseFor(root);
    await lease.release();
  });
});

// A worktree is the whole repository, so for a project below its top every
// repository-relative path lands one folder too deep.
describe("a project in a subdirectory of a repository", () => {
  it("is leased as itself and publishes back into itself", async () => {
    const top = mkdtempSync(join(os.tmpdir(), "lease-below-top-"));
    const root = join(top, "game");
    mkdirSync(join(root, "Assets"), { recursive: true });
    writeFileSync(join(root, "Assets", "Player.cs"), "// committed\n");
    git(top, "init", "-q");
    git(top, "add", "-A");
    git(top, "commit", "-qm", "initial");
    writeFileSync(join(root, "Assets", "Player.cs"), "// the user's work in progress\n");
    const manager = new WorkspaceLeaseManager({
      projectRoot: root,
      leaseRoot: mkdtempSync(join(os.tmpdir(), "lease-root-")),
    });

    const lease = await manager.acquireLease({ preferGitWorktree: true });
    expect(readFileSync(join(lease.path, "Assets", "Player.cs"), "utf8")).toBe("// the user's work in progress\n");
    writeFileSync(join(lease.path, "Assets", "Enemy.cs"), "// the agent's\n");
    const result = await lease.commit();

    expect(result.written).toEqual([join("Assets", "Enemy.cs")]);
    expect(readFileSync(join(root, "Assets", "Enemy.cs"), "utf8")).toBe("// the agent's\n");
    expect(existsSync(join(root, "game"))).toBe(false);
    expect(readFileSync(join(root, "Assets", "Player.cs"), "utf8")).toBe("// the user's work in progress\n");
    await lease.release();
  });
});
