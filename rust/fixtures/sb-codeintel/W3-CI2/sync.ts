// Records the `sync` command of the original: what it prints and whether it exits with 1.
import { spawnSync } from "node:child_process";
if (process.env.UV_THREADPOOL_SIZE !== "1") {
  const again = spawnSync(process.execPath, [...process.execArgv, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, UV_THREADPOOL_SIZE: "1" } });
  process.exit(again.status ?? 1);
}
import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runSyncCommand } from "../../../../src/intelligence/strada-api-sync.js";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { disk, fakeGit, write } from "./fake.js";

const record = recorder("sb-codeintel/W3-CI2/sync");
fakeGit();
process.env.LOG_LEVEL = "error";
// The loader's own warning is not the command's output.
process.noDeprecation = true;
const start = process.cwd();

const cls = (name: string, base = "SystemBase") => `namespace Strada.Core.ECS { public class ${name} : ${base} {} public interface IComponent {} }\n`;
const core = (dir: string) => ({ [`${dir}/package.json`]: '{"version":"1.0.0"}', [`${dir}/Runtime/A.cs`]: cls("Alpha"), [`${dir}/.githash`]: "aaaaaaaaaaaaaaaaaaaa\n" });
const modules = (dir: string) => ({ [`${dir}/M.cs`]: cls("Mod", "ModuleConfig") });
const mcp = (dir: string) => ({ [`${dir}/src/tools/t.ts`]: 'export class T {}\nconst d = { name: "t", description: "d" };' });
const repos = { ...core("repos/Strada.Core"), ...modules("repos/Strada.Modules"), ...mcp("repos/Strada.MCP") };
const siblings = { ...core("Strada.Core"), ...modules("Strada.Modules"), ...mcp("Strada.MCP"), "work/x": "" };
const DAY = 86_400_000;

type World = { name: string; files: Record<string, string>; env?: Record<string, string>; steps: unknown[][] };
const run = (o: Record<string, unknown>) => ["run", { corePath: "", dryRun: false, apply: false, ...o }];

const worlds: World[] = [
  { name: "legacy", files: { ...core("core"), plain: "x", "empty/x": "" }, steps: [
    run({ corePath: "$T/core" }), run({ corePath: "$T/core", json: true }), run({ corePath: "$T/core", apply: true }), run({ corePath: "$T/core", apply: true, dryRun: true }),
    run({ corePath: "$T/core", maxDriftScore: 1000 }), run({ corePath: "$T/core", maxDriftScore: 0 }), run({ corePath: "$T/core", failOnWarnings: true }),
    run({ corePath: "$T/plain" }), run({ corePath: "$T/absent" }), run({ corePath: "$T/empty" }), run({ corePath: "$T/empty", json: true }), run({ corePath: "../core" })] },
  { name: "one package", files: siblings, steps: [
    run({ packageFilter: "core" }), run({ packageFilter: "modules", json: true }), run({ packageFilter: "mcp", maxDriftScore: 0 }),
    run({ packageFilter: "nothing" }), run({ packageFilter: "" , syncAll: true }), run({ syncAll: true, failOnWarnings: true, maxDriftScore: 100 })] },
  { name: "no paths", files: { "work/x": "" }, steps: [run({ packageFilter: "modules" }), run({ syncAll: true }), run({ packageFilter: "core", corePath: "$T/absent" })] },
  { name: "paths from the environment", files: { ...core("here/core"), ...modules("here/modules"), "work/x": "" }, env: { STRADA_CORE_PATH: "$T/here/core", STRADA_MODULES_PATH: "$T/here/modules", STRADA_MCP_PATH: "$T/here/none" }, steps: [run({ syncAll: true }), run({ packageFilter: "mcp" })] },
  { name: "core from the option", files: { ...core("given"), "work/x": "" }, steps: [run({ packageFilter: "core", corePath: "$T/given" })] },
  { name: "a source that does not read", files: { "Strada.Core": "->nowhere", "Strada.Modules": "x", "work/x": "" }, env: { STRADA_MCP_PATH: "$T/work/x" }, steps: [run({ syncAll: true })] },
  { name: "git fallback", files: { ...repos, "work/x": "" }, steps: [
    run({ syncAll: true, gitFallback: true }), run({ syncAll: true, gitFallback: true }),
    ["age", "home/framework-cache/core", 2 * DAY], run({ packageFilter: "core", gitFallback: true }),
    ["age", "home/framework-cache/modules", 2 * DAY], ["remove", "repos/Strada.Modules"], run({ packageFilter: "modules", gitFallback: true }),
    ["remove", "home/framework-cache/mcp/.githash"], ["remove", "repos/Strada.MCP"], run({ packageFilter: "mcp", gitFallback: true }), ["list", "home/framework-cache"]] },
  { name: "offline", files: { "work/x": "" }, steps: [run({ syncAll: true, gitFallback: true }), run({ packageFilter: "core", gitFallback: true }), ["list", "home/framework-cache"]] },
];

async function world(w: World): Promise<unknown[]> {
  const root = mkdtempSync(join(tmpdir(), "w-"));
  const real = realpathSync(root);
  const at = (p: string) => p.replaceAll("$T", real);
  write(real, w.files);
  mkdirSync(join(real, "work"), { recursive: true });
  process.env.FAKE_GIT_REPOS = join(real, "repos");
  process.env.STRADA_HOME = join(real, "home");
  process.env.HOME = join(real, "user");
  for (const k of ["STRADA_CORE_PATH", "STRADA_MODULES_PATH", "STRADA_MCP_PATH"]) delete process.env[k];
  for (const [k, v] of Object.entries(w.env ?? {})) process.env[k] = at(v);
  process.chdir(join(real, "work"));
  const mask = (s: string) => s.replaceAll(real, "$T").replace(/\.clone-\d+-\d+/g, ".clone-N").replace(/"validatedAt": "[^"]*"/g, '"validatedAt": "$NOW"');
  const seen: unknown[] = [];
  const { log, error } = console;
  for (const [op, ...a] of w.steps as [string, ...any[]][]) {
    if (disk(real, op, a)) continue;
    if (op === "list") {
      seen.push(existsSync(join(real, a[0])) ? readdirSync(join(real, a[0])).sort() : null);
      continue;
    }
    const lines: [string, string][] = [];
    console.log = (...args: unknown[]) => void lines.push(["log", mask(args.join(" "))]);
    console.error = (...args: unknown[]) => void lines.push(["error", mask(args.join(" "))]);
    let thrown: string | null = null;
    try {
      const options = { ...a[0], corePath: at(a[0].corePath) };
      await runSyncCommand(options);
    } catch (e) {
      thrown = mask((e as Error).message);
    }
    console.log = log;
    console.error = error;
    seen.push({ lines, thrown, failed: process.exitCode === 1 });
    process.exitCode = 0;
  }
  process.chdir(start);
  rmSync(root, { recursive: true, force: true });
  return seen;
}

for (const w of (globalThis as any).checkWorlds ?? worlds) {
  await record.caseAsync(w.name, "world", { files: w.files, env: w.env ?? {}, steps: w.steps }, () => world(w));
}
record.write();
