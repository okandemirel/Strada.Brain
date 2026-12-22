// common/runtime-paths.ts over invented environments and a small invented tree. `$T` stands for
// the tree's own folder, which differs from run to run.
import { mkdirSync, mkdtempSync, realpathSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import {
  initializeRuntimeEnvironment,
  resolveDotenvPath,
  resolveInstallRoot,
  resolveLaunchCwd,
  resolveRuntimePaths,
  resolveStradaHome,
} from "../../../src/common/runtime-paths.js";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-log runtime paths");
const T = realpathSync(mkdtempSync(join(tmpdir(), "sb-log-tree-")));
const at = (s: any): any =>
  typeof s === "string" ? s.replaceAll("$T", T) : Array.isArray(s) ? s.map(at) : s && typeof s === "object" ? Object.fromEntries(Object.entries(s).map(([k, v]) => [k, at(v)])) : s;
const back = (s: any): any =>
  typeof s === "string" ? s.replaceAll(T, "$T") : Array.isArray(s) ? s.map(back) : s && typeof s === "object" ? Object.fromEntries(Object.entries(s).map(([k, v]) => [k, back(v)])) : s;

// The tree: [path, content]; a null content is a folder.
const tree: Array<[string, string | null]> = [
  ["pkg/package.json", '{"name":"strada-brain"}'],
  ["pkg/dist/core/stages", null],
  ["pkg/.git", null],
  ["pkg/dist/inner/package.json", '{"name":"other"}'],
  ["bad/package.json", "{not json"],
  ["bad/deep/er", null],
  ["bom/package.json", '\ufeff{"name":"strada-brain"}'],
  ["bom/a/b", null],
  ["nul/package.json", "null"],
  ["nul/a/b", null],
  ["str/package.json", '"strada-brain"'],
  ["str/a/b", null],
  ["num/package.json", '{"name":["strada-brain"]}'],
  ["num/a/b", null],
  ["plain/a/b/c", null],
  ["gitfile/.git", "gitdir: elsewhere"],
  ["a-file", "x"],
  // Where the process stands while paths are resolved.
  ["process/cwd", null],
];
for (const [path, content] of tree) {
  if (content === null) mkdirSync(join(T, path), { recursive: true });
  else {
    mkdirSync(join(T, path, ".."), { recursive: true });
    writeFileSync(join(T, path), content);
  }
}

const add = (name: string, op: string, input: unknown[], call: (...args: any[]) => unknown) =>
  record.case(name, op, input, () => back(call(...at(input))));
record.case("the tree", "tree", [tree], () => null);
process.chdir(join(T, "process/cwd"));

for (const dir of ["pkg", "pkg/dist", "pkg/dist/core/stages", "pkg/dist/inner", "bad/deep/er", "bom/a/b", "nul/a/b", "str/a/b", "num/a/b", "plain/a/b/c", "nowhere/x/y"]) {
  add(`install root from ${dir}`, "installRoot", [`$T/${dir}`], (d: string) => resolveInstallRoot(pathToFileURL(join(d, "module.js")).href));
}

const envs: Array<Record<string, string>> = [
  {},
  { STRADA_SOURCE_CHECKOUT: "true" },
  { STRADA_SOURCE_CHECKOUT: " YeS " },
  { STRADA_SOURCE_CHECKOUT: "1" },
  { STRADA_SOURCE_CHECKOUT: "false" },
  { STRADA_SOURCE_CHECKOUT: "\u00a0No\ufeff" },
  { STRADA_SOURCE_CHECKOUT: "0" },
  { STRADA_SOURCE_CHECKOUT: "maybe" },
  { STRADA_SOURCE_CHECKOUT: "" },
  { STRADA_HOME: "portable-strada-home" },
  { STRADA_HOME: "  /srv/home/../h/  " },
  { STRADA_HOME: "../up//./x/" },
  { STRADA_HOME: "   " },
  { STRADA_HOME: "rel", STRADA_LAUNCH_CWD: "  /launch/dir " },
  { STRADA_HOME: "rel", STRADA_LAUNCH_CWD: "" },
  { STRADA_HOME: "~x" },
  { LOCALAPPDATA: "C:\\Users\\tester\\AppData\\Local" },
  { LOCALAPPDATA: "" },
  { STRADA_INSTALL_ROOT: "$T/pkg" },
  { STRADA_INSTALL_ROOT: "$T/plain", STRADA_SOURCE_CHECKOUT: "true" },
  { STRADA_INSTALL_ROOT: "" },
];
const installs = [undefined, "$T/pkg", "$T/plain", "$T/gitfile", "/opt/strada-brain", "relative/root"];
const platforms = ["darwin", "linux", "win32"] as const;
let n = 0;
for (const env of envs) {
  for (const installRoot of installs) {
    n += 1;
    const platform = platforms[n % platforms.length]!;
    const options = { env, homeDir: n % 5 === 0 ? "C:\\Users\\tester" : "/Users/tester", cwd: n % 4 === 0 ? undefined : "/Users/tester/projects", platform, installRoot, moduleUrl: undefined as string | undefined };
    if (installRoot === undefined) options.moduleUrl = pathToFileURL(join(T, "pkg/dist/core/module.js")).href;
    // `cwd: undefined` takes the launch cwd, or the process's.
    add(`paths ${n} ${JSON.stringify(env)} ${installRoot}`, "paths", [{ ...options, moduleUrl: undefined, moduleDir: options.moduleUrl ? "$T/pkg/dist/core" : null, cwd: options.cwd ?? null, installRoot: installRoot ?? null }], () => {
      const real = at(options);
      if (real.installRoot === undefined) delete real.installRoot;
      if (real.cwd === undefined) delete real.cwd;
      // The tree's URL holds the real folder.
      if (options.moduleUrl) real.moduleUrl = options.moduleUrl;
      else delete real.moduleUrl;
      return [resolveRuntimePaths(real), resolveDotenvPath(real)];
    });
    add(`home ${n}`, "stradaHome", [env, options.homeDir, "/w/d", platform], (e, h, c, p) => resolveStradaHome(e, h, c, p));
    add(`launch cwd ${n}`, "launchCwd", [env, "/fallback"], (e, h) => resolveLaunchCwd(e, h));
  }
}

// Initialising moves the process. [name, installRoot, sourceCheckout, STRADA_HOME, start]
const inits: Array<[string, string, boolean, string | null, string]> = [
  ["a checkout is entered", "$T/pkg", true, null, "$T/plain"],
  ["a checkout already entered", "$T/pkg", true, null, "$T/pkg"],
  ["a packaged home is made", "/opt/strada-brain", false, "$T/made/deeper/home", "$T/plain"],
  ["a missing checkout", "$T/gone", true, null, "$T/plain"],
  ["a home that is a file", "/opt/strada-brain", false, "$T/a-file", "$T/plain"],
  ["a home under a file", "/opt/strada-brain", false, "$T/a-file/home", "$T/plain"],
  ["a checkout that is a file", "$T/a-file", true, null, "$T/plain"],
];
for (const [name, installRoot, sourceCheckout, home, start] of inits) {
  add(name, "initialize", [installRoot, sourceCheckout, home, start], (root, source, h, from) => {
    const back_ = process.cwd();
    process.chdir(from);
    try {
      const paths = initializeRuntimeEnvironment({ installRoot: root, sourceCheckout: source, env: h ? { STRADA_HOME: h } : {}, homeDir: "/Users/tester" });
      return [paths, process.cwd()];
    } catch (error: any) {
      // Kept as a value so that the tree's folder is written as `$T`.
      return { error: error.message };
    } finally {
      process.chdir(back_);
    }
  });
}
// Folders that cannot be made: the links are [path, target], `$T` in neither.
const links: Array<[string, string]> = [
  ["loop", "loop"],
  ["dangling", "nowhere"],
  ["to-file", "a-file"],
  ["to-dir", "plain"],
  ["ping", "pong"],
  ["pong", "ping"],
];
for (const [path, target] of links) symlinkSync(target, join(T, path));
record.case("the links", "links", [links], () => null);
const long = "n".repeat(300);
const homes = [
  "loop", "loop/a", "loop/a/b", "ping/x", "dangling", "dangling/a", "dangling/a/b", "to-file", "to-file/a", "to-dir", "to-dir/made",
  long, `${long}/a`, `a-file/a/b`, "made/x/../y", "made2/trailing/", "nowhere2//double", "bom/a/b/..",
];
for (const [i, home] of homes.entries()) {
  add(`a home at ${i}`, "initialize", ["/opt/strada-brain", false, `$T/${home}`, "$T/plain"], (root, source, h, from) => {
    const back_ = process.cwd();
    process.chdir(from);
    try {
      const paths = initializeRuntimeEnvironment({ installRoot: root, sourceCheckout: source, env: { STRADA_HOME: h }, homeDir: "/Users/tester" });
      return [paths, process.cwd()];
    } catch (error: any) {
      return { error: error.message };
    } finally {
      process.chdir(back_);
    }
  });
}
record.write();
