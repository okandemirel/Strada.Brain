// Records the original of W4-WS1 at its public surface. A world is built step by step and `$T` stands for
// its folder; commands go to a scripted runner that keeps the order of calls, and each case keeps what
// was logged. Every file that a time is compared of gets its own. SB_SEED draws held-out inputs.
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, rmSync, symlinkSync, lstatSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { markCaptureEntry, pruneCaptureEntries } from "../../../../src/agents/multi/capture-retention.js";
import { isDerivedBuildOutput } from "../../../../src/agents/multi/derived-build-output.js";
import { shedKeptLease, keepLeaseForSalvage } from "../../../../src/agents/multi/kept-lease.js";
import { indexChangedFiles, indexPublishedFiles, indexRunFileChanges, publishedPaths, registerCheckoutCodeIndex, LEASE_PUBLICATION, RUN_FILE_TOOL } from "../../../../src/agents/multi/lease-code-index.js";
import { clearCommitLedger, readCommitLedger, writeCommitLedger } from "../../../../src/agents/multi/lease-commit-ledger.js";
import { hashLeasePaths, listLeaseCommits, preserveLeaseCommits, readCommitDiffs, readLeaseBaseline } from "../../../../src/agents/multi/lease-commit-list.js";
import { workspaceCopyExcludes } from "../../../../src/agents/multi/lease-copy-excludes.js";
import { switchedLeaseRefusal } from "../../../../src/agents/multi/lease-head-guard.js";
import { allMadeIn, leaseHoldsOnlyItsOwn, readHeadLog, reflogOnEnv, wroteACommit } from "../../../../src/agents/multi/lease-head-log.js";
import { isBelowRepositoryTop } from "../../../../src/agents/multi/lease-repository-top.js";
import { readHead, seededRevision, seedHeadVerdict } from "../../../../src/agents/multi/lease-seed-revision.js";
import { readLeaseSeed, writeLeaseSeed } from "../../../../src/agents/multi/lease-seed-sidecar.js";
import { listSubmodulePaths, replaySubmoduleCommits } from "../../../../src/agents/multi/lease-submodule-replay.js";
import { appendLeaseLedger, isSystemOwnedCheckPath, readLeaseLedger, systemOwnedDeletionReason } from "../../../../src/agents/multi/system-owned-path.js";
import { applyUndo, discardChangeReview, isReviewId, keepChanges, keepChangesExclusive, listChangeReviews, previewUndo, pruneChangeReviews, readChangeReview, readDecisionOutcome, recordChangeReview, writeDecisionOutcome } from "../../../../src/agents/multi/workspace-change-review.js";
import { findModuleTwin } from "../../../../src/agents/orchestrator.js";
import { isUnityEditorExclusiveTool, withUnityEditorLock } from "../../../../src/agents/unity-editor-lock.js";
import { acquireProjectWriteLock } from "../../../../src/common/project-write-lock.js";
import { filesChangedBetween, gitAtRoot, listIntegrationBranches, mergeDeliveredBranch } from "../../../../src/tasks/background-executor-git.js";
import { isRecordingArtifact, judgePublication, recorderOutputIn } from "../../../../src/tasks/publication.js";
import { inJson, maskDir, pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_790_000_000_000;
pin({ now: NOW });
const record = recorder("sb-workspace/W4-WS1");
const seed = Number(process.env.SB_SEED ?? 4141);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const sub = <T>(list: readonly T[], odds = 2): T[] => list.filter(() => int(odds) === 0);

const logRoot = mkdtempSync(join(tmpdir(), "ws1-log-"));
createLogger("debug", join(logRoot, "log.txt"));
let logged = 0;
let seen: unknown[] = [];
const takeLog = () => {
  const all = getLogRingBuffer();
  const fresh = all.filter((e) => !seen.includes(e));
  seen = all;
  logged += fresh.length;
  return fresh.map((e) => [e.level, e.message, e.meta ?? null]);
};

// ---- worlds ----------------------------------------------------------------------------------------
type Step =
  | { dir: string }
  | { file: string; text?: string; mtime?: number }
  | { link: string; to: string }
  | { git: string[] }
  | { mode: string };

// On Windows the world differs where `tests/replay.rs` builds it differently: the folder outside
// the project is the system's own for `/usr`, and a link's target reads back absolute.
const windows = process.platform === "win32";
const linkTarget = (to: string) => (windows && to === "/usr" ? process.env.SystemRoot! : to);
/** A link's target as a recording names it. */
function recordedTarget(root: string, to: string): string {
  if (!windows) return to;
  if (to.toLowerCase() === process.env.SystemRoot!.toLowerCase()) return "/usr";
  // Written `$T/../x`, Windows reads it back beside the root.
  const beside = dirname(root);
  const under = (dir: string) => to === dir || to.startsWith(`${dir}\\`);
  return under(beside) && !under(root) ? `$T/..${to.slice(beside.length)}` : to;
}

/** `git -C <root>/<first> <the rest>`, what it wrote; a world may hold a command that fails. */
const git = (root: string, [folder, ...args]: string[]) => spawnSync("git", ["-C", `${root}/${folder}`, ...args], { encoding: "utf8" }).stdout;

function build(steps: Step[]): string {
  const root = mkdtempSync(join(tmpdir(), "ws1-"));
  const at = (p: string) => p.replaceAll("$T", root);
  for (const step of steps) {
    if ("dir" in step) mkdirSync(at(step.dir), { recursive: true });
    else if ("mode" in step) chmodSync(at(step.mode), 0o755);
    else if ("git" in step) git(root, step.git.map(at));
    else if ("link" in step) {
      mkdirSync(dirname(at(step.link)), { recursive: true });
      symlinkSync(at(linkTarget(step.to)), at(step.link));
    } else {
      mkdirSync(dirname(at(step.file)), { recursive: true });
      // In a JSON file the root is written as JSON writes it.
      writeFileSync(at(step.file), (step.text ?? "").replaceAll("$T", step.file.endsWith(".json") ? inJson(root) : root));
    }
  }
  // Times last, deepest first, so that writing inside a folder does not move its time again.
  for (const step of [...steps].reverse()) {
    if ("file" in step && step.mtime !== undefined) utimesSync(at(step.file), step.mtime, step.mtime);
    if ("dir" in step && (step as { mtime?: number }).mtime !== undefined) utimesSync(at(step.dir), (step as { mtime: number }).mtime, (step as { mtime: number }).mtime);
  }
  return root;
}

/** Every entry under `root`, sorted: `name/`, `name -> target`, or `name` with its text. */
function tree(root: string): unknown[] {
  const out: unknown[] = [];
  const walk = (dir: string, prefix: string) => {
    for (const name of readdirSync(dir).sort()) {
      const full = join(dir, name);
      const rel = `${prefix}${name}`;
      const st = lstatSync(full);
      if (st.isSymbolicLink()) out.push([`${rel} ->`, recordedTarget(root, readlinkSync(full))]);
      else if (st.isDirectory()) {
        out.push([`${rel}/`, null]);
        walk(full, `${rel}/`);
      } else out.push([rel, readFileSync(full, "utf8")]);
    }
  };
  walk(root, "");
  return out;
}

/** Folder names out, and what differs from run to run. */
function mask(value: unknown, root: string | undefined): unknown {
  let text = JSON.stringify(value === undefined ? null : value);
  if (root !== undefined) {
    for (const spelled of [realpathSync(root), root]) text = maskDir(text, spelled);
  }
  // On Windows the separator may be a `\\`, doubled in the JSON text; it is kept as found.
  const [part, folder] = windows
    ? [/staging(\/|\\\\)[0-9a-f]{8}(\/|\\\\)[0-9a-f]{8}\.part/g, /staging(\/|\\\\)[0-9a-f]{8}(?=[/'\\])/g]
    : [/staging(\/)[0-9a-f]{8}(\/)[0-9a-f]{8}\.part/g, /staging(\/)[0-9a-f]{8}(?=[/'])/g];
  text = text
    .replace(part, "staging$1$$U$2$$U.part")
    .replace(folder, "staging$1$$U")
    .replace(/\.json\.[0-9a-f]{8}\.tmp/g, ".json.$$U.tmp");
  return JSON.parse(text);
}

// ---- the runner ------------------------------------------------------------------------------------
type Answer = { exitCode?: number; stdout?: string; stderr?: string; reject?: string };
function runner(script: Answer[], calls: unknown[], root?: string) {
  const queue = [...script];
  return async (params: { command: string; args: string[]; cwd: string; timeoutMs: number; maxOutput?: number }) => {
    calls.push([params.command, params.args, params.cwd, params.timeoutMs, params.maxOutput ?? null]);
    const answer = queue.shift() ?? { exitCode: 1 };
    if (answer.reject !== undefined) throw new Error(answer.reject);
    const at = (s: string) => (root === undefined ? s : s.replaceAll("$T", root));
    return { exitCode: answer.exitCode ?? 0, stdout: at(answer.stdout ?? ""), stderr: at(answer.stderr ?? ""), timedOut: false, durationMs: 1 };
  };
}

/** One call in a world: what it returned or threw, what it asked the runner and logged, and the files after. */
async function inWorld(name: string, op: string, world: Step[], args: unknown, call: (root: string, args: any, calls: unknown[]) => unknown, files = false) {
  const root = build(world);
  const calls: unknown[] = [];
  const real = JSON.parse(JSON.stringify(args ?? null).replaceAll("$T", inJson(root)));
  takeLog();
  let result: unknown;
  try {
    result = { ok: (await call(root, real, calls)) ?? null };
  } catch (error) {
    result = { err: (error as Error).message };
  }
  const outcome = { result, calls, log: takeLog(), files: files ? tree(root) : null };
  record.case(name, op, [world, args], () => mask(outcome, root));
  rmSync(root, { recursive: true, force: true });
}

// ---- pure rules ------------------------------------------------------------------------------------
const segments = ["bin", "obj", "Debug", "release", "DEBUG", "net8.0", "netstandard2.1", "net8.0-android", "netcoreapp3.1", "net", "Tools", "Assets", "X", "Custom", "a.dll", "a.cs", "A.VB", "b.fs", "project.assets.json", "project.nuget.cache", "Core.csproj.nuget.g.props", "Core.csproj.nuget.dgspec.json", "levels.dgspec.json", "Core.assets.cache", "x.AssemblyInfoInputs.cache", "y.sourcelink.json", "Core.csproj.FileListAbsolute.txt", "Core.AssemblyInfo.cs", "terrain.cache", "", ".", "Recordings", "tests", "playmode-last.json", "playthrough-verdict.json", "frame_12.png", "frame-1.JPG", "frame٣.png", "capture-manifest.json", "notes.md", "obj ", "Obj"];
const somePath = () => Array.from({ length: 1 + int(5) }, () => pick(segments)).join(pick(["/", "/", "/", "\\"]));
for (let i = 0; i < 350; i++) {
  const p = i % 4 === 0 ? `Recordings/${somePath()}` : somePath();
  record.case(`derived-${i}`, "derived", [p], () => [isDerivedBuildOutput(p), isRecordingArtifact(p)]);
}
const files = () => some(["Assets/Rules.cs", "Tools/X/obj/Debug/a.dll", "Recordings/tests/playmode-last.json", "Recordings/p/own.png", "a b.cs", "Assets/obj/L.AssemblyInfo.cs", "é.cs", "x/obj/project.assets.json"], 11);
for (let i = 0; i < 140; i++) {
  const raw: Record<string, unknown> = {};
  for (const key of ["written", "conflicts", "removed", "failed"]) if (int(3) !== 0) raw[key] = int(3) === 0 ? [] : files();
  if (int(2) === 0) raw["quarantined"] = pick([0, 1, 2, 5, 11, 1.5, -1]);
  const owned = int(2) === 0 ? sub(["Recordings/p/own.png", "Assets/Rules.cs", "a b.cs"]) : undefined;
  record.case(`judge-${i}`, "judge", [raw, owned ?? null], () => judgePublication(raw, owned && new Set(owned)));
}
for (const [i, name] of ["unity_verify_change", "unity_compile", "unity_compile_status", "unity_playmode_verify", "unity_playthrough", "unity_scene_build", "unity_build_player", "unity_run_player", "unity_install_player", "unity_prerender_frames", "unity_scene_analyze", "file_read", "unity_", "Unity_verify", "unity_run_player2"].entries()) {
  record.case(`editor-${i}`, "editor", [name], () => isUnityEditorExclusiveTool(name));
}
const ids = ["task-1", "a", "", ".a", "-a", "_a", "a..b", "a.b", "a/b", "a\\b", "A".repeat(128), "A".repeat(129), "é", "a b", "a\n", "9.json", "..", "a-_.9"];
for (const [i, id] of [...ids, ...Array.from({ length: 40 }, () => some(["a", "Z", "0", ".", "-", "_", "/", " ", "é"], 6).join(""))].entries()) {
  record.case(`id-${i}`, "review-id", [id], () => isReviewId(id));
}
const moves = ["commit", "commit (initial)", "commit (amend)", "cherry-pick", "revert", "am", "amend", "rebase (pick)", "rebase (finish)", "rebase -i (squash)", "pull --rebase (continue)", "merge topic", "checkout", "reset", "commit-x", "committed", "", "rebase (merge)"];
for (let i = 0; i < 150; i++) {
  const subject = pick([`${pick(moves)}: ${pick(["fast-forward", "Merge made by the 'ort' strategy.", "x", "a: b", ""])}`, pick(moves)]);
  record.case(`wrote-${i}`, "wrote", [subject], () => wroteACommit(subject));
}
for (const [i, value] of [undefined, "", "Library", " Library , Temp ,,obj ", ",", "  ", "A B,\u00a0c\ufeff"].entries()) {
  record.case(`excludes-${i}`, "excludes", [value ?? null], () => workspaceCopyExcludes(value === undefined ? {} : { WORKSPACE_COPY_EXCLUDES: value }));
}
for (const [i, count] of [undefined, "", "0", "2", "x", "1.5", "0x10", " 3 ", "-1", "1e3", "Infinity", "NaN", "-0"].entries()) {
  if (count === undefined) delete process.env["GIT_CONFIG_COUNT"];
  else process.env["GIT_CONFIG_COUNT"] = count;
  record.case(`reflog-env-${i}`, "reflog-env", [count ?? null], () => Object.entries(reflogOnEnv()).filter(([k]) => k.startsWith("GIT_CONFIG")));
  delete process.env["GIT_CONFIG_COUNT"];
}

// ---- kept lease, captures, twins -------------------------------------------------------------------
const leaseParts: Step[] = [{ file: "$T/root/task-1/Library/a/blob", text: "cache" }, { file: "$T/root/task-1/Temp/x" }, { file: "$T/root/task-1/Temp/UnityLockfile" }, { file: "$T/root/task-1/obj/o" }, { file: "$T/root/task-1/Logs" }, { file: "$T/root/task-1/Assets/Work.cs", text: "w" }, { link: "$T/root/task-1/Builds", to: "$T/outside" }, { file: "$T/outside/keep" }];
const names = ["Library", "Temp", "obj", "Logs", "Builds", "Missing", "..", ".", "", "Assets/Work.cs", "a\\b", "Assets", "UserSettings"];
for (let i = 0; i < 60; i++) {
  const world = i % 5 === 0 ? leaseParts : leaseParts.filter((s) => !("file" in s && s.file.endsWith("UnityLockfile")) && int(6) !== 0);
  const lease = pick([{ path: "$T/root/task-1", leaseRoot: "$T/root" }, { path: "$T/root/task-1", leaseRoot: "$T/root" }, { path: "$T/root/task-1", leaseRoot: "$T/elsewhere" }, { path: "$T/root", leaseRoot: "$T/root" }, { path: "$T/root/../root/task-1", leaseRoot: "$T/root/" }]);
  const chosen = int(4) === 0 ? null : some(names, 6);
  await inWorld(`shed-${i}`, "shed", world, [lease, chosen], (_r, [l, n]) => shedKeptLease(l, n ?? undefined), true);
  await inWorld(`keep-${i}`, "keep-lease", world, [lease, "kept for salvage", { why: "x", cachesDropped: 1 }], (_r, [l, m, f]) => keepLeaseForSalvage(l, m, f), true);
}
for (let i = 0; i < 40; i++) {
  const world: Step[] = [];
  const count = pick([0, 2, 4, 6, 9]);
  for (let n = 0; n < count; n++) {
    const entry = `$T/Recordings/e${n}`;
    const marked = int(4) !== 0;
    const flat = int(6) === 0;
    const mtime = 1_700_000_000 + pick([0, 10, 10, 20, 30, 40.5, 40.25, n * 7]);
    if (flat) world.push({ file: entry, text: "flat", mtime });
    else {
      if (marked) world.push({ file: `${entry}/.strada-capture`, text: "lease" });
      for (let f = 0; f < int(3); f++) world.push({ file: `${entry}/frame_${f}.png`, text: "x".repeat(10 + f) });
      if (int(3) === 0) world.push({ file: `${entry}/deep/er/z`, text: "zz" });
      if (int(6) === 0) world.push({ link: `${entry}/dangling`, to: "$T/nowhere" });
      world.push({ dir: entry, mtime } as Step);
    }
  }
  if (count === 0 && int(3) === 0) world.push({ file: "$T/Recordings", text: "not a folder" });
  const keep = int(5);
  await inWorld(`prune-${i}`, "prune", world, [keep], (root, [k]) => pruneCaptureEntries(root, k), true);
  const entry = pick(["e0", "e1", "missing", "e2/deep"]);
  await inWorld(`mark-${i}`, "mark", world, [entry], (root, [e]) => markCaptureEntry(root, e), true);
}
for (let i = 0; i < 40; i++) {
  const world: Step[] = sub(["Assets/Modules/A/Scripts/Utils.cs", "Assets/Modules/B/Utils.cs", "Assets/Modules/B/deep/Game.cs", "Assets/Modules/Utils.cs/x", "Assets/Scripts/Utils.cs", "Assets/Modules/Z/Utils.CS"]).map((f) => ({ file: `$T/${f}`, text: f }));
  const loose = pick(["Assets/Scripts/Utils.cs", "Assets/Game.cs", "x/Other.cs", "Utils.cs"]);
  await inWorld(`twin-${i}`, "twin", world, [loose], (root, [l]) => findModuleTwin(root, l));
}

// ---- system-owned paths ----------------------------------------------------------------------------
const checkWorld: Step[] = [{ file: "$T/p/Assets/StradaAcceptance/M1/A.cs", text: "// check" }, { dir: "$T/p/Assets/Scripts" }, { link: "$T/p/Assets/Scripts/Short", to: "$T/p/Assets/StradaAcceptance" }, { link: "$T/link", to: "$T/p" }, { file: "$T/lease/Assets/StradaAcceptance/M1/A.cs" }];
const checkSegments = ["Assets", "assets", "StradaAcceptance", "stradaacceptance", "StradaAcceptance.meta", "STRADAACCEPTANCE", "StradaAcceptanceExtra", "Scripts", "Short", "M1", "A.cs", "..", ".", "", "C:", "Packages"];
const checkPath = () => {
  const rel = Array.from({ length: 1 + int(5) }, () => pick(checkSegments)).join(pick(["/", "/", "\\"]));
  return pick([rel, rel, `$T/p/${rel}`, `$T/link/${rel}`, `$T/lease/${rel}`, `/${rel}`, `./${rel}`]);
};
for (let i = 0; i < 260; i++) {
  const p = i === 0 ? "" : checkPath();
  const root = pick([undefined, "$T/p", "$T/link", "$T/lease", "$T/missing"]);
  await inWorld(`check-${i}`, "check-path", checkWorld, [p, root ?? null], (_r, [path, r]) => isSystemOwnedCheckPath(path, r ?? undefined));
}
const rels = ["a.cs", "Assets\\b.cs", "Assets/b.cs", " c.cs ", "", "d.cs\r", "a.cs"];
for (let i = 0; i < 40; i++) {
  const world: Step[] = pick([[], [{ file: "$T/.strada/lease-written.log", text: "a.cs\n  x y \r\n\nAssets/b.cs\na.cs\n" }], [{ file: "$T/.strada/lease-written.log", text: "" }], [{ dir: "$T/.strada/lease-written.log" }], [{ file: "$T/.strada", text: "file" }]]) as Step[];
  const add = some(rels, 4);
  await inWorld(`ledger-${i}`, "ledger", world, [add], (root, [a]) => {
    const before = readLeaseLedger(root);
    appendLeaseLedger(root, a);
    const after = readLeaseLedger(root);
    return [before ? [...before] : null, after ? [...after] : null];
  }, true);
}
const deletions = ["Assets/Scripts/Utils.cs", "Assets\\Scripts\\Utils.cs", "Assets/Scripts/Utils.cs.meta", "Assets/Editor/Utils.cs", "Assets/Tests/InitTestScene1.unity", "Assets/Scenes/Main.unity", "Assets/Scenes/InitTestSceneab.unity.meta", "Assets/Editor/Build.UNITY", "Assets/StradaAcceptance/M1/A.cs", "assets/stradaacceptance/x.cs.META", "Packages/Submodules/Strada.Core/a.cs", "Packages/manifest.json", "Packages/manifest.json.meta", "Assets/Game.cs", "Other/Utils.cs", "docs/a.md", "Assets/Modules/A/Utils.cs"];
const subjects = ["campaign: m1\n", "Campaign: x\nsalvaged from lease t\nauto-watchdog\n", "campaign: m\nfix by hand\n", "\n  \n", "", "lease: Salvaged From Lease\n", "my campaign: no\n", "  campaign: padded  \n"];
for (let i = 0; i < 220; i++) {
  const world: Step[] = [];
  if (int(2) === 0) world.push({ file: "$T/Assets/Modules/A/Utils.cs", text: "same" });
  if (int(2) === 0) world.push({ file: "$T/Assets/Scripts/Utils.cs", text: pick(["same", "other"]) });
  if (int(3) === 0) world.push({ file: "$T/Packages/manifest.json", text: pick(['{"dependencies":{"com.strada.core":"file:x"}}', '{"dependencies":{}}']) });
  const ledger = int(5);
  if (ledger === 1) world.push({ file: "$T/.strada/lease-written.log", text: `${some(deletions, 6).join("\n")}\nAssets/Scripts/Utils.cs\n` });
  if (ledger === 2) world.push({ file: "$T/.strada/lease-written.log", text: "nothing.cs\n" });
  if (ledger === 3) world.push({ dir: "$T/.strada/lease-written.log" });
  const rel = pick(deletions);
  const answers: Answer[] = [pick([{ stdout: pick(subjects) }, { stdout: pick(subjects) }, { exitCode: 128, stdout: "campaign: x" }, { reject: "spawn git ENOENT" }])];
  await inWorld(`deletion-${i}`, "deletion", world, [rel, answers], (root, [r, a], calls) => systemOwnedDeletionReason(runner(a, calls), root, r));
}

// ---- ledgers and sidecars --------------------------------------------------------------------------
const jsons = ['{"startedAt":5,"sourceRoot":"/s","planned":["a",1,"b"]}', '{"startedAt":"5","planned":[]}', '{"startedAt":1e999,"sourceRoot":7,"planned":[]}', '{"planned":[]}', '{"startedAt":1,"planned":{}}', "null", "[]", "{", '"x"', "{\"startedAt\":1,\"sourceRoot\":\"é\",\"planned\":[\"𝛼\",\"\\t\"]}"];
for (const [i, text] of jsons.entries()) {
  await inWorld(`commit-read-${i}`, "commit-read", [{ file: "$T/l.commit.json", text }], [], (root) => readCommitLedger(join(root, "l")));
}
await inWorld("commit-write", "commit-write", [{ dir: "$T" }], [{ startedAt: NOW, sourceRoot: "/p é", planned: ["a", "b\\c", "\u2028\u007f"] }], (root, [l]) => {
  writeCommitLedger(join(root, "l"), l);
  writeCommitLedger(join(root, "no/dir/l"), l);
  return null;
}, true);
await inWorld("commit-clear", "commit-clear", [{ file: "$T/l.commit.json", text: "x" }, { dir: "$T/d.commit.json" }], [], (root) => {
  clearCommitLedger(join(root, "l"));
  clearCommitLedger(join(root, "d"));
  clearCommitLedger(join(root, "none"));
  return null;
}, true);

const stamp = () => pick<unknown>([["a.cs", 1.5, 2, 3], ["b/c.cs", 10], ["d", "x", 1], ["e", null, null, null, 1], ["f", 1, "2", null, 0, "abc"], ["g", 1, 2, 3, 0, ""], ["a.cs", 9, 9, 9], [1, 2], "x", [], ["h", 1, 2, 3, true, 4], ["i", -0, 1e21, 1.25e-7], ["j", 1, 2, 3, "1"]]);
const seedJson = () => {
  const raw: Record<string, unknown> = {};
  if (int(3) !== 0) raw["seedRevision"] = pick(["abc", null, 4, ""]);
  if (int(2) === 0) raw["seedHead"] = "old";
  if (int(3) !== 0) raw["baseline"] = pick<unknown>([{ commit: "c", submodules: {} }, { commit: "c", submodules: { "z/a": "s", "2": "t", "1": 5 } }, { commit: "c", submodules: ["x", null] }, { commit: "c", submodules: null }, { commit: 3, submodules: {} }, { commit: "c" }, { submodules: {} }, null, 5, "x", { commit: "c", submodules: "s" }]);
  if (int(9) !== 0) raw["leaseSeed"] = int(9) === 0 ? {} : some([1], 4).map(stamp);
  if (int(9) !== 0) raw["sourceSeed"] = some([1], 3).map(stamp);
  return pick([JSON.stringify(raw), JSON.stringify(raw), JSON.stringify(raw), "{", "null", "7"]);
};
const showSeed = (s: ReturnType<typeof readLeaseSeed>) =>
  s && {
    seedHead: s.seedHead ?? null,
    leaseSeed: [...s.leaseSeed].map(([k, v]) => [k, String(v.m), String(v.s), String(v.c), v.absent === true, v.h ?? null]),
    sourceSeed: [...s.sourceSeed].map(([k, v]) => [k, String(v.m), String(v.s), String(v.c), v.absent === true, v.h ?? null]),
    baseline: s.baseline ?? null,
    revisionUnrecorded: s.revisionUnrecorded === true,
  };
for (let i = 0; i < 140; i++) {
  const where = pick(["$T/l.seed.json", "$T/l.seed.json", "$T/l/.strada-lease-seed.json"]);
  await inWorld(`seed-${i}`, "seed", [{ file: where, text: seedJson() }, { dir: "$T/w" }], [], (root) => {
    const read = readLeaseSeed(join(root, "l"));
    if (read) writeLeaseSeed(join(root, "w/x"), read);
    return showSeed(read);
  }, true);
}
await inWorld("seed-none", "seed", [{ dir: "$T/w" }], [], (root) => showSeed(readLeaseSeed(join(root, "l"))), true);

// ---- git runner ------------------------------------------------------------------------------------
const sha = (c: string) => c.repeat(40);
const shas = [sha("a"), sha("b"), sha("c"), sha("d")];
const headOut = () => pick<Answer>([{ stdout: `${pick(shas)}\n` }, { stdout: `${pick(shas)}\n` }, { stdout: "abc\n" }, { stdout: sha("A") }, { exitCode: 1, stdout: sha("a") }, { reject: "boom" }]);
const gitWorld = (): Step[] => [
  ...pick<Step[]>([[{ file: "$T/w/.git", text: "gitdir: x" }], [{ file: "$T/w/.git", text: "gitdir: x" }], [{ dir: "$T/w/.git" }], [{ dir: "$T/w" }]]),
  ...pick<Step[]>([[{ dir: "$T/p/.git" }], [{ dir: "$T/p/.git" }], [{ dir: "$T/p" }]]),
  ...pick<Step[]>([[], [{ file: "$T/w/.gitmodules", text: "x" }]]),
  ...sub<Step>([{ file: "$T/w/sub/.git" }, { file: "$T/p/sub/.git" }, { file: "$T/w/Packages/Submodules/Strada.Core/.git" }, { file: "$T/p/Packages/Submodules/Strada.Core/.git" }, { file: "$T/w/two words/.git" }, { file: "$T/p/two words/.git" }], 3).concat(int(2) === 0 ? [{ file: "$T/w/sub/.git" }, { file: "$T/p/sub/.git" }] : []),
];
const modulesOut: Answer = { stdout: "submodule.sub.path sub\nsubmodule.s.path Packages/Submodules/Strada.Core\n  submodule.t.path   two  words  \nbare\n\n" };
const logOut = () => {
  const lines = some([1], 7).map(() => `${pick(shas)}\0${pick(["w@x", "lease@strada.local", "u@y"])}\0${pick(["commit: a", "checkout: moving from a to b", "reset: moving to HEAD~1", "", "merge x: fast-forward", "merge x: Merge made by the 'ort' strategy.", "rebase (finish): refs", "rebase (pick): y", "reset: moving to HEAD", "commit (amend): z"])}`);
  return pick<Answer>([{ stdout: `${lines.join("\n")}\n` }, { stdout: `${lines.join("\n")}\n` }, { exitCode: 128 }]);
};
const shaList = () => pick<Answer>([{ stdout: `${some(shas, 3).join("\n")}\n` }, { stdout: ` ${some(shas, 3).join(" \n\t")}\n\n` }, { stdout: "" }, { exitCode: 1, stdout: sha("a") }]);
const showOut = () => pick<Answer>([{ stdout: `W\0w@x\0 subject\n\nbody\n` }, { stdout: `L\0lease@strada.local\0seed\n` }, { exitCode: 1 }, { stdout: "only-name" }, { stdout: "n\0e\0m\0more\n" }, { stdout: "" }]);
for (let i = 0; i < 70; i++) {
  const world = gitWorld();
  await inWorld(`read-head-${i}`, "read-head", world, ["$T/w", [headOut()]], (_r, [dir, a], calls) => readHead(runner(a, calls), dir));
  const baseline = pick([undefined, "", sha("e")]);
  const listScript = [shaList(), showOut(), showOut(), showOut(), showOut()];
  await inWorld(`list-${i}`, "list-commits", world, ["$T/w", baseline ?? null, listScript], async (_r, [dir, base, a], calls) => {
    let unreadable = 0;
    const commits = await listLeaseCommits(runner(a, calls), dir, 1000, base ?? undefined, () => unreadable++);
    return [commits, unreadable];
  });
  const preserveScript = [shaList(), showOut(), showOut(), showOut(), pick<Answer>([{}, { exitCode: 1, stderr: `  ${"é".repeat(150)}😀${"x".repeat(100)}  ` }, { reject: "no git" }])];
  const replayed = sub(shas, 3);
  await inWorld(`preserve-${i}`, "preserve", world, ["$T/p", "$T/w", baseline ?? null, replayed, preserveScript], (_r, [p, w, base, done, a], calls) => preserveLeaseCommits(runner(a, calls), p, w, 500, base ?? undefined, new Set(done)));
  await inWorld(`baseline-${i}`, "read-baseline", world, ["$T/w", [headOut(), modulesOut, headOut(), headOut(), headOut()]], (_r, [dir, a], calls) => readLeaseBaseline(runner(a, calls), dir, 700));
  await inWorld(`modules-${i}`, "submodule-paths", world, ["$T/w", [pick<Answer>([modulesOut, { exitCode: 1, stdout: "a b" }, { stdout: "" }])]], (_r, [dir, a], calls) => listSubmodulePaths(runner(a, calls), dir, 100));
  await inWorld(`head-log-${i}`, "head-log", world, ["$T/w", [logOut()]], (_r, [dir, a], calls) => readHeadLog(runner(a, calls), dir, 100));
  const asked = some(shas, 3);
  await inWorld(`made-${i}`, "all-made", world, ["$T/w", asked, [logOut()]], (_r, [dir, s, a], calls) => allMadeIn(runner(a, calls), dir, s, 100));
  await inWorld(`holds-${i}`, "holds-own", world, ["$T/p", "$T/w", sha("e"), [headOut(), shaList(), logOut()]], (_r, [p, w, b, a], calls) => leaseHoldsOnlyItsOwn(runner(a, calls), p, w, b, 100));

  const trees = () => pick<Answer>([{ stdout: "t1\nt1\n" }, { stdout: "t1\nt2\n" }, { stdout: "t1\nt2\n" }, { exitCode: 128, stdout: "t1\nt1\n" }, { stdout: "" }, { stdout: " t1 t1" }]);
  const lease = int(8) === 0 ? null : { commit: pick(shas), submodules: pick<Record<string, unknown>>([{}, { sub: pick(shas) }, { sub: pick(shas), other: pick(shas) }, { sub: 5 }]) };
  const guard = [trees(), logOut(), trees(), logOut(), trees(), logOut(), pick<Answer>([{}, { exitCode: 1 }])];
  await inWorld(`guard-${i}`, "switched", world, ["$T/p", "$T/w", lease, guard], (_r, [p, w, b, a], calls) => switchedLeaseRefusal(runner(a, calls), p, w, b ?? undefined, 100));

  const paths = Array.from({ length: pick([0, 1, 3, 4, 101, 205]) }, (_, n) => `f${n}`);
  const hashes: Answer[] = Array.from({ length: 14 }, () => {
    const n = int(5);
    return n === 0 ? { exitCode: 128 } : n === 1 ? { stdout: `${sha("a")}\n` } : { stdout: "" };
  });
  if (paths.length > 0 && paths.length < 101) for (let k = 0; k < hashes.length; k++) if (int(2) === 0) hashes[k] = { stdout: `${Array.from({ length: pick([paths.length, Math.ceil(paths.length / 2), 1]) }, () => pick([sha("a"), sha("b"), "short", ` ${sha("c")} `])).join("\n")}\n` };
  if (paths.length === 101) hashes[0] = { stdout: `${Array(100).fill(sha("a")).join("\n")}\n` };
  if (i < 60) await inWorld(`hash-${i}`, "hash-paths", world, ["$T/w", paths, hashes], async (_r, [dir, ps, a], calls) => [...(await hashLeasePaths(runner(a, calls), dir, ps, 100))].map(([k, v]) => [k, v ?? null]));

  const rawLine = () => `:${pick(["100644", "160000", "000000"])} ${pick(["100755", "160000", "000000"])} ${"1".repeat(40)} ${pick(shas)} ${pick(["M", "A", "D", "m"])}\0${pick(["a.cs", "d/é x", ""])}\0`;
  const diffs: Answer[] = [0, 1, 2].map(() => pick<Answer>([{ stdout: some([1], 3).map(rawLine).join("") }, { stdout: `junk\0p\0${rawLine()}tail` }, { exitCode: 1 }]));
  const commits = some(shas, 3).map((s) => ({ sha: s, authorName: "n", authorEmail: "e", message: "m" }));
  await inWorld(`diffs-${i}`, "commit-diffs", world, ["$T/w", commits, diffs], async (_r, [dir, c, a], calls) => [...(await readCommitDiffs(runner(a, calls), dir, c, 100))].map(([k, v]) => [k, v ?? null]));

  const seeded = ["Assets/a.cs", "Assets/b/c.cs", "sub/x.cs", "d.cs"].filter(() => int(3) !== 0);
  const taken = pick([undefined, sha("a"), sha("b")]);
  const worktree = int(3) !== 0;
  const seededScript = [headOut(), pick<Answer>([{ stdout: pick(["Assets/a.cs\0", "sub\0Assets/b\0", "", "Assets\0"]) }, { exitCode: 1 }, { reject: "diff failed" }]), headOut()];
  await inWorld(`seeded-${i}`, "seeded-revision", world, ["$T/p", "$T/w", worktree, taken ?? null, seeded, seededScript], async (_r, [p, w, wt, from, rels, a], calls) => {
    const leaseSeed = new Map(rels.map((r: string) => [r, { m: 1, s: 2, c: 3 }]));
    const sourceSeed = new Map<string, { m: number; s: number; c: number }>([["kept", { m: 1, s: 1, c: 1 }], ["d.cs", { m: 5, s: 5, c: 5 }]]);
    const head = await seededRevision(runner(a, calls), { sourceRoot: p, workspacePath: w, worktree: wt, takenFrom: from ?? undefined, leaseSeed, sourceSeed });
    return [head ?? null, [...sourceSeed].map(([k, v]) => [k, v.m, v.s, String(v.c)])];
  });
  const id = () => pick<Answer>([{ stdout: `${sha("a")}\n` }, { stdout: `${sha("a")}\n` }, { stdout: `${sha("b")}\n` }, { stdout: "a".repeat(64) }, { stdout: "nope" }, { exitCode: 1 }, { reject: "gone" }]);
  const head = pick([undefined, "", sha("c")]);
  await inWorld(`verdict-${i}`, "seed-verdict", world, ["$T/p", head ?? null, pick(["a.cs", "d/e f.cs"]), "$T/p/a.cs", [id(), id()]], (_r, [p, h, rel, target, a], calls) => seedHeadVerdict(runner(a, calls), p, h ?? undefined, rel, target));

  const subWorld: Step[] = [{ file: "$T/w/.gitmodules" }, { file: "$T/w/sub/.git" }, { file: "$T/p/sub/.git" }, ...(int(3) === 0 ? [{ file: "$T/w/Packages/Submodules/Strada.Core/.git" }, { file: "$T/p/Packages/Submodules/Strada.Core/.git" }] : [])];
  const listed: Answer = { stdout: pick(["submodule.sub.path sub\n", modulesOut.stdout!]) };
  const ok = () => pick<Answer>([{}, {}, {}, { exitCode: 1, stderr: ` ${"q".repeat(150)}😀${"z".repeat(100)}\n` }]);
  const rev = () => pick<Answer>([{ stdout: `${pick(shas)}\n` }, { stdout: `${sha("a")}\n` }, { stdout: `${sha("b")}\n` }, { stdout: "" }]);
  const steps = () => [rev(), rev(), ok(), pick<Answer>([{ stdout: `${sha("b")}\n${sha("c")}\n` }, { stdout: "" }, { exitCode: 1, stdout: sha("a") }]), ok(), { stdout: [sha("b"), sha("c")].map((s) => `${s}\0w\0${pick(["commit: x", "commit: x", "checkout: y"])}`).join("\n") }, ok(), ok()];
  const baselines = pick([undefined, {}, { sub: sha("a") }, { sub: sha("b") }, { sub: sha("a"), "Packages/Submodules/Strada.Core": sha("a") }]);
  await inWorld(`replay-${i}`, "replay-submodules", subWorld, ["$T/p", "$T/w", baselines ?? null, [listed, ...steps(), ...steps()]], (_r, [p, w, b, a], calls) => replaySubmoduleCommits(runner(a, calls), p, w, 100, b ?? undefined));
}
const tops: Step[][] = [[{ dir: "$T/r/.git" }, { dir: "$T/r/proj" }], [{ dir: "$T/r/proj/.git" }], [{ file: "$T/r/.git" }, { dir: "$T/r/proj/deep" }, { link: "$T/link", to: "$T/r/proj" }], [{ dir: "$T/r/proj" }]];
for (const [i, world] of tops.entries()) {
  for (const [j, dir] of ["$T/r/proj", "$T/r", "$T/link", "$T/none"].entries()) {
    await inWorld(`top-${i}-${j}`, "below-top", world, [dir], (_r, [d]) => isBelowRepositoryTop(d));
  }
}

// ---- the code index --------------------------------------------------------------------------------
const indexWorld: Step[] = [{ file: "$T/p/a.cs", text: "class A {}" }, { file: "$T/p/b/c.CS", text: "\ufeffé" }, { file: "$T/p/d.txt", text: "d" }, { dir: "$T/p/dir.cs" }, { file: "$T/p/e.cs", text: "e" }, { dir: "$T/lease" }, { file: "$T/lease/.strada-lease-owner.json", text: '{"projectRoot":"$T/p"}' }, { dir: "$T/other" }, { file: "$T/other/.strada-lease-owner.json", text: '{"projectRoot":"$T/p"}' }];
const changedNames = ["a.cs", "b/c.CS", "d.txt", "gone.cs", "dir.cs", "e.cs", "gone2.cs", "a.cs", "noext", "x.cs/y"];
// The original hands the index Windows' own separators.
const slashed = (file: string) => (windows ? file.replaceAll("\\", "/") : file);
const fakeIndex = (calls: unknown[], fail: string[]) => ({
  indexFile: async (file: string, content: string) => {
    calls.push(["index", file, content]);
    if (fail.some((f) => slashed(file).endsWith(f))) throw new Error(`provider down for ${file}`);
    return 1;
  },
  removeFile: async (file: string) => {
    calls.push(["remove", file]);
    if (fail.some((f) => slashed(file).endsWith(f))) throw new Error("locked");
  },
});
for (let i = 0; i < 80; i++) {
  const changed = some(changedNames, 7);
  const fail = int(3) === 0 ? [pick(changedNames)] : [];
  await inWorld(`index-${i}`, "index-changed", indexWorld, ["$T/p", changed, fail], (_r, [c, ch, f], calls) => indexChangedFiles(fakeIndex(calls, f), c, ch, LEASE_PUBLICATION));
  const result = { written: some(changedNames, 3), deleted: some(["gone.cs — a — b", "a.cs", "gone2.cs — why"], 2), conflicts: ["e.cs"], removed: ["e.cs"], failed: [], conflictsQuarantinedUnder: null, quarantined: 0 };
  const lease = pick(["$T/lease", "$T/nowhere"]);
  const target = pick(["$T/p", "$T/p", "$T/other"]);
  await inWorld(`published-${i}`, "index-published", indexWorld, [lease, target, result], async (_r, [l, t, res], calls) => {
    await indexPublishedFiles(fakeIndex(calls, []), l, t, res);
    return publishedPaths(res);
  });
  const touched = some(["a.cs", "$T/p/b/c.CS", "$T/outside.cs", "../x.cs", "gone.cs", "d.txt", "$T/p", "b/../e.cs", "e.cs", "$T/link/a.cs"], 5);
  const registered = pick(["$T/p", "$T/p/", "$T/other", "$T/link"]);
  await inWorld(`tool-${i}`, "index-run", [...indexWorld, { link: "$T/link", to: "$T/p" }], [registered, pick(["$T/p", "$T/p", "$T/link"]), touched], async (_r, [reg, run, t], calls) => {
    const off = registerCheckoutCodeIndex(reg, fakeIndex(calls, []));
    try {
      await indexRunFileChanges({ projectPath: run }, t);
    } finally {
      off();
    }
    await indexRunFileChanges({ projectPath: run }, t);
  });
}
await inWorld("index-slow", "index-slow", indexWorld, ["$T/p"], async (_r, [c], calls) => {
  let release!: () => void;
  const stuck = new Promise<void>((done) => (release = done));
  let started!: () => void;
  const begun = new Promise<void>((done) => (started = done));
  const index = { indexFile: async (file: string) => { calls.push(["start", file]); started(); await stuck; calls.push(["end", file]); return 1; }, removeFile: async () => undefined };
  const alive = setTimeout(() => undefined, 60_000);
  // The 10 ms of waiting end only once the first file is being indexed, however slow its read is.
  const timers = globalThis.setTimeout;
  globalThis.setTimeout = ((done: () => void, ms: number) => timers(() => void (ms === 10 ? begun.then(done) : done()), ms)) as never;
  try {
    await indexChangedFiles(index, c, ["a.cs", "e.cs"], RUN_FILE_TOOL, 10);
  } finally {
    globalThis.setTimeout = timers;
  }
  calls.push(["returned"]);
  release();
  const ended = () => calls.filter((call) => (call as string[])[0] === "end").length;
  for (let i = 0; i < 20 || (ended() < 2 && i < 10_000); i++) await new Promise((r) => setTimeout(r, 1));
  clearTimeout(alive);
});

// ---- change review ---------------------------------------------------------------------------------
import { createHash } from "node:crypto";
const hashOf = (text: string) => createHash("sha256").update(text).digest("hex");
const store = "$T/.strada/lease-changes";
type Change = Record<string, unknown>;
const reviewWorld = () => {
  const world: Step[] = [];
  const changes: Change[] = [];
  const count = int(5) + 1;
  for (let n = 0; n < count; n++) {
    const path = pick([`Assets/f${n}.cs`, `Assets/Gen/d${n}/f${n}.cs`, `g${n}.cs`]);
    const action = pick(["restore", "restore", "delete", "delete", "restore-deleted"]);
    const before = `before ${n}`;
    const published = `published ${n}`;
    const previous = action === "restore-deleted" ? `$T/.strada/lease-conflicts/t/deleted/${path}` : `${store}/r1/previous/${path}`;
    const change: Change = { path, action };
    if (action !== "restore-deleted" && int(8) !== 0) change["publishedHash"] = hashOf(published);
    if (int(3) === 0) change["publishedStamp"] = pick<unknown>([{ m: 1, s: 2, c: 3 }, { m: 1 }, { c: 3, s: 2, m: 1, x: 4 }, null]);
    if (action !== "delete" && int(9) !== 0) {
      change["previousPath"] = previous;
      if (int(5) !== 0) change["previousHash"] = hashOf(before);
      change["previousBytes"] = before.length;
      const stored = int(12);
      if (stored === 1) world.push({ file: previous, text: "tampered" });
      else if (stored === 2) world.push({ link: previous, to: "$T/elsewhere/x" }, { file: "$T/elsewhere/x", text: before });
      else if (stored === 3) world.push({ dir: previous });
      else if (stored !== 0) world.push({ file: previous, text: before });
    }
    if (int(15) === 0) change["unrecoverable"] = "could not be preserved";
    changes.push(change);
    const now = int(12);
    const target = `$T/${path}`;
    if (now === 0) continue;
    if (now === 1) world.push({ file: target, text: before });
    else if (now === 2) world.push({ file: target, text: "a person's edit" });
    else if (now === 3 && int(2) === 0) world.push({ dir: target });
    else if (now === 4 && int(2) === 0) world.push({ link: target, to: "$T/../outside-ws1" });
    else if (action !== "restore-deleted") world.push({ file: target, text: published });
  }
  if (int(8) === 0) world.push({ file: "$T/Assets/keep.txt", text: "k" });
  return { world, changes };
};
const history = () => pick<unknown>([undefined, undefined, { base: sha("a"), head: sha("b"), commits: [sha("b")], paths: ["g0.cs"] }, { extra: 1, base: sha("a"), head: sha("b"), commits: [], paths: [] }, { base: "main", head: sha("b"), commits: [], paths: [] }, { base: sha("a"), head: sha("b"), commits: [1], paths: [] }]);
const showPreview = (p: Awaited<ReturnType<typeof previewUndo>>) => p ?? null;
for (let i = 0; i < 300; i++) {
  const { world, changes } = reviewWorld();
  const raw: Record<string, unknown> = { version: 1, reviewId: "r1", projectRoot: "/elsewhere", createdAt: 5, changes, status: pick(["open", "kept", "bogus"]) };
  if (int(2) === 0) raw["leaseId"] = "t";
  if (int(3) === 0) raw["label"] = pick(["node 1", "é \ud800"]);
  if (int(3) === 0) raw["taskId"] = "task_1";
  if (int(6) === 0) raw["resolvedAt"] = 7;
  const h = history();
  if (h !== undefined) raw["history"] = h;
  world.push({ file: `${store}/r1/review.json`, text: JSON.stringify(raw) });
  const onBlocked = pick([undefined, "refuse", "skip", "skip"]);
  const head = () => pick<Answer>([{ stdout: `${sha("b")}\n` }, { stdout: `${sha("b")}\n` }, { stdout: `${sha("a")}\n` }, { stdout: `${sha("c")}\n` }, { exitCode: 128 }]);
  const same = head();
  const script = [same, pick<Answer>([{}, {}, { exitCode: 1, stderr: ` ${"cannot lock ".repeat(30)}\n` }]), {}, {}];
  const failing = int(40) === 0;
  if (failing) script[0] = { reject: "git vanished" };
  await inWorld(`preview-${i}`, "preview", world, ["$T", "r1", [same]], async (_r, [p, id, a], calls) => showPreview(await previewUndo(p, id, { runner: runner(a, calls) })));
  await inWorld(`undo-${i}`, "undo", world, ["$T", "r1", onBlocked ?? null, script], async (root, [p, id, blocked, a], calls) => {
    const off = registerCheckoutCodeIndex(root, fakeIndex(calls, []));
    try {
      return await applyUndo(p, id, { runner: runner(a, calls), ...(blocked ? { onBlocked: blocked } : {}) });
    } finally {
      off();
    }
  }, true);
}
// A refused HEAD move whose message is clipped in the middle of a character.
{
  const moved = { version: 1, reviewId: "r1", createdAt: 1, changes: [], status: "open", history: { base: sha("a"), head: sha("b"), commits: [sha("b")], paths: [] } };
  const script: Answer[] = [{ stdout: sha("b") }, { exitCode: 1, stderr: `${"x".repeat(199)}\u{1F600}tail` }];
  await inWorld("undo-cut-reason", "undo", [{ file: `${store}/r1/review.json`, text: JSON.stringify(moved) }], ["$T", "r1", null, script], async (root, [p, id, , a], calls) => {
    const off = registerCheckoutCodeIndex(root, fakeIndex(calls, []));
    try {
      return await applyUndo(p, id, { runner: runner(a, calls) });
    } finally {
      off();
    }
  }, true);
}
// Records that are not quite records.
const good = { version: 1, reviewId: "r1", createdAt: 1, changes: [], status: "open" };
const odd: string[] = [
  "{", "null", "[]", "7", JSON.stringify({ ...good, version: 2 }), JSON.stringify({ ...good, reviewId: 4 }), JSON.stringify({ ...good, changes: {} }),
  JSON.stringify({ ...good, createdAt: "x", leaseId: 5, label: 6 }), JSON.stringify({ ...good, reviewId: "../up", history: { base: sha("a"), head: sha("b"), commits: [], paths: [] }, changes: [{ path: "a", action: "restore", previousPath: "$T/x" }] }),
  JSON.stringify({ ...good, changes: [null, 4, "x", [], { path: 1, action: "delete" }, { path: "a", action: "move" }, { path: "", action: "delete" }, { path: "/etc/x", action: "delete" }, { path: "C:x", action: "delete" }, { path: "a/../b", action: "delete" }, { path: "a\\..\\b", action: "delete" }, { path: ".", action: "delete" }, { path: "ok", action: "restore", previousPath: "relative" }, { path: "ok2", action: "restore", previousPath: "$T/.strada/lease-changes/r2/previous/ok2" }, { path: "ok3", action: "restore", previousPath: "$T/.strada/lease-changes/r1/previous" }, { path: "ok4", action: "restore-deleted", previousPath: "$T/.strada/lease-conflicts/a/../../lease-conflicts/b", previousHash: 3, previousBytes: "4", publishedHash: null }] }),
];
for (const [i, text] of odd.entries()) {
  await inWorld(`record-${i}`, "read-record", [{ file: `${store}/r1/review.json`, text }], ["$T", "r1"], async (_r, [p, id], calls) => {
    const read = readChangeReview(p, id) ?? null;
    let previewed: unknown;
    try {
      previewed = (await previewUndo(p, id, { runner: runner([{ stdout: sha("b") }], calls) })) ?? null;
    } catch (error) {
      previewed = (error as Error).message;
    }
    return [read, previewed, keepChanges(p, id) ?? null];
  }, true);
}
await inWorld("undo-none", "undo", [{ dir: "$T" }], ["$T", "nope", null, []], async (_r, [p, id, , a], calls) => applyUndo(p, id, { runner: runner(a, calls) }), true);
await inWorld("undo-bad-id", "undo", [{ dir: "$T" }], ["$T", "../x", null, []], async (_r, [p, id, , a], calls) => applyUndo(p, id, { runner: runner(a, calls) }), true);
await inWorld("undo-locked", "undo-locked", [{ file: `${store}/r1/review.json`, text: JSON.stringify(good) }], ["$T"], async (_r, [p]) => {
  const held = await acquireProjectWriteLock(p);
  try {
    return await applyUndo(p, "r1", { lockTimeoutMs: 0 });
  } finally {
    held.release();
  }
});

// Recording, listing, keeping, pruning, decisions.
for (let i = 0; i < 80; i++) {
  const world: Step[] = [];
  const existing = some([1], int(2) === 0 ? 4 : 26).map((_, n) => ({ id: `r${n}`, at: pick([1, 5, 5, 9, n]) }));
  for (const e of existing) world.push({ file: `${store}/${e.id}/review.json`, text: JSON.stringify({ version: 1, reviewId: e.id, createdAt: e.at, changes: [], status: "open" }) });
  if (int(3) === 0) world.push({ file: `${store}/not-a-dir`, text: "x" }, { dir: `${store}/.hidden` }, { dir: `${store}/empty` });
  if (int(12) === 0) world.push({ file: `${store}/new`, text: "in the way" });
  const changes = int(3) === 0 ? [] : [{ path: "a.cs", action: "restore", publishedHash: "h", publishedStamp: { m: 1.5, s: 2, c: 3 }, previousPath: "$T/x", previousBytes: 4, previousHash: "p" }, { path: "b.cs", action: "delete" }].slice(0, 1 + int(2));
  const input = { projectRoot: pick(["$T", "$T/", "$T/sub/.."]), reviewId: pick(["new", "new", "r0", "bad id"]), leaseId: "l", ...(int(2) === 0 ? { label: "é", taskId: "t" } : {}), changes, ...(int(3) === 0 ? { history: { base: "b", head: "h", commits: int(2) === 0 ? [] : ["c"], paths: [] } } : {}) };
  await inWorld(`record-new-${i}`, "record", world, [input], (_r, [inp]) => {
    // The order of a `restore` as the lease commit writes it.
    const made = recordChangeReview(inp);
    return [made ?? null, listChangeReviews(inp.projectRoot).map((r) => r.reviewId)];
  }, true);
  const keep = int(4) * 3;
  await inWorld(`manage-${i}`, "manage", world, ["$T", pick(["r0", "r1", "missing", "bad id"]), keep, int(2) === 0], async (_r, [p, id, k, exclusive]) => {
    const kept = exclusive ? await keepChangesExclusive(p, id) : keepChanges(p, id);
    const pruned = pruneChangeReviews(p, k);
    let discarded: unknown = null;
    try {
      discardChangeReview(p, id);
    } catch (error) {
      discarded = (error as Error).message;
    }
    return [kept ?? null, pruned, discarded, listChangeReviews(p).map((r) => r.reviewId)];
  }, true);
  const outcome = { version: 1, reviewId: pick(["r0", "new"]), at: NOW, decisions: some([{ path: "a", decision: "keep" }, { path: "b", decision: "undo" }], 3), ...(int(2) === 0 ? { onBlocked: pick(["skip", "refuse"]) } : {}), ...(int(3) === 0 ? {} : { response: pick<unknown>([null, 1, "x", { b: [1, { a: null }], a: "é" }]) }) };
  await inWorld(`decision-${i}`, "decision", world, [outcome], (root, [o]) => {
    writeDecisionOutcome(root, o);
    return readDecisionOutcome(root, o.reviewId) ?? null;
  }, true);
}
for (const [i, text] of ['{"version":1,"reviewId":"r","decisions":[null,{"path":1,"decision":"keep"},{"path":"a","decision":"x"},{"path":"a","decision":"undo","more":1}],"onBlocked":"no","at":"z"}', '{"version":1,"reviewId":"r","decisions":{}}', '{"version":1,"decisions":[]}', "null", '{"version":2}'].entries()) {
  await inWorld(`decision-odd-${i}`, "decision-read", [{ file: `${store}/r/decision.json`, text }], ["r"], (root, [id]) => readDecisionOutcome(root, id) ?? null);
}

// ---- file systems in the way -----------------------------------------------------------------------
const inTheWay: Step[] = [{ file: "$T/f", text: "f" }, { link: "$T/loop", to: "$T/loop" }, { link: "$T/dang", to: "$T/none" }, { link: "$T/dang2", to: "$T/none/x" }, { file: "$T/real.cs", text: "published" }, { link: "$T/in", to: "$T/real.cs" }, { link: "$T/outlink", to: "/usr" }];
const plainNames = ["a.cs", "Assets/b.cs", "\u00e9/\u{1d6fc} x.cs", "a\\b.cs", "Assets/deep/er/x.cs"];
const oddNames = ["n\0l.cs", "n\0d/x.cs", `${"n".repeat(300)}.cs`, "f/x", "f/x/y", "f", "loop", "loop/x", "dang", "in", "outlink/x", ".strada/lease-changes/r1/staging", "dir/", "cafe\u0301"];
const storeInTheWay = (): Step[] => pick<Step[]>([[], [], [{ file: `${store}/r1/undone`, text: "file" }], [{ file: `${store}/r1/staging`, text: "file" }], [{ dir: `${store}/r1/undone/a.cs` }], [{ dir: `${store}/r1/staging/other` }], [{ link: `${store}/r1/staging`, to: "$T/none/x" }]]);
for (let i = 0; i < 200; i++) {
  const world: Step[] = [...inTheWay];
  const changes: Change[] = [];
  for (let n = 0; n < 1 + int(4); n++) {
    const path = int(6) === 0 && changes.length > 0 ? (pick(changes)["path"] as string) : pick([...plainNames, ...oddNames]);
    const action = pick(["restore", "delete", "restore-deleted", "restore-deleted"]);
    const change: Change = { path, action, publishedHash: hashOf(pick(["published", "published", "before"])) };
    if (int(9) !== 0) change["previousPath"] = pick([`${store}/r1/previous/p${n}`, `$T/.strada/lease-conflicts/t/p${n}`, `${store}/r1/previous/dir`, `${store}/r1/previous/n\0l`, `${store}/r1/previous/p${n}/`]);
    if (int(2) === 0) change["previousHash"] = hashOf("before");
    world.push({ file: `${store}/r1/previous/p${n}`, text: "before" }, { file: `$T/.strada/lease-conflicts/t/p${n}`, text: "before" });
    if (plainNames.includes(path) && action !== "restore-deleted" && !changes.some((c) => c["path"] === path)) world.push(int(4) === 0 ? { link: `$T/${path}`, to: pick(["$T/real.cs", "$T/f", "$T/dang2"]) } : { file: `$T/${path}`, text: "published" });
    changes.push(change);
  }
  const raw = { version: 1, reviewId: pick(["r1", "r1", "r1", "r2"]), createdAt: 5, changes, status: "open" };
  world.push({ dir: `${store}/r1/previous/dir` }, { file: `${store}/r1/review.json`, text: JSON.stringify(raw) }, ...storeInTheWay());
  if (int(6) === 0) world.push(pick<Step>([{ dir: `${store}/r2/review.json/x` }, { file: `${store}/r2`, text: "file" }, { link: `${store}/r2`, to: `${store}/r2` }]));
  await inWorld(`odd-undo-${i}`, "undo", world, ["$T", "r1", pick(["refuse", "skip", "skip"]), []], async (root, [p, id, onBlocked, a], calls) => {
    const off = registerCheckoutCodeIndex(root, fakeIndex(calls, []));
    try {
      return await applyUndo(p, id, { runner: runner(a, calls), onBlocked });
    } finally {
      off();
    }
  }, true);
}
for (const [i, step] of [{ file: "$T/.strada/lease-changes", text: "f" }, { link: "$T/.strada/lease-changes", to: "$T/.strada/lease-changes" }, { link: "$T/.strada/lease-changes", to: "$T/none" }, { file: `${store}/r0`, text: "f" }].entries()) {
  await inWorld(`odd-discard-${i}`, "manage", [step], ["$T", "r0", 0, false], (_r, [p, id, k]) => {
    const kept = keepChanges(p, id);
    const pruned = pruneChangeReviews(p, k);
    let discarded: unknown = null;
    try {
      discardChangeReview(p, id);
    } catch (error) {
      discarded = (error as Error).message;
    }
    return [kept ?? null, pruned, discarded, listChangeReviews(p).map((r) => r.reviewId)];
  }, true);
}
for (const [i, name] of ["n\0l.cs", "loop.cs", "a.cs"].entries()) {
  await inWorld(`odd-index-${i}`, "index-changed", [{ link: "$T/loop.cs", to: "$T/loop.cs" }, { dir: "$T/a.cs" }], ["$T", [name], []], (_r, [c, ch, f], calls) => indexChangedFiles(fakeIndex(calls, f), c, ch, LEASE_PUBLICATION));
}
await inWorld("odd-top", "below-top", [{ dir: "$T" }], ["$T/a\0b"], (_r, [d]) => isBelowRepositoryTop(d));
// Two hundred units end inside a character of two.
await inWorld("odd-cut", "preserve", [{ file: "$T/w/.git" }], ["$T/p", "$T/w", null, [], [{ stdout: sha("a") }, { stdout: "n\0e\0m" }, { exitCode: 1, stderr: `${"x".repeat(199)}\u{1f600}` }]], (_r, [p, w, base, done, a], calls) => preserveLeaseCommits(runner(a, calls), p, w, 500, base ?? undefined, new Set(done)));

// ---- git at the root ------------------------------------------------------------------------------
const g = (words: string): Step => ({ git: `r ${words}`.split(" ") });
const commit = (subject: string): Step[] => [g("add -A"), g(`commit -q -m ${subject}`)];
const start: Step[] = [{ dir: "$T/r" }, g("init -q -b main"), g("config user.name w"), g("config user.email w@x"), g("config commit.gpgsign false"), g("config core.hooksPath .git/hooks"), { file: "$T/r/a.txt", text: "one\n" }, { file: "$T/r/sub/é 𝛼.txt", text: "x" }, ...commit("first")];
const delivered: Step[] = [...start, g("checkout -q -b milestone/m1"), { file: "$T/r/b.txt", text: "b" }, ...commit("m1"), g("checkout -q main")];
const clash: Step[] = [...start, g("checkout -q -b feature/x"), { file: "$T/r/a.txt", text: "theirs\n" }, ...commit("theirs"), g("checkout -q main"), { file: "$T/r/a.txt", text: "ours\n" }, ...commit("ours")];
const branches: Step[] = [...delivered, ...["feature/é", "features/x", "milestone", "x/milestone/m", "feature/a/b"].map((b) => g(`branch ${b}`)), g("tag milestone/tag")];
const waiting = (marker: string): Step[] => [...delivered, { file: `$T/r/.git/${marker}`, text: "x" }];
const rootGit: Array<[string, Step[], string, string, string[]]> = [
  ["run", start, "run", "$T/r", ["rev-parse", "--show-prefix"]], ["run-exit", start, "run", "$T/r", ["cat-file", "-p", "none"]],
  ["run-silent", [...start, { file: "$T/r/a.txt", text: "two" }], "run", "$T/r", ["diff", "--quiet"]], ["run-nowhere", start, "run", "$T/none é", ["status"]], ["run-nul", start, "run", "$T/r", ["log", "a\0b"]],
  ["run-large", start, "run", "$T/r", ["log", `--format=${"%<(9999)%s".repeat(120)}`]],
  ["branches", branches, "branches", "$T/r", []], ["branches-below", branches, "branches", "$T/r/sub", []], ["branches-none", [{ dir: "$T/r" }], "branches", "$T/r", []],
  ["changed", [...delivered, g("mv a.txt moved.txt"), { file: "$T/r/sub/n\nl.txt", text: "n" }, ...commit("moved")], "changed", "$T/r", ["milestone/m1", "main"]], ["changed-sub", [...start, { file: "$T/r/sub/é 𝛼.txt", text: "y" }, { file: "$T/r/a.txt", text: "y" }, ...commit("second")], "changed", "$T/r/sub", ["HEAD~1", "HEAD"]], ["changed-same", start, "changed", "$T/r", ["HEAD", "HEAD"]], ["changed-bad", start, "changed", "$T/r", ["nope", "HEAD"]],
  ["merge", delivered, "merge", "$T/r", ["milestone/m1"]], ["merge-again", [...delivered, g("merge -q --no-ff milestone/m1 -m in")], "merge", "$T/r", ["milestone/m1"]], ["merge-none", delivered, "merge", "$T/r", ["milestone/é"]], ["merge-clash", clash, "merge", "$T/r", ["feature/x"]], ["merge-below", clash, "merge", "$T/r/sub", ["feature/x"]],
  ["merge-hook", [...delivered, { file: "$T/r/.git/hooks/commit-msg", text: "#!/bin/sh\necho no >&2\nexit 1\n" }, { mode: "$T/r/.git/hooks/commit-msg" }], "merge", "$T/r", ["milestone/m1"]], ["merge-person", [...clash, g("merge -q feature/x")], "merge", "$T/r", ["feature/x"]],
  ...["MERGE_HEAD", "rebase-merge", "rebase-apply", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG"].map((marker): [string, Step[], string, string, string[]] => [`merge-${marker}`, waiting(marker), "merge", "$T/r", ["milestone/m1"]]),
  ["merge-two", [...waiting("REVERT_HEAD"), { dir: "$T/r/.git/rebase-apply" }], "merge", "$T/r", ["milestone/m1"]],
  ["merge-worktree", [...delivered, g("worktree add -q ../wt -b other"), { file: "$T/r/.git/worktrees/wt/CHERRY_PICK_HEAD", text: "x" }], "merge", "$T/wt", ["milestone/m1"]], ["merge-worktree-free", [...delivered, g("worktree add -q ../wt -b other"), { file: "$T/r/.git/CHERRY_PICK_HEAD", text: "x" }], "merge", "$T/wt", ["milestone/m1"]], ["merge-nowhere", [{ dir: "$T/r" }], "merge", "$T/r", ["milestone/m1"]],
];
for (const [name, world, call, root, args] of rootGit) {
  // Windows refuses a newline in a file's name: this world cannot be made there (`only_unix` of
  // `tests/replay.rs`).
  if (windows && name === "changed") continue;
  await inWorld(`root-git-${name}`, "root-git", world, [call, root, args], async (T, [c, r, a]) => {
    let done: unknown;
    try {
      done = c === "run" ? await gitAtRoot(r, a) : c === "branches" ? await listIntegrationBranches(r) : c === "changed" ? await filesChangedBetween(r, a[0], a[1]) : (await mergeDeliveredBranch(r, a[0])) ?? null;
    } catch (error) {
      done = { code: (error as { code?: unknown }).code ?? null, message: (error as Error).message };
    }
    return [done, git(T, ["r", "status", "--porcelain"]), git(T, ["r", "log", "--topo-order", "--format=%s"])];
  });
}

// ---- the editor queue ------------------------------------------------------------------------------
{
  const calls: unknown[] = [];
  takeLog();
  const gate: Array<() => void> = [];
  const hold = (tag: string, fail = false) =>
    withUnityEditorLock(`unity_${tag}`, async () => {
      calls.push(`enter ${tag}`);
      await new Promise<void>((done) => gate.push(done));
      calls.push(`leave ${tag}`);
      if (fail) throw new Error(`${tag} crashed`);
      return tag;
    }, (w) => calls.push(`waited ${tag} behind ${w.behind}`)).then((v) => calls.push(`got ${v}`), (e) => calls.push(`err ${(e as Error).message}`));
  const step = async () => {
    for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0));
  };
  const a = hold("a", true);
  const b = hold("b");
  await step();
  const c = hold("c");
  await step();
  gate.shift()!();
  await step();
  const d = hold("d");
  gate.shift()!();
  await step();
  gate.shift()!();
  await step();
  gate.shift()!();
  await Promise.all([a, b, c, d]);
  const e = hold("e");
  await step();
  gate.shift()!();
  await e;
  record.case("editor-queue", "editor-queue", [], () => calls);
}

record.write();
try {
  rmSync(logRoot, { recursive: true, force: true });
} catch (error) {
  // Windows keeps the folder of a log file that is still open; it lies in the throwaway home.
  if (!windows) throw error;
}
