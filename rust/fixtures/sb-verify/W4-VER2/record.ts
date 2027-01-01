// Records the original of this unit at its public surface. Worlds are built step by step, `$T` stands
// for the world's folder, and file times are given as an age against the guard's birth. SB_SEED draws
// held-out inputs.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  extractFilePaths, generatorWrittenFiles, isVerificationToolName, looksLikeWriteTool, runsVerificationCheck, stallClassOf,
} from "../../../../src/agents/autonomy/constants.js";
import { expandExecutedToolCalls, parseBatchResults } from "../../../../src/agents/autonomy/executed-tools.js";
import { selectNodeTools } from "../../../../src/agents/autonomy/node-tool-offer.js";
import {
  getLatestGlobalBuildState, looksLikeTestFile, SelfVerification, shellVerification, toolReportsVerdict,
  verificationIsConclusive, verifierOutputVerdict,
} from "../../../../src/agents/autonomy/self-verification.js";
import {
  countSceneRenderersImpl, isTestSourcePath, StradaConformanceGuard,
} from "../../../../src/agents/autonomy/strada-conformance.js";
import { inertKind, measureProjectChecks, notEnteredAs } from "../../../../src/agents/autonomy/verifier-pipeline-project-checks.js";
import { notDeliveredReport } from "../../../../src/agents/not-delivered-report.js";
import { inJson, maskDir, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-verify/W4-VER2");
const seed = Number(process.env.SB_SEED ?? 4202);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const soup = (words: readonly string[], most: number, join_ = " ") => some(words, most).join(join_);
const chance = (p: number) => rand() < p;

// ---- shell and verifier texts ----------------------------------------------------------------------
const commandWords = [
  "npm", "test", "run", "build", "dotnet", "tsc", "cargo", "make", "pytest", "jest", "vitest", "go", "vet", "python3", "-m", "unittest",
  "yarn", "pnpm", "exec", "npx", "A=1", "true", "false", ":", "echo", "cat", "tail", "-5", "cp", "mv", "sed", "-i", "-n", "perl", "rm",
  "touch", "Test.cs", "Assets/X.cs", "a.csproj", "file.txt", "&&", "||", ";", "|", "|&", "&", "\n", "(", ")", "{", "}", ">", "2>&1",
  "'", "\"", "$(", "`", "#", "lint", "check", "compile", "verify", "test:unit", "./gradlew", "manage.py", "xunit", "PATH=/x", "é",
];
for (let i = 0; i < 400; i++) {
  const command = soup(commandWords, 8);
  record.case(`shell-${i}`, "shell", [command], () => shellVerification(command));
}
const lines = [
  "Exit code: 0 | Duration: 5ms", "Exit code: 1", "Exit code: 127 | Duration: 1ms", "--- stdout ---", "--- stderr ---", "$ npm test",
  "Failed!  - Failed:     1, Passed:     2", "Passed!  - Failed:     0, Passed:     7", "Test Run Failed.", "  Tests  2 failed | 3 passed",
  "Tests:       1 failed, 3 passed", "== 2 passed, 1 failed in 0.12s ==", "3 of 10 tests failed", "PlayMode verification FAILED",
  "Build succeeded", "0 errors", "10 errors", "No errors", "build failed", "2 Error(s)", "{}", "[]", "\"status\": \"unknown\"", "status=running",
  "\"verified\": false", "\"source\": \"unavailable\"", "compileIssueCount: 3", "\"success\": false", "isCompiling: true", "compilation in progress",
  "compiling ...", "Usage: x [options]", "description: does things", "Result: NOT MEASURED", "unityExit=0", "unityExit=1",
  "No test matches the given testcase filter", "No test is available in x.dll", "No test files found, exiting with code 0", "  Tests  3 skipped (3)",
  "      Passed: 4", "  Tests  5 passed (5)", "\"result\": \"Passed\"", "\"result\": \"Failed\"", "\"result\": \"Skipped\"", "\"passed\": 3",
  "\"passed\": 0", "\"failed\": 2", "\"failed\": 0", "Unity bridge unavailable: x", "The previous 'unity_x' call (started 1s ago) has not returned yet",
  "Error in unity_x (elapsed=5ms): StradaMCP tool 'unity_x' timed out after 5ms", "Invalid argument for 'x': input did not match expected schema",
  "projectPath /x is outside this run's project", "{\"status\": \"timeout\"}", "PlayMode tests never ran\nthis is not a test problem",
  "Error: failed to execute command", "⚠ Command timed out", "Assets/A.cs(1,1): error CS0103: nope", "x CompilerError: boom",
  "foo(3,4): error something", "Compilation successful", "Compile succeeded", "passed", "succeeded", "success", "", " ", "😀😀😀😀", "[Answered by the Unity Editor on another copy of the project: x]",
];
const tools = [
  "shell_exec", "dotnet_build", "dotnet_test", "unity_verify_change", "unity_compile_status", "unity_console_read", "unity_console_analyze",
  "unity_test_run", "unity_test_results", "unity_test_rerun_failed", "unity_playmode_verify", "unity_playthrough", "unity_build_settings",
  "csharp_symbol_search", "file_write", "file_edit", "file_read", "file_delete", "file_delete_directory", "file_rename", "strada_create_module",
  "strada_create_service", "batch_execute", "my_smoke_check", "unity_compile_wait", "file_create", "unity_scene_build", "unity_generate_sprite",
];
const body = () => soup(lines, 5, pick(["\n", " ", "\r\n"]));
for (let i = 0; i < 300; i++) {
  const text = body();
  const tool = pick(tools);
  const isError = chance(0.5);
  const [shell, needsVerdict] = [chance(0.5), chance(0.5)];
  record.case(`conclusive2-${i}`, "conclusive2", [text, shell, needsVerdict], () => verificationIsConclusive(text, { shell, needsVerdict }));
  record.case(`verdict-${i}`, "outputVerdict", [tool, isError, text], () => verifierOutputVerdict(tool, isError, text));
  const metadata = pick([undefined, { timedOut: true }, { exitCode: 127 }, { exitCode: 1 }, {}]);
  const input = pick([undefined, {}, { command: soup(commandWords, 5) }, { command: 7 }]);
  const result = pick([undefined, { isError, content: pick([text, undefined, 5, ["a", null]]), metadata }]);
  record.case(`reports-${i}`, "reports", [tool, input ?? null, result ?? null], () => toolReportsVerdict(tool, input, result));
}
const pathWords = ["Assets", "Packages", "Tests", "test", "tests", "Latest", "LedgerTests", "a", "Modules", "Foo", "Test", "Plugins", "spec", "/", "\\", ".", "cs", "ts", "asmdef", "Editor", "x.test.ts", "-"];
for (let i = 0; i < 200; i++) {
  const path = soup(pathWords, 7, "");
  record.case(`testfile-${i}`, "testFile", [path], () => [looksLikeTestFile(path), isTestSourcePath(path), inertKind(path)]);
}

// ---- constants and executed tools --------------------------------------------------------------------
const anyValue = () => pick<unknown>(["a.cs", "", "b/c.txt", 5, 1.5e21, null, true, ["x", null, ["y"]], { a: 1 }, "Assets/q.csproj", "x.sln", ".cs", "noext"]);
for (let i = 0; i < 120; i++) {
  const input: Record<string, unknown> = {};
  for (const key of ["path", "file", "name", "old_path", "new_path"]) if (chance(0.35)) input[key] = anyValue();
  record.case(`paths-${i}`, "paths", [input], () => extractFilePaths(input));
  const output = soup(["wrote", "A.cs,", "'B.cs'.", "C.csproj:", "(D.props)", "e.txt", "f.targets...", "`g.sln`", ";", "\n", "x.cs:12", "Assets/Modules/M/S.cs"], 6);
  const metadata = pick([undefined, {}, { createdFiles: ["z.cs", 4, "z.cs", ["n.cs"], "m.md"] }, { filesAffected: ["k.cs"], createdFiles: [] }, { createdFiles: "no" }]);
  const isError = chance(0.3);
  record.case(`generated-${i}`, "generated", [output, isError, metadata ?? null], () => generatorWrittenFiles({ output, isError }, metadata));
}
const names = [...tools, "lint", "x_build", "prebuilt", "Test_it", "run-test", "my_writer", "read_thing", "unity_import_asset_package", "compile"];
for (const [i, name] of names.entries()) {
  for (const readOnly of [undefined, true, false]) {
    record.case(`stall-${i}-${readOnly}`, "stall", [name, readOnly ?? null], () => [isVerificationToolName(name), runsVerificationCheck(name), stallClassOf(name, { readOnly })]);
  }
}
for (let i = 0; i < 80; i++) {
  const name = pick(["read", "do_write", "Exec", "shell_x", "frob", "addition", "x_add", "BASH", "gitcommit"]);
  const props: Record<string, unknown> = {};
  for (const key of some(["path", "PATH", "file_path", "filePath", "target", "content", "Text", "data", "diff", "other"], 3)) props[key] = {};
  const schema = pick<unknown>([{ properties: props }, {}, undefined]);
  record.case(`write-${i}`, "writeTool", [name, schema ?? null], () => looksLikeWriteTool(name, schema === undefined ? undefined : { inputSchema: schema }));
}
const operation = () => pick<unknown>([
  { tool: pick(tools), input: { path: "a.cs", command: soup(commandWords, 4) } }, { tool: pick(tools) }, { tool: pick(tools), input: [1] },
  { input: {} }, "text", null, [], { tool: 4 },
]);
const outcome = () => pick<unknown>([
  { tool: "t", success: true, content: body() }, { success: false, error: body() }, { success: "true", content: 3 }, {}, 4, null, { tool: 9, success: true },
]);
const batchContent = () => pick<string>([JSON.stringify({ results: some([1], 4).map(outcome) }), "", "  ", "{", "null", "[1]", "{\"results\":{}}", body()]);
for (let i = 0; i < 150; i++) {
  const tool = pick(["batch_execute", "batch_execute", pick(tools)]);
  const input = pick<Record<string, unknown>>([{ operations: some([1], 4).map(operation) }, { operations: "x" }, {}]);
  const content = batchContent();
  const metadata = pick<Record<string, unknown> | undefined>([undefined, undefined, { batchOutcomes: parseBatchResults(content) ?? [] }, { batchOutcomes: [{ tool: "a", success: true, output: body() }] }]);
  const isError = pick([undefined, true, false]);
  record.case(`batch-results-${i}`, "batchResults", [content], () => parseBatchResults(content));
  record.case(`expand-${i}`, "expand", [tool, input, content, isError ?? null, metadata ?? null], () =>
    expandExecutedToolCalls(tool, input, { toolCallId: "t", content, isError, metadata }));
}
for (let i = 0; i < 100; i++) {
  const all = ["file_read", "unity_generate_sprite", "unity_generate_mesh", "unity_generate_audio", "unity_playmode_verify", "unity_navmesh_bake", "asset_store_search", "a_b", "a_b_c", "a_b_d", "shell_exec", "git_push", "x"];
  const offered = some(all, 8);
  const text = soup([...all, "unity_playmode_verify_x", "path/x", "é", "_", "## Scope of this node", ".", "1a_b"], 8, pick([" ", "", "/", ", "]));
  record.case(`offer-${i}`, "offer", [text, offered], () => selectNodeTools(text, offered.map((name) => ({ name }))));
}

// ---- self-verification sequences ---------------------------------------------------------------------
const realNow = Date.now;
Date.now = () => 1_800_000_000_000;
const trackedFile = () => pick(["Assets/Scripts/A.cs", "Assets/Tests/ATests.cs", "B.cs", "x.md", "Assets/Folder", "Packages/p", "src/x.test.ts", "a.csproj", "tests/y.py"]);
const toolInput = (tool: string): Record<string, unknown> =>
  tool === "shell_exec" ? { command: chance(0.5) ? soup(commandWords, 7) : pick(["npm test", "dotnet build", "dotnet test | tail -5", "true || dotnet build", "sed -i s/a/b/ Assets/X.cs", "echo hi > Y.cs", "mv A.cs B.cs", "cat X.cs", "A=1 rm Z.cs", "dotnet test", "npm test || true"]) }
  : tool === "batch_execute" ? { operations: some([1], 3).map(operation) }
  : tool === "file_rename" ? { old_path: trackedFile(), new_path: trackedFile() }
  : chance(0.8) ? { path: trackedFile() } : {};
const trackStep = () => {
  const tool = pick(tools);
  const content = tool === "batch_execute" ? batchContent() : chance(0.1) ? `x${"😀".repeat(100)}` : body();
  const metadata = pick<Record<string, unknown> | undefined>([undefined, undefined, undefined, { exitCode: 0 }, { exitCode: 2 }, { exitCode: "1" }, { exitCode: " 0 " }, { timedOut: true }, { createdFiles: ["Assets/Gen.cs"] }]);
  return ["track", tool, toolInput(tool), content, chance(0.35), metadata ?? null];
};
const worker = () => ({
  status: pick(["completed", "completed", "failed", "blocked"]),
  finalSummary: "s", visibleResponse: "v", provider: "p", catalogVersion: "c", assignmentVersion: 1,
  touchedFiles: some(["Assets/W.cs", "notes.md", "w.csproj"], 3), toolTrace: [],
  verificationResults: some([{ name: "n", status: "issues", summary: "s" }, { name: "n", status: "clean", summary: "s" }], 2),
  reviewFindings: some([{ source: "simplify", severity: "error", message: "m" }, { source: "simplify", severity: "info", message: "m" }], 1),
  artifacts: [],
});
for (let i = 0; i < 350; i++) {
  const steps: unknown[] = [];
  const length = 1 + int(14);
  for (let s = 0; s < length; s++) {
    const kind = int(12);
    steps.push(kind < 7 ? trackStep() : kind === 7 ? ["ingest", worker()] : kind < 11 ? ["prompt"] : ["state"]);
  }
  steps.push(["prompt"], ["state"], ["global"]);
  record.case(`verify-${i}`, "verify", [steps], () => runVerify(steps as never));
}
// The unity-console cap, the build-gate cap and the test-run cap.
{
  const console_ = (n: number) => ["track", "unity_console_read", {}, `A.cs(1,${n}): error CS0103: nope`, false, null];
  const long = [...Array.from({ length: 12 }, (_, n) => console_(n)), ["prompt"], ["state"]];
  record.case("cap-console", "verify", [long], () => runVerify(long as never));
  const build = [["track", "file_write", { path: "A.cs" }, "ok", false, null], ...Array.from({ length: 12 }, () => ["prompt"]), ["state"]];
  record.case("cap-build", "verify", [build], () => runVerify(build as never));
  const tests = [["track", "file_write", { path: "Tests/ATests.cs" }, "ok", false, null], ...Array.from({ length: 4 }, () => [["track", "dotnet_test", {}, "Failed!  - Failed: 1", true, null], ["prompt"], ["state"]]).flat()];
  record.case("cap-tests", "verify", [tests], () => runVerify(tests as never));
}
function runVerify(steps: unknown[][]): unknown[] {
  const verifier = new SelfVerification();
  const out: unknown[] = [];
  try {
    for (const [op, a, b, c, d, e] of steps as [string, never, never, never, never, never][]) {
      if (op === "track") {
        verifier.track(a, b, { toolCallId: "t", content: c, isError: d, metadata: e ?? undefined });
        out.push([verifier.needsVerification(), verifier.getCleanVerdictCount(), verifier.hasUnresolvedUnityErrors(), verifier.buildGateExhausted()]);
      } else if (op === "ingest") verifier.ingestWorkerResult(a);
      else if (op === "prompt") out.push(verifier.getPrompt());
      else if (op === "state") {
        const s = verifier.getState();
        out.push({ ...s, pendingFiles: [...s.pendingFiles], touchedFiles: [...s.touchedFiles], lastVerificationAt: s.lastVerificationAt !== null });
      } else {
        const g = getLatestGlobalBuildState();
        out.push({ ...g, pendingFiles: [...g.pendingFiles] });
      }
    }
  } finally {
    verifier.dispose();
  }
  return out;
}
// Publications past the bound: the oldest of equal times is the first one in.
{
  const many = Array.from({ length: 70 }, () => new SelfVerification());
  many.forEach((v, n) => v.track("file_write", { path: `F${n}.cs` }, { toolCallId: "t", content: "ok", isError: false }));
  many.forEach((v, n) => v.track("dotnet_build", {}, { toolCallId: "t", content: n % 33 === 5 ? "build failed" : "Build succeeded", isError: false }));
  const view = () => { const g = getLatestGlobalBuildState(); return { ...g, pendingFiles: [...g.pendingFiles] }; };
  const seen: unknown[] = [view()];
  for (const v of many) { v.dispose(); seen.push(view()); }
  record.case("board", "board", [], () => seen);
}

Date.now = realNow;

// ---- project checks ----------------------------------------------------------------------------------
const root = () => realpathSync(mkdtempSync(join(tmpdir(), "w4ver2-")));
type Entry = [string, string, string?]; // kind, path, content or target
function build(dir: string, entries: Entry[]): void {
  for (const [kind, path, content] of entries) {
    const full = join(dir, path);
    try {
      mkdirSync(dirname(full), { recursive: true });
      if (kind === "dir") mkdirSync(full, { recursive: true });
      else if (kind === "link") symlinkSync(content!, full);
      else writeFileSync(full, content ?? "");
    } catch {
      // A path that is already something else.
    }
  }
}
const manifests = [
  "package.json", "Makefile", "GNUmakefile", "pyproject.toml", "setup.py", "go.mod", "ProjectSettings/ProjectVersion.txt", "tsconfig.json",
  "a.sln", "b.csproj", "test_x.py", "x_test.go", "a.spec.js", "conftest.py", "Taskfile.yml",
];
const inert = ["README.md", "notes.txt", "a.PNG", "LICENSE", ".gitignore", "test_plan.txt", "requirements.txt", "docs/a.md", "requirements/base.txt", "CMakeLists.txt", "deep/er/n.md", "main.js", "run.sh", ".git/config", ".strada/vault/x.db", ".strada-lease-owner.json", "sub/.strada/y", "tests/z.md", "spec/a.md", "img/i.webp", "a.md.bak"];
const contents = [
  "", "{}", "{", "null", "[]", "{\"scripts\":{\"test\":\"jest\",\"lint:x\":\"echo \\\"Error: no test specified\\\"\",\"builder\":\"x\",\"build\":7}}",
  "{\"scripts\":[\"a\"],\"devDependencies\":{\"jest\":\"1\",\"left-pad\":\"1\"},\"dependencies\":{\"vite\":\"1\"}}", "test: a\nbuild := 1\ncheck :\n\tfoo\nall-test:\nlint-x:\n",
];
for (let i = 0; i < 200; i++) {
  const entries: Entry[] = [];
  for (const name of some(inert, 7)) entries.push(["file", name]);
  if (chance(0.5)) entries.push(["file", pick(["", "app/", "a/b/", ".git/"]) + pick(manifests), pick(contents)]);
  if (chance(0.12)) entries.push(["link", pick(["ln", "a/ln"]), pick(["..", ".", "/nonexistent-target"])]);
  if (chance(0.1)) entries.push(["dir", pick(["test", "Makefile", "x/tests", "1/2/3/4/5/6/7/8/9/10/11/12/13"])]);
  const limits = chance(0.15) ? { entries: 1 + int(8), depth: int(3) } : undefined;
  const writes = some(["app.js", "a.md", "x/y.py", "README.md"], 3);
  record.case(`checks-${i}`, "checks", [entries, limits ?? null, writes], () => {
    const dir = root();
    try {
      build(dir, entries);
      const found = measureProjectChecks(dir, limits, undefined, writes);
      return found === null ? null : JSON.parse(maskDir(JSON.stringify(found), dir));
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
for (const [i, path] of [".git", "a/.strada", "x/.strada-lease-seed.json", ".svn", "q"].entries()) {
  record.case(`not-entered-${i}`, "notEntered", [path], () => notEnteredAs(path));
}

// ---- the guard ---------------------------------------------------------------------------------------
const G = (n: number) => String(n).repeat(32).slice(0, 32);
const scene = (extra: string) => `%YAML 1.1\n--- !u!1 &1\nGameObject:\n${extra}`;
const csFiles = [
  "public class QuarryModuleConfig : ModuleConfig { }", "using Strada.Core;\npublic class StoneService : IStoneService { }", "public class StoneService { }",
  "public class Prefabs : ScriptableObject { [SerializeField] private GameObject _rock; [SerializeField] GameObject[] _many; }",
  "public class Prefabs : ScriptableObject { // [SerializeField] private GameObject _rock;\n }", "public class Hud : MonoBehaviour { }",
  "public class Spawner : EntityView { Camera cam; }", "[TestFixture] public class T { [Test] public void A() { } }", "// [Test]\nclass T {}",
  "[Timeout(1000), Test] void A() {}", "public class EventBus { public void Publish<T>(T e) { } }\npublic class Logger { public void Log(string s) { } }",
  "class X {}\n".repeat(230), "class IceBlock {} class Bomb {}", "enum Kind { RopeBridge }",
];
const asmNames = ["Game.Quarry", "Game.Quarry.Tests", "Game.Quarry.Editor.Tests", "Game.Domain", "Game.Domain.Tests", " ", "Survey"];
const meta = (n: number) => `fileFormatVersion: 2\nguid: ${G(n)}\n`;
const gdds = [
  "# GDD\n\n| Level | Unlocks |\n|---|---|\n| 1 | Ice Block |\n| 2 | Bomb, Rope Bridge |\n| 3 | Spring Pad |\n",
  "# GDD\nnothing scheduled", "| Wave | New element |\n|---|---|\n| 4 | Portal |\n| 5 | Laser Gate |\n| 6 | A |\n| 7 | B1 |\n| 8 | C2 |\n| 9 | Wind |\n| 10 | Fog |\n| 11 | Cannon |\n| 12 | Magnet |\n| 13 | Ghost |\n",
];
const moduleRoots = ["Assets/Modules/Quarry", "Assets/Modules/Harbor", "Assets/Plugins/Vendor/Modules/V"];
type Frames = "none" | "old" | "same" | "varied" | "few" | "device";
function frames(kind: Frames): Step[] {
  const out: Step[] = [];
  if (kind === "old" || chance(0.2)) out.push(["write", "Recordings/old/a.png", "old-a", -100_000], ["write", "Recordings/old.png", "old-b", -100_000], ["age", "Recordings/old", -100_000]);
  if (kind === "same") for (let n = 0; n < 4; n++) out.push(["write", `Recordings/run/f${n}.png`, "same", 5_000 + n]);
  if (kind === "varied") for (let n = 0; n < 3; n++) out.push(["write", `Recordings/run/f${n}.png`, `frame-${n}`, 5_000 + n]);
  if (kind === "few") for (let n = 0; n < 9; n++) out.push(["write", `Recordings/f${n}.png`, `frame-${n < 8 ? 0 : 1}`, 5_000 + n]);
  if (kind === "device") out.push(["write", "Recordings/device-install/a.png", "screen", 5_000]);
  return out;
}
type Step = unknown[];
function worldSteps(): Step[] {
  const steps: Step[] = [];
  const roots = chance(0.2) ? moduleRoots : [pick(moduleRoots)];
  for (const module of roots) {
    if (chance(0.7)) steps.push(["write", `${module}/Scripts/QuarryModuleConfig.cs`, csFiles[0]]);
    for (const n of some([1, 2, 3, 4], 3)) steps.push(["write", `${module}/Scripts/${pick(["Stone", "Prefabs", "Hud", "IceBlock", "Legacy"])}${n}.cs`, pick(csFiles)]);
    if (chance(0.5)) steps.push(["write", `${module}/Scripts/Prefabs.cs`, csFiles[3]], ["write", `${module}/Scripts/Prefabs.cs.meta`, meta(1)]);
    if (chance(0.7)) steps.push(["write", `${module}/${pick(asmNames).trim() || "Q"}.asmdef`, chance(0.85) ? JSON.stringify({ name: pick(asmNames) }) : "{"]);
    if (chance(0.4)) steps.push(["write", `${module}/Tests/Runtime/${pick(asmNames).trim() || "R"}.asmdef`, JSON.stringify({ name: pick(asmNames) })]);
    if (chance(0.3)) steps.push(["write", `${module}/Tests/Runtime/T.cs`, pick(csFiles)]);
    if (chance(0.15)) steps.push(["write", `${module}/Tests/Runtime/Inner/I.asmdef`, "{}"], ["write", `${module}/Tests/Runtime/Inner/I.cs`, csFiles[7]]);
    if (chance(0.2)) steps.push(["write", `${module}/Data/Cfg.asset`, `guid: ${pick([G(1), G(2), "0000000000000000f000000000000000", G(7)])}\nguid: ${G(8)}`]);
  }
  if (chance(0.4)) steps.push(["write", "Assets/Data/Bound.asset", `m_Script: {guid: ${G(pick([1, 2]))}}`], ["write", "Assets/Data/Bound.asset.meta", meta(2)]);
  if (chance(0.3)) steps.push(["write", "Packages/manifest.json", pick(['{"dependencies":{"com.x":"1.0.0"}}', '{"dependencies":{"a":"file:../a"}}', "null", "{"])]);
  if (chance(0.2)) steps.push(["write", "Library/PackageCache/x/P.cs.meta", meta(7)]);
  if (chance(0.5)) steps.push(["write", "Assets/Scenes/Main.unity", scene(pick(["Camera:\n--- !u!20 &2\n", "", "--- !u!212 &3\n--- !u!23 &4\n", "MonoBehaviour:\n  _gameConfig: {fileID: 0}\n"]))]);
  if (chance(0.25)) steps.push(["write", "Assets/Scripts/Game.cs", pick(csFiles)]);
  if (chance(0.35)) steps.push(["write", pick(["docs/GDD.md", "docs/design/game.md"]), pick(gdds)]);
  if (chance(0.3)) {
    const name = pick(["ice_block", "Bomb", "steamjet"]);
    steps.push(["write", `Assets/Art/${name}.png`, "png"], ["write", `Assets/Art/${name}.png.meta`, meta(3)]);
    if (chance(0.5)) steps.push(["write", `Assets/Prefabs/${pick(["SpringPad", "Thing", "IceBlock"])}.prefab`, `m_Sprite: {guid: ${G(3)}}`]);
  }
  steps.push(...frames(pick(["none", "old", "same", "varied", "few", "device", "none", "same"])));
  if (chance(0.25)) steps.push(
    ["write", "Assets/Scripts/Noisy.cs", `class Noisy { void A() { ${"Debug.Log(1); ".repeat(pick([9, 12]))}${"public event System.Action E; ".repeat(pick([0, 5]))} } }`],
    ["track", "file_write", { path: "Assets/Scripts/Noisy.cs" }, false, "ok", null],
  );
  return steps;
}
function guardTracks(): Step[] {
  const module = pick(moduleRoots);
  const out: Step[] = [];
  const count = 1 + int(5);
  for (let n = 0; n < count; n++) {
    const kind = int(9);
    if (kind === 0) out.push(["track", "file_write", { path: `${module}/Scripts/Stone1.cs`, content: pick(csFiles) }, chance(0.1), "ok", null]);
    else if (kind === 1) out.push(["track", "file_write", { path: pick(["$T/Assets/Scripts/Game.cs", "Assets/Scripts/Game.cs", `$T/${module}/Scripts/Legacy2.cs`, "Core/A.cs"]) }, false, "ok", null]);
    else if (kind === 2) out.push(["track", pick(["strada_create_module", "strada_create_service"]), { path: pick([module, "Assets/Modules/New"]) }, chance(0.2), `Created ${module}/Scripts/New.cs, Assets/Modules/New/NewModuleConfig.cs.`, pick([null, { createdFiles: [`${module}/Scripts/Made.cs`] }])]);
    else if (kind === 3) out.push(["track", pick(["unity_playmode_verify", "unity_playthrough", "unity_my_assets_cloud"]), {}, chance(0.3), "done", null]);
    else if (kind === 4) out.push(["track", "file_write", { path: pick(["Assets/Art/hero.PNG", "Assets/Art/x.fbx", "Assets/Scenes/L.unity", "Assets/M.mat", "art/a.png", "Assets/a.mp3", "Assets/Art/b.png", "Assets/Art/c.png", "Assets/Art/d.png", "Assets/Art/e.png", "Assets/Art/f.png"]) }, false, "ok", null]);
    else if (kind === 5) out.push(["track", pick(["file_read", "grep_search", "shell_exec", "vault_search"]), { path: pick(["/core/Runtime/A.cs", "Assets/x.cs", "Strada.Core/x"]) }, chance(0.2), pick(["", "--- [1] Packages/Submodules/strada.core/A.cs:1-4 (vault=x)", "--- [1] Assets/a.cs:1-4 (vault=x)\nusing Strada.Core;"]), null]);
    else if (kind === 6) out.push(["track", "batch_execute", { operations: [{ tool: "file_write", input: { path: `${module}/Scripts/Stone2.cs` } }, { tool: "unity_playmode_verify", input: {} }] }, false, JSON.stringify({ results: [{ success: chance(0.8), content: "ok" }, { success: true, content: "ran" }] }), null]);
    else if (kind === 7) out.push(["track", "file_rename", { old_path: `${module}/Scripts/Stone1.cs`, new_path: "Assets/Scripts/Moved.cs" }, false, "ok", null]);
    else out.push(["track", "strada_scaffold_feature", {}, false, "nothing named", null]);
  }
  return out;
}
const dep = (core: boolean) => core ? { coreInstalled: true, corePath: "/core", modulesInstalled: false, modulesPath: null, mcpInstalled: false, mcpPath: null, warnings: [] } : pick([null, { coreInstalled: false, corePath: null, modulesInstalled: false, modulesPath: null, mcpInstalled: true, mcpPath: "/Mcp", warnings: [] }]);
async function runGuard(deps: unknown, options: Record<string, unknown>, steps: Step[]): Promise<unknown[]> {
  const dir = root();
  const born = Date.now();
  const opts: Record<string, unknown> = { ...options };
  if (opts.projectPath === true) opts.projectPath = dir;
  else delete opts.projectPath;
  const guard = new StradaConformanceGuard((deps ?? undefined) as never, opts as never);
  const out: unknown[] = [];
  let last: unknown = null;
  const mask = (v: unknown): unknown => v === undefined ? null : JSON.parse(maskDir(JSON.stringify(v), dir));
  const run = async (step: Step) => {
    const [op, a, b, c, d, e] = step as [string, never, never, never, never, never];
    if (op === "write") { build(dir, [["file", a, b]]); const at = new Date(born + ((c as number | undefined) ?? 0)); try { utimesSync(join(dir, a), at, at); } catch { /* not a file */ } }
    else if (op === "age") { const at = new Date(born + (b as number)); try { utimesSync(join(dir, a), at, at); } catch { /* gone */ } }
    else if (op === "rm") rmSync(join(dir, a), { recursive: true, force: true });
    else if (op === "track") guard.trackToolCall(a, JSON.parse(JSON.stringify(b).split("$T").join(inJson(dir))), c, d, (e ?? undefined) as never);
    else if (op === "prompt") { const p = mask(guard.getPrompt()); out.push(p !== null && p === last ? "=" : p); last = p; }
    else if (op === "unmet") out.push(mask(guard.unmetDeliveryConditions()));
    else if (op === "review") out.push(guard.needsConformanceReview());
    else if (op === "report") out.push(mask(notDeliveredReport(guard, a)));
    else if (op === "prepare") await guard.prepare();
    else if (op === "census") out.push(countSceneRenderersImpl(dir));
  };
  try {
    for (const step of steps) {
      try {
        await run(step);
      } catch (error) {
        out.push({ threw: maskDir(String((error as Error).message), dir) });
      }
    }
    return out;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
const only = 300;
for (let i = 0; i < only; i++) {
  const deps = dep(chance(0.85));
  const options: Record<string, unknown> = { projectPath: chance(0.95) };
  if (chance(0.05)) options.enabled = false;
  if (chance(0.15)) options.frameworkPathsOnly = false;
  if (chance(0.12)) options.designDoc = pick([{ text: gdds[0] }, { text: gdds[2], path: "docs/own.md" }, {}]);
  const steps: Step[] = [...worldSteps(), ...guardTracks()];
  if (chance(0.3)) steps.push(["prepare"]);
  const asks = 2 + int(22);
  for (let n = 0; n < asks; n++) {
    steps.push(["prompt"]);
    if (chance(0.7)) steps.push(chance(0.8) ? ["track", "file_read", { path: "x" }, false, "", null] : pick(guardTracks()));
    if (chance(0.06)) steps.push(["write", "Assets/Scenes/Late.unity", scene("Camera:\n")]);
    if (chance(0.04)) steps.push(["prepare"]);
  }
  steps.push(["unmet"], ["review"], ["report", "  All done. \n"], ["census"]);
  await record.caseAsync(`world-${i}`, "guard", [deps, options, steps], () => runGuard(deps, options, steps));
}

// Assembled projects, so the later gates are reached.
for (let i = 0; i < 60; i++) {
  const steps: Step[] = [
    ["write", "Assets/Scenes/Main.unity", scene(`${chance(0.8) ? "--- !u!20 &2\nCamera:\n" : ""}MonoBehaviour:\n  _gameConfig: {fileID: ${chance(0.85) ? 11 : 0}}\n`)],
    ["write", "Assets/Scripts/Hud.cs", chance(0.8) ? csFiles[5] : csFiles[2]],
    ["track", "file_write", { path: "Assets/Scripts/Hud.cs" }, false, "ok", null],
  ];
  if (chance(0.3)) steps.push(["write", "Assets/Prefabs/P.prefab", "p"]);
  if (chance(0.3)) steps.push(["write", "Assets/Scripts/StoneService.cs", pick([csFiles[1], csFiles[2]])], ["track", "file_edit", { path: "Assets/Scripts/StoneService.cs" }, false, "ok", null]);
  if (chance(0.3)) steps.push(["write", "Assets/Scripts/Noisy.cs", `class Noisy { void A() { ${"Debug.Log(1); ".repeat(11)} } }`], ["track", "file_write", { path: "Assets/Scripts/Noisy.cs" }, false, "ok", null]);
  if (chance(0.3)) steps.push(["write", "Assets/Scripts/Kit.prefab", "p"]);
  if (chance(0.5)) steps.push(["write", "docs/GDD.md", pick(gdds)]);
  if (chance(0.3)) steps.push(["prepare"]);
  const asks = 2 + int(18);
  for (let n = 0; n < asks; n++) {
    steps.push(["prompt"], ["track", "file_read", { path: "x" }, false, "", null]);
    if (chance(0.12)) steps.push(["track", "unity_playmode_verify", {}, false, "ran", null], ...frames(pick(["same", "varied", "few", "none"])));
    if (chance(0.05)) steps.push(["track", "unity_my_assets_cloud", {}, false, "", null]);
  }
  steps.push(["unmet"], ["report", "Done"], ["census"]);
  const deps = dep(chance(0.9));
  const options = { projectPath: true };
  await record.caseAsync(`wired-${i}`, "guard", [deps, options, steps], () => runGuard(deps, options, steps));
}

record.write();
