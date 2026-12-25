// Records `scripts/source-launcher.mjs`: its exports called on small worlds built in a throwaway
// folder, and the launcher run as a command. SB_SEED draws other inputs (for held-out checks).
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import os from "node:os";
import path from "node:path";
import tty from "node:tty";
import { pathToFileURL } from "node:url";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const seed = process.env["SB_SEED"];
const record = recorder("sb-launcher");
// record-system.ts: only the cases whose answer holds the system's own words.
const SYSTEM = (globalThis as any).SB_SYSTEM === true;
const pure: Pick<typeof record, "case"> = SYSTEM ? { case: () => {} } : record;
const next = random(Number(seed ?? 2026));
const pick = <T>(list: readonly T[]): T => list[Math.floor(next() * list.length)]!;
const some = <T>(max: number, make: () => T): T[] => Array.from({ length: Math.floor(next() * max) }, make);
const chance = (p: number) => next() < p;
const repository = process.cwd();
const script = path.join(repository, "scripts", "source-launcher.mjs");
const original = await import(pathToFileURL(script).href);

// ----- what touches nothing -----

const bits = ["C:\\Tools", "c:\\tools\\", "C:/Tools/", "D:\\A B", "", " ", "  C:\\Tools  ", "C:\\TOOLS\\\\", "İ:\\Ş", "i̇:\\ş", "\u00a0x", "\ufeff", "%PATH%", "x/", "x"];
const winPath = () => some(5, () => pick(bits)).join(pick([";", ";", ";;", " ; "]));
for (let i = 0; i < 200; i++) {
  const existing = i === 0 ? null : winPath();
  const dir = pick(bits);
  pure.case(`merge-${i}`, "merge", [existing, dir], () => original.mergeWindowsUserPath(existing ?? undefined, dir));
  pure.case(`remove-${i}`, "remove", [existing, dir], () => original.removeWindowsUserPath(existing ?? undefined, dir));
}

const words = ["start", "cli", "setup", "doctor", "update", "version-info", "kill", "stop", "restart", "status", "--help", "-h", "--version", "-V", "--web", "--terminal", "--channel", "web", "", "preset", "install-command", "Start", "--web=1"];
for (let i = 0; i < 500; i++) {
  const args = i === 0 ? [] : some(5, () => pick(words));
  pure.case(`prepared-${i}`, "prepared", [args], () => [original.shouldRunFromSource(args), original.requiresPreparedSourceCheckout(args)]);
}

const flags = [null, "", " ", "true", "TRUE", " yes ", "1", "false", "False", " FALSE\t", "0", "no", "NO", "off", "maybe", "\u00a0no\u00a0", "\uFEFFfalse", "yeſ", "tRuE\u2028"];
const homes = ["/h", "/h/", "rel", "", "/a/../b", "C:\\Users\\x"];
const configured = [null, "", "  ", "/abs//x/", "rel/dir", "../up", " /spaced ", "~", ".", "/a/b/.."];
for (let i = 0; i < 500; i++) {
  const env: Record<string, string> = { STRADA_LAUNCH_CWD: pick(["/launch", "/launch/x ", "relative", "/l//y/"]) };
  const flag = i < flags.length ? flags[i]! : pick(flags);
  if (flag !== null) env["STRADA_SOURCE_CHECKOUT"] = flag;
  const home = pick(configured);
  if (home !== null) env["STRADA_HOME"] = home;
  if (chance(0.3)) env["LOCALAPPDATA"] = pick(["", "/local", "C:\\L"]);
  const options = {
    platform: pick(["win32", "linux", "darwin"]),
    env,
    homeDir: pick(homes.filter(Boolean)),
    rootDir: pick(["/no-such-install", "/no/such/root/"]),
    cwd: chance(0.3) ? pick(["/given", "given/rel", ""]) : undefined,
    sourceCheckout: chance(0.15) ? chance(0.5) : undefined,
  };
  const given = JSON.parse(JSON.stringify(options));
  pure.case(`roots-${i}`, "roots", [given], () => {
    const roots = original.resolveRuntimeRoots(given);
    // A relative folder is resolved against the folder the process stands in.
    const here = (s: string) => s.split(repository).join("$CWD");
    return [roots.installRoot, roots.sourceCheckout, here(roots.configRoot), original.sourceCheckoutFlagForChild(env)];
  });
}

const nodes = ["C:\\Program Files\\nodejs\\node.exe", "node", "", "C:\\n\\node.exe", "\\\\srv\\share\\node.exe", "D:node.exe", "/usr/bin/node", "c:/x/y/../node.exe", "C:\\A \"B\"\\node.exe"];
for (let i = 0; i < 300; i++) {
  const env: Record<string, string> = {};
  if (chance(0.7)) env["STRADA_NODE_PATH"] = pick(nodes);
  const execPath = pick(nodes.filter(Boolean));
  const platform = pick(["win32", "win32", "win32", "linux", "darwin"]);
  const rate = pick([0, 0.3, 0.6, 1]);
  const answers = Array.from({ length: 8 }, () => chance(rate));
  const args = some(3, () => pick(["install", "--version", "a b", ""]));
  pure.case(`npm-${i}`, "npm", [platform, env, execPath, answers, args], () => {
    const asked: string[] = [];
    const [command, full, options] = original.buildNpmSpawn(args, { cwd: "/repo" }, {
      platform, env, execPath,
      exists: (file: string) => { asked.push(file); return answers[asked.length - 1] ?? false; },
    });
    return { command, args: full, shell: options.shell === true, asked };
  });
}

// Where git cannot answer, a git of fixed words answers, so that no installed git decides.
const WRITTEN = 1500;
const fakeGit = (words: string) => `#!/bin/sh\nprintf '\\n  fatal: ${words}  \\nhint: a second line\\n' >&2\nexit 128\n`;

// ----- worlds: files, links and git, then calls on a copy of the launcher inside them -----

type Spec = {
  dirs?: string[];
  files?: Record<string, string>;
  modes?: Record<string, number>;
  links?: Record<string, string>;
  times?: Record<string, number>;
  git?: { tracked?: string[]; broken?: boolean };
  calls: any[];
};

const nodeFs = createRequire(import.meta.url)("node:fs");
const realReadSync = nodeFs.readSync;
const realIsatty = tty.isatty;
const realStdoutWrite = process.stdout.write.bind(process.stdout);
const realLog = console.log;

function build(spec: Spec, t: string) {
  const at = (p: string) => path.join(t, p);
  const fill = (text: string) => text.split("$T").join(t);
  for (const dir of ["root/scripts", "home", ...(spec.dirs ?? [])]) fs.mkdirSync(at(dir), { recursive: true });
  fs.copyFileSync(script, at("root/scripts/source-launcher.mjs"));
  for (const [file, content] of Object.entries(spec.files ?? {})) {
    fs.mkdirSync(path.dirname(at(file)), { recursive: true });
    fs.writeFileSync(at(file), fill(content));
    // A time of its own for every file: one that follows from the order of writing differs
    // between file systems. `times` below says otherwise where a case is about age.
    fs.utimesSync(at(file), WRITTEN, WRITTEN);
  }
  for (const [file, mode] of Object.entries(spec.modes ?? {})) fs.chmodSync(at(file), mode);
  for (const [link, target] of Object.entries(spec.links ?? {})) {
    fs.mkdirSync(path.dirname(at(link)), { recursive: true });
    fs.symlinkSync(fill(target), at(link));
  }
  if (spec.git?.broken) fs.writeFileSync(at("root/.git"), `gitdir: ${at("moved-away")}\n`);
  else if (spec.git) {
    const git = (...args: string[]) => execFileSync("git", args, { cwd: at("root"), stdio: "pipe" });
    git("init", "-q");
    for (const file of spec.git.tracked ?? []) git("--literal-pathspecs", "add", "-f", "--", file);
  }
  for (const [file, seconds] of Object.entries(spec.times ?? {})) fs.utimesSync(at(file), seconds, seconds);
}

function tree(t: string) {
  const out: string[][] = [];
  const walk = (rel: string) => {
    for (const name of fs.readdirSync(path.join(t, rel)).sort()) {
      const child = rel ? `${rel}/${name}` : name;
      if (child === "root/scripts" || child === "fakebin") continue;
      const full = path.join(t, child);
      const stat = fs.lstatSync(full);
      if (stat.isSymbolicLink()) out.push([child, "link"]);
      else if (stat.isDirectory()) {
        out.push([child, "dir"]);
        if (name !== ".git") walk(child);
      } else out.push([child, stat.mode & 0o111 ? "exec" : "file", fs.readFileSync(full, "utf8").split(t).join("$T")]);
    }
  };
  walk("");
  return out;
}

const expand = (value: any, t: string): any =>
  typeof value === "string" ? value.split("$T").join(t)
  : Array.isArray(value) ? value.map((v) => expand(v, t))
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, expand(v, t)]))
  : value;

async function world(name: string, spec: Spec) {
  const t = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sb-w-")));
  const savedCeiling = process.env["GIT_CEILING_DIRECTORIES"];
  const savedPath = process.env["PATH"];
  const events: any[] = [];
  try {
    build(spec, t);
    process.env["GIT_CEILING_DIRECTORIES"] = path.dirname(t);
    if (!spec.git || spec.git.broken) {
      fs.mkdirSync(path.join(t, "fakebin"));
      fs.writeFileSync(path.join(t, "fakebin/git"), fakeGit(spec.git ? "the fake git finds the checkout broken" : "the fake git finds no repository"), { mode: 0o755 });
      process.env["PATH"] = `${path.join(t, "fakebin")}:${savedPath}`;
    }
    const launcher = await import(pathToFileURL(path.join(t, "root/scripts/source-launcher.mjs")).href);
    for (const raw of spec.calls) {
      const call = expand(raw, t);
      const options = { ...call.options };
      const hook = (event: string, answer: string | undefined, result: any) => (...args: any[]) => {
        events.push([event, ...args]);
        if (answer === "throw") throw new Error("hook failed");
        return result;
      };
      const update = (answer: string) => ({ updated: answer === "updated", path: "p" });
      if (call.hooks?.sync) options.windowsPathSync = hook("sync", call.hooks.sync, update(call.hooks.sync));
      if (call.hooks?.remove) options.windowsPathRemoveSync = hook("remove", call.hooks.remove, update(call.hooks.remove));
      if (call.hooks?.deferred !== undefined) options.windowsDeferredDelete = hook("deferred", String(call.hooks.deferred), call.hooks.deferred === true);
      if (call.hooks?.confirm !== undefined) options.confirm = hook("confirm", undefined, call.hooks.confirm);
      console.log = (...args: any[]) => { events.push(["log", args.join(" ")]); };
      if (call.stdin !== undefined) {
        const chunks = [...call.stdin];
        tty.isatty = () => call.tty !== false;
        nodeFs.readSync = (fd: number, buffer: Buffer, ...rest: any[]) => {
          if (fd !== 0) return realReadSync(fd, buffer, ...rest);
          const chunk = chunks.shift();
          if (chunk === null) throw new Error("EAGAIN");
          return chunk === undefined ? 0 : buffer.write(chunk);
        };
        process.stdout.write = ((text: string) => { events.push(["write", text]); return true; }) as any;
        syncBuiltinESMExports();
      }
      try {
        const fn = { install: "installCommand", refresh: "refreshInstalledCommandBindings", uninstall: "uninstallCommand", stale: "isServedPortalStale" }[call.fn as string]!;
        const result = launcher[fn](options);
        events.push(["result", result === undefined ? null : result]);
      } catch (error: any) {
        events.push(["threw", error.message]);
      } finally {
        console.log = realLog;
        process.stdout.write = realStdoutWrite as any;
        tty.isatty = realIsatty;
        nodeFs.readSync = realReadSync;
        syncBuiltinESMExports();
      }
    }
    const out = { events: JSON.parse(JSON.stringify(events).split(t).join("$T")), tree: tree(t) };
    if (JSON.stringify(out).includes("git said:") === SYSTEM) record.case(name, "world", JSON.parse(JSON.stringify(spec)), () => out);
  } finally {
    process.env["PATH"] = savedPath;
    if (savedCeiling === undefined) delete process.env["GIT_CEILING_DIRECTORIES"];
    else process.env["GIT_CEILING_DIRECTORIES"] = savedCeiling;
    fs.rmSync(t, { recursive: true, force: true });
  }
}

const block = "# >>> Strada command >>>\ncase\n# <<< Strada command <<<";
const profileText = () => some(5, () => pick(["export A=1", "", " ", block, "# >>> Strada command >>>", "# <<< Strada command <<<", "é😀", "\uFEFF"])).join(pick(["\n", "\n", "\r\n", ""])) + pick(["", "\n", "\r\n", "\n\n"]);
const profiles = ["home/.zshrc", "home/.bash_profile", "home/.bashrc", "home/.profile", "home/.config/fish/conf.d/strada.fish", "home/z/.zshrc", "home/x/fish/conf.d/strada.fish"];
const unixEnv = () => {
  const env: Record<string, string> = { STRADA_LAUNCH_CWD: "$T/launch" };
  const shell = pick(["/bin/zsh", "/bin/bash", "/usr/bin/fish", "/bin/sh", "", "zsh/", "/bin/tcsh", null]);
  if (shell !== null) env["SHELL"] = shell;
  if (chance(0.2)) env["ZDOTDIR"] = "$T/home/z";
  if (chance(0.2)) env["XDG_CONFIG_HOME"] = "$T/home/x";
  if (chance(0.2)) env["XDG_BIN_HOME"] = pick(["$T/home/bin dir", "$T/home/it's", ""]);
  if (chance(0.3)) env["PATH"] = pick(["$T/home/.local/bin:/usr/bin", "/usr/bin", "", "$T/home/.local/bin/"]);
  return env;
};

for (let i = 0; i < 90; i++) {
  const files: Record<string, string> = {};
  for (const profile of some(4, () => pick(profiles))) files[profile] = profileText();
  const env = unixEnv();
  const base = { platform: "linux", env, homeDir: "$T/home" };
  const dirs = chance(0.1) ? ["home/.zshrc"] : [];
  if (dirs.length) delete files["home/.zshrc"];
  await world(`install-${i}`, {
    files, dirs,
    calls: [
      { fn: "install", options: { ...base, ...(chance(0.5) ? { launcherPath: "$T/root/strada" } : { wrapperKind: pick(["posix", "cmd", "powershell", null]) }) } },
      { fn: "install", options: base },
      { fn: "refresh", options: { ...base, launcherPath: pick(["$T/home/.local/bin/strada", "$T/home/.local/bin/strada-brain", "$T/home/.local/bin/./strada/", "$T/root/strada", ""]) } },
      { fn: "uninstall", options: { ...base, rootDir: "$T/root", sourceCheckout: chance(0.5) } },
    ],
  });
}

for (let i = 0; i < 60; i++) {
  const env: Record<string, string> = { STRADA_LAUNCH_CWD: "$T/launch" };
  if (chance(0.6)) env["LOCALAPPDATA"] = "$T/home/local";
  if (chance(0.4)) env["PATH"] = pick(["$T/home/local/Strada/bin", "C:\\x;$T/home/local/Strada/bin/", "/x"]);
  if (chance(0.3)) env["Path"] = pick(["$T/home/AppData/Local/Strada/bin", "C:\\y"]);
  const base = { platform: "win32", env, homeDir: "$T/home" };
  const bin = env["LOCALAPPDATA"] ? "$T/home/local/Strada/bin" : "$T/home/AppData/Local/Strada/bin";
  const launcherPath = () => pick([`${bin}/strada.cmd`, `${bin}/strada.ps1`, `${bin}/STRADA.CMD`, "C:\\Repo\\strada.ps1", "$T/root/strada.cmd", null]);
  await world(`windows-${i}`, {
    calls: [
      { fn: "install", options: { ...base, launcherPath: launcherPath() }, hooks: { sync: pick(["updated", "same", "throw"]) } },
      { fn: "refresh", options: { ...base, launcherPath: launcherPath() } },
      { fn: "uninstall", options: { ...base, launcherPath: launcherPath(), rootDir: "$T/root", sourceCheckout: false }, hooks: { remove: pick(["updated", "same", "throw"]), deferred: pick([true, false, "throw"]) } },
    ],
  });
}

const envLines = [
  "MEMORY_DB_PATH=.strada-memory", "MEMORY_DB_PATH=src", "MEMORY_DB_PATH= mem ", "MEMORY_DB_PATH=\"quoted dir\"", "MEMORY_DB_PATH='", "MEMORY_DB_PATH=",
  "MEMORY_DB_PATH=$T/outside", "MEMORY_DB_PATH=.", "MEMORY_DB_PATH=..", "MEMORY_DB_PATH=.strada-memory/", "MEMORY_DB_PATH=src/", "MEMORY_DB_PATH=notes//todo.txt",
  "WHATSAPP_SESSION_PATH=notes", "WHATSAPP_SESSION_PATH=alink/todo.txt", "WHATSAPP_SESSION_PATH=alink", "LOG_FILE=.git/config", "LOG_FILE=HEARTBEAT.md", "LOG_FILE=src/index.ts",
  "LOG_FILE=out/x.log", "LOG_FILE=a\rb", "LOG_FILE=a\u2028", "  LOG_FILE=notes/todo.txt  ", "# LOG_FILE=src", "export LOG_FILE=src", "STRADA_DAEMON_HEARTBEAT_FILE=triggers.md",
  "DAEMON_HEARTBEAT_FILE=old.md", "STRADA_DAEMON_HEARTBEAT_FILE=  ", "LOG_FILE=data", "LOG_FILE=*", "LOG_FILE=:(top)x",
];
const runtime = [".strada-memory/db", ".whatsapp-session/s", "strada-brain.log", "HEARTBEAT.md", "strada-brain-error.log", "strada-brain-sync.log", ".strada-update.lock", "data/tasks.db", "data/learning.db", "data/keep", "notes/todo.txt", "src/index.ts", "triggers.md", "old.md", "dist/index.js", "node_modules/m/i.js", "web-portal/dist/i.html", "web-portal/node_modules/n", "out/x.log", "quoted dir/q", "mem/m"];

for (let i = 0; i < 160; i++) {
  const checkout = chance(0.65);
  const state = checkout ? "root" : pick(["home/.strada", "home/state", "launch/rel"]);
  const files: Record<string, string> = {};
  const fill = pick([0.2, 0.5, 0.8]);
  for (const file of runtime) if (chance(fill) && !(file === "data/keep" && chance(0.7))) files[`${state}/${file}`] = `${file}\n`;
  if (chance(0.9)) files[`${state}/.env`] = some(6, () => pick(envLines)).join(pick(["\n", "\r\n"]));
  files["outside/o"] = "o\n";
  const links: Record<string, string> = {};
  if (chance(0.2)) links[`${state}/alink`] = pick(["$T/outside", "notes"]);
  if (chance(0.1)) { links[`${state}/.strada-memory`] = "$T/outside"; delete files[`${state}/.strada-memory/db`]; }
  if (chance(0.05)) { links["linkroot"] = "root"; }
  const env: Record<string, string> = { STRADA_LAUNCH_CWD: "$T/launch", SHELL: "/bin/zsh" };
  if (state === "home/state") env["STRADA_HOME"] = "$T/home/state";
  if (state === "launch/rel") env["STRADA_HOME"] = "rel";
  if (chance(0.15)) env["STRADA_LAUNCHER_PATH"] = "$T/root/strada";
  const tracked = ["HEARTBEAT.md", "src/index.ts", "notes/todo.txt", "data/tasks.db", "dist/index.js"].filter((f) => files[`root/${f}`] && chance(0.3));
  const git = checkout ? (chance(0.12) ? { broken: true } : chance(0.9) ? { tracked } : undefined) : undefined;
  const force = chance(0.45);
  const answer: any = chance(0.5)
    ? { hooks: { confirm: chance(0.6) } }
    : { stdin: pick([["y\n"], ["Y\n"], ["yes\n"], ["YeS \r\n"], ["yeſ\n"], ["n\n"], ["\n"], [], ["y"], ["y", "es\nno"], ["no\ny\n"], [null], ["y", null], [" y \n"], ["yess\n"]]), tty: chance(0.85) };
  await world(`purge-${i}`, {
    files, links, git,
    dirs: ["launch"],
    calls: [{
      fn: "uninstall",
      options: {
        platform: pick(["linux", "linux", "darwin"]), env, homeDir: "$T/home", rootDir: chance(0.05) && links["linkroot"] ? "$T/linkroot" : "$T/root",
        sourceCheckout: checkout, purgeConfig: chance(0.92), force, ...(chance(0.2) ? { wrapperKind: pick(["posix", "cmd", "powershell"]) } : {}),
      },
      ...answer,
    }],
  });
}

for (let i = 0; i < 80; i++) {
  const files: Record<string, string> = {};
  const times: Record<string, number> = {};
  const names = ["web-portal/src/a.tsx", "web-portal/src/d/b.ts", "web-portal/src/.hidden", "web-portal/src/node_modules/m", "web-portal/src/dist/x", "web-portal/src/d/.git/y", "dist/channels/web/static/index.html"];
  for (const name of names) if (chance(0.6)) { files[`root/${name}`] = "x"; times[`root/${name}`] = pick([1000, 2000, 2000.000001, 2000.5, 3000]); }
  const links: Record<string, string> = {};
  if (chance(0.15)) links["root/web-portal/src/dangling"] = "nowhere";
  if (chance(0.15)) { files["elsewhere/f"] = "x"; times["elsewhere/f"] = 4000; links["root/web-portal/src/l"] = pick(["$T/elsewhere/f", "$T/elsewhere"]); }
  const env: Record<string, string> = chance(0.2) ? { STRADA_SKIP_STALE_REBUILD: pick(["1", "0", ""]) } : {};
  await world(`stale-${i}`, {
    files, times, links,
    calls: [{ fn: "stale", options: { env, ...(chance(0.3) ? { portalSrcDir: pick(["$T/root/web-portal/src", "$T/none", "$T/root/web-portal/src/a.tsx"]) } : {}), ...(chance(0.3) ? { servedMarker: pick(["$T/root/dist/channels/web/static/index.html", "$T/none"]) } : {}) } }],
  });
}

// Portal source older than the served bundle, as old, and newer.
for (const [name, seconds] of [["older", 1000], ["equal", 2000], ["newer", 3000]] as const) {
  const files = { "root/web-portal/src/a.tsx": "x", "root/dist/channels/web/static/index.html": "x" };
  await world(`stale-${name}`, {
    files,
    times: { "root/web-portal/src/a.tsx": seconds, "root/dist/channels/web/static/index.html": 2000 },
    calls: [{ fn: "stale", options: { env: {} } }],
  });
}

record.write();
