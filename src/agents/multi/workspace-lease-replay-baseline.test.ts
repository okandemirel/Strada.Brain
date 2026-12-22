/**
 * Commit replay, and the salvage branch that uses the same listing, carry only
 * the commits made in the lease after its baseline. A commit the user amended,
 * rebased away or dropped during the run is reachable only from the lease, and
 * must not be taken for one of the worker's. Real repositories.
 */

import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { execFileSync } from "node:child_process";
import { runProcess } from "../../utils/process-runner.js";
import { WorkspaceLeaseManager, type WorkspaceCommandRunner, type WorkspaceLease } from "./workspace-lease-manager.js";

let source: string;
let leaseRoot: string;
let extra: string[];

const git = (cwd: string, ...args: string[]): string =>
  execFileSync("git", ["-c", "user.email=a@b", "-c", "user.name=t", "-c", "protocol.file.allow=always", ...args], { cwd, encoding: "utf8" }).trim();

const SPICE = join("Assets", "Scripts", "SpiceRack.cs");
const JAR = join("Assets", "Scripts", "Jar.cs");

function scratch(prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  extra.push(dir);
  return dir;
}

function write(root: string, rel: string, content: string): void {
  mkdirSync(join(root, rel, ".."), { recursive: true });
  writeFileSync(join(root, rel), content);
}

function commit(root: string, message: string): string {
  git(root, "add", "-A");
  git(root, "commit", "-qm", message);
  return git(root, "rev-parse", "HEAD");
}

beforeEach(() => {
  extra = [];
  source = mkdtempSync(join(tmpdir(), "replay-src-"));
  leaseRoot = mkdtempSync(join(tmpdir(), "replay-root-"));
  git(source, "init", "-q");
  git(source, "config", "core.autocrlf", "false");
  write(source, SPICE, "one jar\n");
  commit(source, "init");
  write(source, SPICE, "one jar, with a slip in it\n");
  commit(source, "a commit the user will rewrite");
});

afterEach(() => {
  for (const dir of [source, leaseRoot, ...extra]) rmSync(dir, { recursive: true, force: true });
});

const manager = (): WorkspaceLeaseManager => new WorkspaceLeaseManager({ projectRoot: source, leaseRoot });

function amend(): string {
  write(source, SPICE, "one jar, corrected\n");
  git(source, "commit", "-qa", "--amend", "-m", "rewritten");
  return git(source, "rev-parse", "HEAD");
}

const salvageBranches = (repo: string = source): string => git(repo, "branch", "--list", "lease-salvage/*");

async function publish(lease: WorkspaceLease) {
  const result = await lease.commit();
  await lease.release();
  return result;
}

/** The owner dies without release(); a later process salvages it from a root no manager has salvaged yet. */
async function crashAndSalvage(
  leasePath: string,
  sidecar?: (raw: Record<string, unknown>) => Record<string, unknown>,
  commandRunner?: WorkspaceCommandRunner,
): Promise<string> {
  const owner = join(leasePath, ".strada-lease-owner.json");
  writeFileSync(owner, JSON.stringify({ ...JSON.parse(readFileSync(owner, "utf8")), pid: 2147483000 }));
  const root = scratch("replay-orphans-");
  const moved = join(root, basename(leasePath));
  renameSync(leasePath, moved);
  const raw = JSON.parse(readFileSync(`${leasePath}.seed.json`, "utf8"));
  writeFileSync(`${moved}.seed.json`, JSON.stringify(sidecar ? sidecar(raw) : raw));
  const next = new WorkspaceLeaseManager({ projectRoot: source, leaseRoot: root, ...(commandRunner ? { commandRunner } : {}) });
  await (await next.acquireLease({ label: "after" })).release(); // waits for the salvage
  return moved;
}

describe("replay carries only the commits made in the lease", () => {
  it("does not bring back a commit the user amended while the worker committed nothing", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    const head = amend();

    const result = await publish(lease);

    expect(git(source, "rev-parse", "HEAD")).toBe(head);
    expect(git(source, "status", "--porcelain", "--", "Assets")).toBe("");
    expect(result.commitsReplayed).toBeUndefined();
    expect(salvageBranches()).toBe("");
  });

  it("replays the worker's commit alone when the user dropped one of theirs", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    write(lease.path, JAR, "a jar\n");
    commit(lease.path, "feat: jar");
    git(source, "reset", "-q", "--hard", "HEAD~1");

    const result = await publish(lease);

    expect(git(source, "log", "--format=%s")).toBe("feat: jar\ninit");
    expect(git(source, "show", `HEAD:Assets/Scripts/SpiceRack.cs`)).toBe("one jar");
    expect(result.commitsReplayed).toMatchObject({ replayed: 1, skipped: 0 });
  });

  it("counts from the lease's baseline, past the commit that carries the uncommitted state", async () => {
    write(source, JAR, "the user's uncommitted jar\n");
    const lease = await manager().acquireLease({ label: "t" });
    const head = amend();

    await publish(lease);

    expect(git(source, "rev-parse", "HEAD")).toBe(head);
    expect(salvageBranches()).toBe("");
  });

  it("does not bring back an amended commit when a crashed owner's lease is salvaged", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    const head = amend();

    await crashAndSalvage(lease.path);

    expect(git(source, "rev-parse", "HEAD")).toBe(head);
    expect(readFileSync(join(source, SPICE), "utf8")).toBe("one jar, corrected\n");
    expect(salvageBranches()).toBe("");
  });
});

describe("a commit the lease took in from the user's branch is not the worker's", () => {
  /** The user commits while the lease runs; the lease takes it in with `take`. */
  function takeIn(lease: WorkspaceLease, ...take: string[]): void {
    write(source, SPICE, "one jar, a mid-run slip\n");
    commit(source, "user mid-run");
    git(lease.path, ...take, git(source, "branch", "--show-current"));
  }

  function workerCommit(lease: WorkspaceLease): string {
    write(lease.path, JAR, "a jar\n");
    return commit(lease.path, "feat: jar");
  }

  it.each([
    ["a fast-forward merge", ["merge", "-q", "--ff-only"]],
    ["a fast-forward cherry-pick", ["cherry-pick", "--ff"]],
  ])("does not put it back after the user dropped it, when it came in by %s", async (_how, take) => {
    const lease = await manager().acquireLease({ label: "t" });
    takeIn(lease, ...take);
    const worker = workerCommit(lease);
    const head = git(source, "rev-parse", "HEAD~1");
    git(source, "reset", "-q", "--hard", "HEAD~1");

    const result = await publish(lease);

    expect(git(source, "rev-parse", "HEAD")).toBe(head);
    expect(result.commitsReplayed).toMatchObject({ replayed: 0 });
    expect(git(source, "branch", "--list", "lease-salvage/*", "--contains", worker)).toContain("lease-salvage/");
  });

  it.each([
    ["a branch", ["branch", "later"]],
    ["a tag", ["tag", "later"]],
    ["a remote-tracking ref", ["update-ref", "refs/remotes/origin/later", "HEAD"]],
  ])("does not put its content back when the user moved it off the branch and %s still holds it", async (_what, hold) => {
    const lease = await manager().acquireLease({ label: "t" });
    takeIn(lease, "merge", "-q", "--ff-only");
    write(lease.path, SPICE, "one jar, a mid-run slip\nand the worker's line\n");
    const worker = commit(lease.path, "feat: rack");
    git(source, ...hold);
    git(source, "reset", "-q", "--hard", "HEAD~1");
    const head = git(source, "rev-parse", "HEAD");

    const result = await publish(lease);

    expect(git(source, "rev-parse", "HEAD")).toBe(head);
    expect(result.commitsReplayed).toMatchObject({ replayed: 0 });
    expect(git(source, "branch", "--list", "lease-salvage/*", "--contains", worker)).toContain("lease-salvage/");
  });

  it("replays the worker's commit in a project that keeps no reflogs", async () => {
    git(source, "config", "core.logAllRefUpdates", "false");
    const lease = await manager().acquireLease({ label: "t" });
    workerCommit(lease);

    const result = await publish(lease);

    expect(git(source, "log", "-1", "--format=%s")).toBe("feat: jar");
    expect(result.commitsReplayed).toMatchObject({ replayed: 1, skipped: 0 });
  });

  it("replays the worker's commit rebased onto a commit the user still has", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    workerCommit(lease);
    takeIn(lease, "rebase", "-q");
    git(lease.path, "commit", "-q", "--amend", "-m", "feat: jar, amended in the lease");

    const result = await publish(lease);

    expect(git(source, "log", "-2", "--format=%s")).toBe("feat: jar, amended in the lease\nuser mid-run");
    expect(result.commitsReplayed).toMatchObject({ replayed: 1, skipped: 0 });
  });
});

describe("a lease whose baseline is unknown (seeded by the previous version)", () => {
  it("leaves the user's branch alone and keeps the commits on a salvage branch", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    write(lease.path, JAR, "a jar\n");
    const worker = commit(lease.path, "feat: jar");
    const head = git(source, "rev-parse", "HEAD");

    await crashAndSalvage(lease.path, ({ baseline: _baseline, ...old }) => old);

    expect(git(source, "rev-parse", "HEAD")).toBe(head);
    expect(git(source, "branch", "--list", "lease-salvage/*", "--contains", worker)).toContain("lease-salvage/");
    expect(readFileSync(join(source, JAR), "utf8")).toBe("a jar\n"); // the file itself is still published
  });
});

describe("salvage keeps a commit it could not replay", () => {
  it("puts it on a salvage branch before the crashed lease is removed", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    write(lease.path, SPICE, "the worker's rack\n");
    const worker = commit(lease.path, "feat: rack");
    write(source, SPICE, "the user's rack\n"); // a conflict, so nothing is replayed

    await crashAndSalvage(lease.path);

    expect(git(source, "branch", "--list", "lease-salvage/*", "--contains", worker)).toContain("lease-salvage/");
  });

  it("leaves the crashed lease in place when the salvage branch cannot be made", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    write(lease.path, JAR, "a jar\n");
    commit(lease.path, "feat: jar");

    const moved = await crashAndSalvage(
      lease.path,
      ({ baseline: _baseline, ...old }) => old,
      async (spec) => spec.args.includes("branch") ? { exitCode: 1, stdout: "", stderr: "locked", timedOut: false, durationMs: 0 } : runProcess(spec),
    );

    expect(existsSync(moved)).toBe(true);
  });
});

describe("submodule commits follow the same rule", () => {
  const SUB = "Packages/Pantry";
  const SHELF = join("Packages", "Pantry", "Shelf.cs");
  const projectSub = (): string => join(source, SUB);

  beforeEach(() => {
    const library = scratch("replay-lib-");
    git(library, "init", "-q");
    // Both commits are in the library: the lease clones its submodule from there.
    // Clones take their line endings from the machine's git (CRLF on Windows).
    write(library, ".gitattributes", "* -text\n");
    write(library, "Shelf.cs", "one shelf\n");
    commit(library, "shelf");
    write(library, "Shelf.cs", "two shelves\n");
    commit(library, "a submodule commit the user will drop");
    git(source, "submodule", "add", "-q", library, SUB);
    commit(source, "add the pantry");
  });

  function commitInLeaseSub(lease: WorkspaceLease): string {
    write(lease.path, join("Packages", "Pantry", "Hook.cs"), "a hook\n");
    return commit(join(lease.path, SUB), "feat: hook");
  }

  it("replays the worker's submodule commit", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    commitInLeaseSub(lease);

    const result = await publish(lease);

    expect(git(projectSub(), "log", "-1", "--format=%s")).toBe("feat: hook");
    expect(result.commitsReplayed?.submodules).toEqual([{ path: SUB, replayed: 1 }]);
  });

  it("does not move the submodule forward to a commit the user dropped", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    git(projectSub(), "reset", "-q", "--hard", "HEAD~1");
    const head = git(projectSub(), "rev-parse", "HEAD");

    await publish(lease);

    expect(git(projectSub(), "rev-parse", "HEAD")).toBe(head);
    expect(readFileSync(join(source, SHELF), "utf8")).toBe("one shelf\n");
    expect(salvageBranches(projectSub())).toBe("");
  });

  it("does not bring back a user commit the lease's submodule took in during the run", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    write(source, SHELF, "three shelves\n");
    git(projectSub(), "commit", "-qam", "user mid-run");
    git(join(lease.path, SUB), "fetch", "-q", projectSub(), "HEAD");
    git(join(lease.path, SUB), "merge", "-q", "--ff-only", "FETCH_HEAD");
    const worker = commitInLeaseSub(lease);
    git(projectSub(), "reset", "-q", "--hard", "HEAD~1");
    const head = git(projectSub(), "rev-parse", "HEAD");

    await publish(lease);

    expect(git(projectSub(), "rev-parse", "HEAD")).toBe(head);
    expect(git(projectSub(), "branch", "--list", "lease-salvage/*", "--contains", worker)).toContain("lease-salvage/");
  });

  it("keeps a worker commit built on a dropped one in the submodule, without moving its head", async () => {
    const lease = await manager().acquireLease({ label: "t" });
    const worker = commitInLeaseSub(lease);
    git(projectSub(), "reset", "-q", "--hard", "HEAD~1");
    const head = git(projectSub(), "rev-parse", "HEAD");

    const result = await publish(lease);

    expect(git(projectSub(), "rev-parse", "HEAD")).toBe(head);
    expect(result.commitsReplayed?.submodules?.[0]).toMatchObject({ path: SUB, replayed: 0 });
    expect(git(projectSub(), "branch", "--list", "lease-salvage/*", "--contains", worker)).toContain("lease-salvage/");
  });
});
