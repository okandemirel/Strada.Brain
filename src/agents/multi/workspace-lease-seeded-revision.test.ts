/**
 * A commit that lands in the project WHILE a lease is being seeded must not be
 * overwritten when the lease commits: the user's changes are judged against
 * what the lease was really seeded from, not against whatever HEAD the project
 * had once seeding was over. Real repositories; the commit is made from inside
 * the seeding, at the git call it has to land after.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { existsSync, mkdirSync, mkdtempSync, promises as fsp, readFileSync, renameSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { execFileSync } from "node:child_process";
import { runProcess } from "../../utils/process-runner.js";
import { WorkspaceLeaseManager } from "./workspace-lease-manager.js";

let source: string;
let leaseRoot: string;
let extra: string[];

const git = (cwd: string, ...args: string[]): string =>
  execFileSync("git", ["-c", "user.email=a@b", "-c", "user.name=t", "-c", "protocol.file.allow=always", ...args], { cwd, encoding: "utf8" }).trim();

const SPICE = join("Assets", "Scripts", "SpiceRack.cs");
const inProject = (): string => join(source, SPICE);
const commitEverything = (message: string): void => {
  git(source, "add", "-A");
  git(source, "commit", "-qm", message);
};

function scratch(prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  extra.push(dir);
  return dir;
}

beforeEach(() => {
  extra = [];
  source = mkdtempSync(join(tmpdir(), "seedrev-src-"));
  leaseRoot = mkdtempSync(join(tmpdir(), "seedrev-root-"));
  mkdirSync(join(source, "Assets", "Scripts"), { recursive: true });
  writeFileSync(inProject(), "one jar\n");
  git(source, "init", "-q");
  git(source, "config", "core.autocrlf", "false");
  commitEverything("init");
});

afterEach(() => {
  vi.restoreAllMocks();
  for (const dir of [source, leaseRoot, ...extra]) rmSync(dir, { recursive: true, force: true });
});

/** A manager that runs `act` once, right before or right after the first git call `at` picks. */
function managerActing(at: (args: readonly string[]) => boolean, when: "before" | "after", act: () => void): WorkspaceLeaseManager {
  let done = false;
  return new WorkspaceLeaseManager({
    projectRoot: source,
    leaseRoot,
    commandRunner: async (spec) => {
      const now = !done && at(spec.args);
      if (now) done = true;
      if (now && when === "before") act();
      const result = await runProcess(spec);
      if (now && when === "after") act();
      return result;
    },
  });
}

const checkout = (args: readonly string[]): boolean => args.includes("worktree") && args.includes("add");

/** The worker writes `content` over its copy and the lease publishes. */
async function publish(manager: WorkspaceLeaseManager, content: string) {
  const lease = await manager.acquireLease({ label: "t" });
  writeFileSync(join(lease.path, SPICE), content);
  const result = await lease.commit();
  await lease.release();
  return result;
}

describe("a commit that lands while a lease is being seeded is not overwritten", () => {
  it("keeps a commit made after the lease's checkout", async () => {
    const manager = managerActing(checkout, "after", () => {
      writeFileSync(inProject(), "two jars, committed during seeding\n");
      commitEverything("the user's commit");
    });

    const result = await publish(manager, "one jar and a label\n");

    expect(readFileSync(inProject(), "utf8")).toBe("two jars, committed during seeding\n");
    expect(result.conflicts).toEqual([SPICE]);
    expect(git(source, "status", "--porcelain", "--", "Assets")).toBe("");
  });

  it("keeps an edit that was uncommitted before seeding and committed during it, which moves no file stamp", async () => {
    writeFileSync(inProject(), "two jars, edited before the lease\n");
    const manager = managerActing(checkout, "after", () => commitEverything("the user's commit"));

    const result = await publish(manager, "one jar and a label\n");

    expect(readFileSync(inProject(), "utf8")).toBe("two jars, edited before the lease\n");
    expect(result.conflicts).toEqual([SPICE]);
  });

  it("does not bring back a file whose deletion was committed during seeding", async () => {
    rmSync(inProject());
    const manager = managerActing(checkout, "after", () => commitEverything("remove the rack"));

    const result = await publish(manager, "one jar and a label\n");

    expect(existsSync(inProject())).toBe(false);
    expect(result.conflicts).toEqual([SPICE]);
  });

  it("keeps a commit made after a temp-copy lease copied the file", async () => {
    const realCopy = fsp.copyFile.bind(fsp);
    let done = false;
    vi.spyOn(fsp, "copyFile").mockImplementation(async (from: never, to: never, mode?: never) => {
      await realCopy(from, to, mode);
      if (done || String(from) !== inProject()) return;
      done = true;
      writeFileSync(inProject(), "two jars, committed during seeding\n");
      commitEverything("the user's commit");
    });
    const manager = new WorkspaceLeaseManager({ projectRoot: source, leaseRoot, preferGitWorktree: false });

    const result = await publish(manager, "one jar and a label\n");

    expect(readFileSync(inProject(), "utf8")).toBe("two jars, committed during seeding\n");
    expect(result.conflicts).toEqual([SPICE]);
  });

  it("keeps a submodule commit made during seeding", async () => {
    const library = scratch("seedrev-lib-");
    const note = join("Packages", "Pantry", "Shelf.cs");
    git(library, "init", "-q");
    writeFileSync(join(library, "Shelf.cs"), "one shelf\n");
    git(library, "add", "-A");
    git(library, "commit", "-qm", "shelf");
    git(source, "submodule", "add", "-q", library, "Packages/Pantry");
    commitEverything("add the pantry");
    writeFileSync(join(source, note), "two shelves, edited before the lease\n");
    const manager = managerActing(
      (args) => args.includes("status") && args.includes("--porcelain=v1"),
      "before",
      () => {
        git(join(source, "Packages", "Pantry"), "commit", "-qam", "the user's shelf");
        commitEverything("record the shelf");
      },
    );
    const lease = await manager.acquireLease({ label: "t" });
    expect(readFileSync(join(lease.path, note), "utf8")).toBe("one shelf\n");
    writeFileSync(join(lease.path, note), "one shelf and a label\n");

    const result = await lease.commit();
    await lease.release();

    expect(readFileSync(join(source, note), "utf8")).toBe("two shelves, edited before the lease\n");
    expect(result.conflicts).toEqual([note]);
  });

  it("still publishes over a commit the lease did receive", async () => {
    const manager = managerActing(checkout, "before", () => {
      writeFileSync(inProject(), "two jars, committed before the checkout\n");
      commitEverything("the user's commit");
    });

    const result = await publish(manager, "two jars and a label\n");

    expect(result.conflicts).toEqual([]);
    expect(readFileSync(inProject(), "utf8")).toBe("two jars and a label\n");
  });

  it("judges an uncommitted file the lease was seeded with by those bytes, not by the last commit", async () => {
    writeFileSync(inProject(), "two jars, uncommitted\n");
    const manager = new WorkspaceLeaseManager({ projectRoot: source, leaseRoot });
    const lease = await manager.acquireLease({ label: "t" });
    // Re-saved with the same bytes while the worker ran.
    utimesSync(inProject(), new Date(Date.now() + 5000), new Date(Date.now() + 5000));
    writeFileSync(join(lease.path, SPICE), "two jars and a label\n");

    const result = await lease.commit();
    await lease.release();

    expect(result.conflicts).toEqual([]);
    expect(readFileSync(inProject(), "utf8")).toBe("two jars and a label\n");
  });
});

/** The owner dies without release(); the lease waits under a root no manager has salvaged yet. */
function orphan(leasePath: string): string {
  const owner = join(leasePath, ".strada-lease-owner.json");
  writeFileSync(owner, JSON.stringify({ ...JSON.parse(readFileSync(owner, "utf8")), pid: 2147483000 }));
  const moved = join(scratch("seedrev-orphans-"), basename(leasePath));
  renameSync(leasePath, moved);
  renameSync(`${leasePath}.seed.json`, `${moved}.seed.json`);
  return moved;
}

describe("a seed written by the previous version", () => {
  it("is not trusted for the revision it names, which was read after seeding", async () => {
    const lease = await new WorkspaceLeaseManager({ projectRoot: source, leaseRoot }).acquireLease({ label: "t" });
    writeFileSync(join(lease.path, SPICE), "one jar and a label\n");
    // As the previous version left it after a commit landed during seeding:
    // the stamp from before, and the revision from after.
    writeFileSync(inProject(), "two jars, committed during seeding\n");
    commitEverything("the user's commit");
    const sidecar = `${lease.path}.seed.json`;
    const { seedRevision: _revision, baseline: _baseline, submoduleBaselines: _subs, ...kept } = JSON.parse(readFileSync(sidecar, "utf8"));
    writeFileSync(sidecar, JSON.stringify({ ...kept, seedHead: git(source, "rev-parse", "HEAD") }));
    const moved = orphan(lease.path);

    const next = new WorkspaceLeaseManager({ projectRoot: source, leaseRoot: join(moved, "..") });
    await (await next.acquireLease({ label: "after" })).release(); // waits for the salvage

    expect(readFileSync(inProject(), "utf8")).toBe("two jars, committed during seeding\n");
  });
});
