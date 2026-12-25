// Records the original of W4-WS2 at its public surface: lease scenarios on real git repositories. A
// scenario is a list of steps the replay makes too; `$T` stands for its folder and `$L<name>` for a
// lease's. The default process runner is wrapped, so each step keeps the commands in the order they
// were asked for, and what was logged. SB_SEED draws held-out scenarios.
import { spawnSync } from "node:child_process";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { runProcess } from "../../../../src/utils/process-runner.js";
import { existedAtSeed, isAlreadyGone, reconcileSeedBaseline, stampUnchanged, WorkspaceLeaseManager } from "../../../../src/agents/multi/workspace-lease-manager.js";
import { createWorkspaceLeaseManager } from "../../../../src/core/bootstrap-stages/workspace-lease-setup.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

// Nothing of the recording machine's git settings may shape a result.
for (const key of Object.keys(process.env)) if (key.startsWith("GIT_")) delete process.env[key];
process.env["GIT_CONFIG_GLOBAL"] = "/dev/null";
process.env["GIT_CONFIG_NOSYSTEM"] = "1";

const record = recorder("sb-workspace/W4-WS2");
const seed = Number(process.env.SB_SEED ?? 4242);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const sub = <T>(list: readonly T[], odds = 2): T[] => list.filter(() => int(odds) === 0);
const chance = (odds: number) => int(odds) === 0;

const logRoot = mkdtempSync(join(tmpdir(), "ws2-log-"));
createLogger("debug", join(logRoot, "log.txt"));
let seen: unknown[] = [];
const takeLog = () => {
  const all = getLogRingBuffer();
  const fresh = all.filter((e) => !seen.includes(e));
  seen = all;
  return fresh.map((e) => [e.level, e.message, e.meta ?? null]);
};

// ---- pure rules ------------------------------------------------------------------------------------
const num = () => pick([0, 1, -1, 2, 10.5, 1_700_000_000_000, 1_700_000_000_000.25]);
const stamp = () => (chance(6) ? undefined : { m: num(), s: num(), c: chance(4) ? NaN : num(), ...(chance(3) ? { h: pick(["", "ab", "cd"]) } : {}) });
for (let i = 0; i < 80; i++) {
  const s = stamp();
  const now = { mtimeMs: num(), size: num(), ...(chance(3) ? {} : { ctimeMs: num() }) };
  record.case(`stamp-${i}`, "stamp", [s ?? null, now], () => [existedAtSeed(s), stampUnchanged(s, now)]);
}
for (const [i, code] of [undefined, "ENOENT", "ENOTDIR", "EPERM", "EACCES", "ENOTEMPTY", "enoent", ""].entries()) {
  record.case(`gone-${i}`, "gone", [code ?? null], () => isAlreadyGone(Object.assign(new Error("x"), code === undefined ? {} : { code })));
}
const rels = ["a", "b", "c/d", "é", "Z"];
for (let i = 0; i < 80; i++) {
  const side = () => sub(rels).map((r) => [r, stamp() ?? { m: -1, s: -1, c: -1 }] as const);
  const before = side();
  const source = side();
  record.case(`reconcile-${i}`, "reconcile", [before, source], () => {
    const map = new Map(source.map(([k, v]) => [k, { ...v }]));
    const moved = reconcileSeedBaseline(new Map(before), map);
    return [moved, [...map]];
  });
}

// ---- scenarios -------------------------------------------------------------------------------------
type Step =
  | { write: string; text: string }
  | { rm: string }
  | { link: string; to: string }
  | { repo: string }
  | { git: string[] }
  | { manager: Record<string, unknown> }
  | { setup: { project: string; env: Record<string, string> } }
  | { acquire: string; request?: Record<string, unknown> }
  | { commit: string }
  | { release: string }
  | { dispose: true }
  | { fail: string | null }
  | { move: string; to: string }
  | { owner: string; pid: number }
  | { tree: string }
  | { history: string };

function tree(root: string, leases: Map<string, any>): unknown[] {
  const out: unknown[] = [];
  const walk = (dir: string, prefix: string) => {
    // By bytes, as the replay sorts; a lease's random id counts as the name it was acquired under.
    const key = (name: string) => {
      let text = name;
      for (const [acquired, lease] of leases) text = text.replaceAll(lease.id, acquired).replaceAll(lease.id.slice(0, 8), acquired);
      return Buffer.from(text);
    };
    for (const name of readdirSync(dir).sort((a, b) => Buffer.compare(key(a), key(b)))) {
      if (name === ".git") continue;
      const full = join(dir, name);
      const rel = `${prefix}${name}`;
      const st = lstatSync(full);
      if (st.isSymbolicLink()) out.push([`${rel} ->`, readlinkSync(full)]);
      else if (st.isDirectory()) {
        out.push([`${rel}/`, null]);
        walk(full, `${rel}/`);
      } else if (/\.(seed|claim|commit)(\.json)?$|\.strada-lease|lease-seed|lease-owner|ledger|review\.json|manifest\.json$/.test(name)) out.push([rel, null]);
      else out.push([rel, readFileSync(full, "utf8")]);
    }
  };
  if (existsSync(root)) walk(root, "");
  return out;
}

const git = (cwd: string, args: string[]) => {
  const run = spawnSync("git", ["-C", cwd, ...args], { encoding: "utf8" });
  return [run.status, run.stdout];
};

let scenarioCount = 0;
async function scenario(name: string, steps: Step[]) {
  scenarioCount++;
  const root = mkdtempSync(join(tmpdir(), "ws2-"));
  const leases = new Map<string, any>();
  let manager: WorkspaceLeaseManager | undefined;
  let fail: string | null = null;
  let calls: unknown[] = [];
  const runner = async (params: Parameters<typeof runProcess>[0]) => {
    calls.push([params.args, params.cwd, params.timeoutMs, params.maxOutput ?? null]);
    if (fail !== null && params.args.join(" ").includes(fail)) throw new Error("the runner was stopped here");
    return runProcess(params);
  };
  const at = (s: string) => {
    let text = s.replaceAll("$T", root);
    for (const [key, lease] of leases) text = text.replaceAll(`$L${key}`, lease.path);
    return text;
  };
  const results: unknown[] = [];
  takeLog();
  for (const step of steps) {
    calls = [];
    let result: unknown = null;
    try {
      if ("write" in step) {
        mkdirSync(dirname(at(step.write)), { recursive: true });
        writeFileSync(at(step.write), at(step.text));
      } else if ("rm" in step) rmSync(at(step.rm), { recursive: true, force: true });
      else if ("link" in step) {
        mkdirSync(dirname(at(step.link)), { recursive: true });
        symlinkSync(at(step.to), at(step.link));
      } else if ("repo" in step) {
        mkdirSync(at(step.repo), { recursive: true });
        for (const args of [["init", "-q", "-b", "main"], ["config", "user.name", "Test Baker"], ["config", "user.email", "baker@example.invalid"], ["config", "commit.gpgsign", "false"]]) git(at(step.repo), args);
      } else if ("git" in step) result = git(at(step.git[0]!), step.git.slice(1).map(at));
      else if ("manager" in step) {
        const options = JSON.parse(at(JSON.stringify(step.manager)));
        manager = new WorkspaceLeaseManager({ ...options, commandRunner: runner });
      } else if ("setup" in step) {
        const env = JSON.parse(at(JSON.stringify(step.setup.env)));
        manager = createWorkspaceLeaseManager(at(step.setup.project), env);
      } else if ("acquire" in step) {
        const lease = await manager!.acquireLease(JSON.parse(at(JSON.stringify(step.request ?? {}))));
        leases.set(step.acquire, lease);
        result = { kind: lease.kind, path: lease.path, sourceRoot: lease.sourceRoot, leaseRoot: lease.leaseRoot, label: lease.label ?? null, workerId: lease.workerId ?? null };
      } else if ("commit" in step) result = await leases.get(step.commit)!.commit();
      else if ("release" in step) await leases.get(step.release)!.release();
      else if ("dispose" in step) await manager!.dispose();
      else if ("fail" in step) fail = step.fail;
      else if ("move" in step) renameSync(at(step.move), at(step.to));
      else if ("owner" in step) {
        const path = at(step.owner);
        const owner = JSON.parse(readFileSync(path, "utf8"));
        writeFileSync(path, JSON.stringify({ ...owner, pid: step.pid }));
      } else if ("tree" in step) result = tree(at(step.tree), leases);
      else result = [git(at(step.history), ["log", "--format=%s|%an", "-n", "12"]), git(at(step.history), ["status", "--porcelain", "-uall"])];
    } catch (error) {
      result = { err: (error as Error).message };
    }
    results.push({ result: result ?? null, calls, log: takeLog() });
  }
  record.case(name, "scenario", [steps], () => mask(results, root));
  rmSync(root, { recursive: true, force: true });
}

/** Folder names out, and what differs from run to run: ids, object names, times and stacks. */
function mask(value: unknown, root: string): unknown {
  let text = JSON.stringify(value);
  for (const spelled of [realpathSync(root), root]) text = text.replaceAll(spelled, "$T");
  const ids: string[] = [];
  const nth = (id: string) => (ids.includes(id) ? ids.indexOf(id) : ids.push(id) - 1);
  text = text
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => `$U${nth(id)}`)
    .replace(/(orphan-|lease-staging\/|staging\/|lease-changes\/|lease-conflicts\/)[0-9a-f]{8}(?![0-9a-z-])/g, "$1$$S")
    .replace(/"id":"[0-9a-f]{8}"/g, '"id":"$$S"')
    .replace(/\.[0-9a-f]{8}\.(part|tmp)/g, ".$$S.$1")
    .replace(/\b[0-9a-f]{40}\b/g, "$$H")
    .replace(/"head":"[0-9a-f]{7,12}"/g, '"head":"$$h"')
    .replace(/\b(?=[0-9a-f]*[a-f])(?=[0-9a-f]*[0-9])[0-9a-f]{7,12}\b/g, "$$h")
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "$$time")
    .replace(/"stack":"(?:[^"\\]|\\.)*"/g, '"stack":"$$stack"');
  return JSON.parse(text);
}

const P = "$T/bakery";
const LEASES = "$T/leases";
const names = ["Assets/Scripts/Oven.cs", "Assets/Scripts/Mixer.cs", "Assets/Prefabs/Tray.prefab", "ProjectSettings/ProjectVersion.txt", "docs/notes.md", "loose.txt", "a b.txt", "Library/cache.bin", "Temp/t.tmp", "dist/out.js", "Assets/StradaAcceptance/M1/Check.cs", "Packages/manifest.json", "obj/x.dll"];
const texts = ["one", "two two", "three\n", "", "é crème\n"];

/** A project, committed or not; with a submodule where asked. */
function project(isRepo: boolean, submodule: boolean): Step[] {
  const steps: Step[] = [];
  if (submodule) {
    steps.push({ repo: "$T/core" }, { write: "$T/core/Core.cs", text: "core v1" }, { git: ["$T/core", "add", "-A"] }, { git: ["$T/core", "commit", "-q", "-m", "core"] });
  }
  if (isRepo) steps.push({ repo: P });
  for (const rel of names.filter((r) => r === "Assets/Scripts/Oven.cs" || chance(2))) steps.push({ write: `${P}/${rel}`, text: `${rel} ${pick(texts)}` });
  if (isRepo) {
    if (submodule) steps.push({ git: [P, "-c", "protocol.file.allow=always", "submodule", "add", "-q", "$T/core", "Packages/Core"] });
    steps.push({ write: `${P}/.gitignore`, text: "Library/\nTemp/\n" }, { git: [P, "add", "-A"] }, { git: [P, "commit", "-q", "-m", "first"] });
  }
  return steps;
}

/** What somebody does in a tree. */
function edits(root: string, count: number): Step[] {
  return Array.from({ length: count }, (): Step => {
    const rel = chance(3) ? "Assets/Scripts/Oven.cs" : pick(names);
    if (chance(5)) return { rm: `${root}/${rel}` };
    return { write: `${root}/${rel}`, text: `${pick(["agent", "person"])} ${pick(texts)}` };
  });
}

const commitIn = (dir: string, message: string): Step[] => [{ git: [dir, "add", "-A"] }, { git: [dir, "-c", "commit.gpgsign=false", "commit", "-q", "--no-verify", "-m", message] }];
const look: Step[] = [{ tree: P }, { history: P }, { tree: LEASES }];

for (let i = 0; i < 90; i++) {
  const isRepo = !chance(4);
  const submodule = isRepo && chance(4);
  const steps: Step[] = project(isRepo, submodule);
  if (isRepo && chance(2)) steps.push(...edits(P, 1 + int(3)));
  if (isRepo && submodule && chance(2)) steps.push({ write: `${P}/Packages/Core/Core.cs`, text: "core dirty" });
  steps.push({ manager: { projectRoot: P, leaseRoot: LEASES, ...(chance(6) ? { preferGitWorktree: false } : {}), ...(chance(4) ? { additionalExcludes: pick([["dist"], ["Library", "obj"], []]) } : {}) } });
  const request: Record<string, unknown> = {};
  if (chance(2)) request["workerId"] = pick(["worker-a", " Worker B! ", "", "../x", "é"]);
  if (chance(3)) request["label"] = pick(["Review Worker", "  ", "x".repeat(60)]);
  if (chance(5)) request["forceTempCopy"] = true;
  steps.push({ acquire: "1", request }, { tree: "$L1" }, { history: "$L1" });
  steps.push(...edits("$L1", int(5)));
  if (isRepo && chance(3)) {
    steps.push(...commitIn("$L1", pick(["lease work", "campaign: m1", "fix: the oven"])));
    if (chance(2)) steps.push(...edits("$L1", 1 + int(2)));
  }
  if (submodule && chance(2)) steps.push({ write: "$L1/Packages/Core/Core.cs", text: "agent core" }, ...(chance(2) ? commitIn("$L1/Packages/Core", "core work") : []));
  if (chance(2)) steps.push(...edits(P, 1 + int(3)));
  if (isRepo && chance(5)) steps.push(...commitIn(P, "person commit"));
  if (chance(8)) steps.push({ fail: pick(["HEAD^{tree}", "rev-parse", "cherry-pick", "write-tree", "diff", "status"]) });
  steps.push({ commit: "1" }, ...look);
  if (chance(2)) {
    steps.push({ fail: null }, ...edits("$L1", 1 + int(3)));
    if (chance(2)) steps.push(...edits(P, 1));
    steps.push({ commit: "1" }, ...look);
  }
  steps.push({ release: "1" }, ...look);
  if (chance(3)) steps.push({ commit: "1" }, ...look);
  if (chance(4)) steps.push({ release: "1" });
  if (chance(4)) steps.push({ acquire: "2", request: { workerId: "second" } }, { dispose: true }, { tree: LEASES });
  await scenario(`lease-${i}`, steps);
}

// A crashed owner: its lease root is moved aside so that the next manager is the first to see it.
for (let i = 0; i < 30; i++) {
  const isRepo = !chance(3);
  const steps: Step[] = [...project(isRepo, isRepo && chance(5)), { manager: { projectRoot: P, leaseRoot: LEASES } }, { acquire: "1", request: { workerId: "crashed", ...(chance(4) ? { forceTempCopy: true } : {}) } }];
  steps.push(...edits("$L1", 1 + int(4)));
  if (isRepo && chance(3)) steps.push(...commitIn("$L1", "work of the crashed run"));
  if (chance(2)) steps.push(...edits(P, 1 + int(2)));
  if (!chance(5)) steps.push({ owner: "$L1/.strada-lease-owner.json", pid: 2 ** 30 });
  if (chance(5)) steps.push({ rm: "$T/leases" + "/nothing" });
  steps.push({ move: LEASES, to: "$T/dead" }, { manager: { projectRoot: P, leaseRoot: "$T/dead" } }, { acquire: "2", request: { workerId: "after" } }, { tree: "$L2" }, { tree: P }, { history: P }, { tree: "$T/dead" }, { dispose: true });
  await scenario(`salvage-${i}`, steps);
}

// What is refused.
const refused: Step[][] = [
  [{ manager: { projectRoot: "  ", leaseRoot: LEASES } }],
  [{ manager: { projectRoot: "$T/none", leaseRoot: LEASES } }],
  [...project(false, false), { manager: { projectRoot: P, leaseRoot: LEASES } }, { acquire: "1", request: { sourceRoot: "$T/none" } }, { acquire: "1", request: { sourceRoot: "$T" } }, { tree: LEASES }],
  [...project(false, false), { manager: { projectRoot: P, leaseRoot: LEASES } }, { acquire: "1" }, { write: "$L1/derived.txt", text: "d" }, { acquire: "2", request: { sourceRoot: "$L1", workerId: "child" } }, { tree: "$L2" }, { rm: "$L1" }, { write: "$L2/late.txt", text: "l" }, { commit: "2" }, { release: "2" }, { tree: LEASES }],
  [...project(false, false), { setup: { project: P, env: { WORKSPACE_LEASE_ROOT: "relative/leases" } } }],
  [...project(false, false), { setup: { project: P, env: { WORKSPACE_LEASE_ROOT: `  ${LEASES}  `, WORKSPACE_COPY_EXCLUDES: "docs, dist" } } }, { acquire: "1" }, { tree: "$L1" }, { release: "1" }],
  [...project(true, false), { manager: { projectRoot: P, leaseRoot: `${P}/.strada/leases` } }, { write: `${P}/uncommitted.txt`, text: "u" }, { acquire: "1" }, { tree: "$L1" }, { commit: "1" }, { release: "1" }],
];
for (const [i, steps] of refused.entries()) await scenario(`refused-${i}`, steps);

record.write();
rmSync(logRoot, { recursive: true, force: true });
