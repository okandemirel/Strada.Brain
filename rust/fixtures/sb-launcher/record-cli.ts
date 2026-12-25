// Records the launcher run as a command, through `strada` and `strada.js`, in a throwaway
// install with a stand-in app, a stand-in npm and the real git and node. SB_SEED draws other
// commands.
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const seed = process.env["SB_SEED"];
const record = recorder("sb-launcher/cli");
// record-system-cli.ts: only the cases whose answer is the system's own (a removed folder, signal
// numbers that Linux alone has).
const SYSTEM = (globalThis as any).SB_SYSTEM === true;
const next = random(Number(seed ?? 7));
const pick = <T>(list: readonly T[]): T => list[Math.floor(next() * list.length)]!;
const some = <T>(max: number, make: () => T): T[] => Array.from({ length: Math.floor(next() * max) }, make);
const chance = (p: number) => next() < p;
const repository = process.cwd();
const node = fs.realpathSync(process.execPath);

// What stands for the app: it says what it was given and leaves as APP says.
const app = `import { execSync } from "node:child_process";
const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => k.startsWith("STRADA_")).sort());
process.stdout.write(JSON.stringify({ entry: "ENTRY", argv: process.argv.slice(2), cwd: process.cwd(), env }) + "\\n");
process.stderr.write("app stderr\\n");
const how = process.env.APP || "0";
if (how.startsWith("sig:")) { execSync("kill -" + how.slice(4) + " " + process.pid); setTimeout(() => process.exit(99), 3000); }
else process.exitCode = Number(how);
`;

const npm = `#!/bin/sh
echo "npm $* | $PWD" >> "$SB_LOG"
if [ "$1" = "--version" ]; then echo 9.9.9; echo noise >&2; exit \${NPM_VERSION_STATUS:-0}; fi
echo "npm says $*"
[ -n "$NPM_KILL" ] && kill -9 $$
[ "\${NPM_STATUS:-0}" != 0 ] && exit $NPM_STATUS
if [ "$1" = install ]; then ln -s "$SB_REPO/node_modules" node_modules; fi
if [ "$2" = bootstrap ]; then mkdir -p dist; cp app.js dist/index.js; fi
exit 0
`;

type Spec = {
  files?: Record<string, string>;
  links?: Record<string, string>;
  times?: Record<string, number>;
  git?: boolean;
  without?: string[];
  env?: Record<string, string>;
  // `at` is the folder the script is named in, when it is not the install itself.
  // `gone`: the run stands in a folder that was deleted just before it started.
  runs: { via?: "strada" | "js"; at?: string; gone?: boolean; args: string[] }[];
};

function tree(t: string) {
  const out: string[][] = [];
  const walk = (rel: string) => {
    for (const name of fs.readdirSync(path.join(t, rel)).sort()) {
      const child = rel ? `${rel}/${name}` : name;
      if (["bin", "sys", "root/scripts", "root/strada", "root/strada.js", "root/app.js", "log"].includes(child)) continue;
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

function world(name: string, spec: Spec) {
  const t = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sb-c-")));
  try {
    const at = (p: string) => path.join(t, p);
    const fill = (s: string) => s.split("$T").join(t);
    for (const dir of ["root/scripts", "home", "launch", "bin", "sys"]) fs.mkdirSync(at(dir), { recursive: true });
    fs.copyFileSync(path.join(repository, "scripts/source-launcher.mjs"), at("root/scripts/source-launcher.mjs"));
    fs.copyFileSync(path.join(repository, "strada"), at("root/strada"));
    fs.chmodSync(at("root/strada"), 0o755);
    fs.copyFileSync(path.join(repository, "strada.js"), at("root/strada.js"));
    fs.writeFileSync(at("root/app.js"), app.replace("ENTRY", "built"));
    fs.writeFileSync(at("bin/npm"), npm, { mode: 0o755 });
    fs.symlinkSync(node, at("sys/node"));
    for (const tool of ["bash", "sh", "env", "dirname", "git", "ln", "cp", "mkdir", "kill"]) {
      if (spec.without?.includes(tool)) continue;
      const found = ["/usr/bin", "/bin"].map((d) => `${d}/${tool}`).find((f) => fs.existsSync(f));
      if (found) fs.symlinkSync(found, at(`sys/${tool}`));
    }
    for (const tool of spec.without ?? []) fs.rmSync(at(`bin/${tool}`), { force: true });
    for (const [file, content] of Object.entries(spec.files ?? {})) {
      fs.mkdirSync(path.dirname(at(file)), { recursive: true });
      fs.writeFileSync(at(file), content === "APP:source" ? app.replace("ENTRY", "source") : content === "APP:built" ? app.replace("ENTRY", "built") : fill(content));
      // A time of its own for every file: one that follows from the order of writing differs
      // between file systems. `times` below says otherwise where a case is about age.
      fs.utimesSync(at(file), 1500, 1500);
      // A file in `bin/` stands in for a program of the system.
      if (file.startsWith("bin/")) fs.chmodSync(at(file), 0o755);
    }
    for (const [link, target] of Object.entries(spec.links ?? {})) {
      fs.mkdirSync(path.dirname(at(link)), { recursive: true });
      fs.symlinkSync(target === "$REPO/node_modules" ? path.join(repository, "node_modules") : fill(target), at(link));
    }
    if (spec.git) execFileSync("git", ["init", "-q"], { cwd: at("root") });
    // With no repository, git's words come from a git of fixed words, not an installed one.
    else if (!spec.without?.includes("git") && !spec.files?.["bin/git"]) fs.writeFileSync(at("bin/git"), "#!/bin/sh\necho 'fatal: the fake git finds no repository' >&2\nexit 128\n", { mode: 0o755 });
    for (const [file, seconds] of Object.entries(spec.times ?? {})) fs.utimesSync(at(file), seconds, seconds);

    const env: Record<string, string> = {
      PATH: `${at("bin")}:${at("sys")}`,
      HOME: at("home"),
      SB_LOG: at("log"),
      SB_REPO: repository,
      GIT_CEILING_DIRECTORIES: path.dirname(t),
      ...Object.fromEntries(Object.entries(spec.env ?? {}).map(([k, v]) => [k, fill(v)])),
    };
    const runs = spec.runs.map(({ via, at: folder = "root", gone, args }) => {
      const [file, full] = via === "js" ? [at("sys/node"), [at(`${folder}/strada.js`), ...args.map(fill)]] : [at(`${folder}/strada`), args.map(fill)];
      if (gone) fs.mkdirSync(at("gone"));
      const [command, argv] = gone ? ["/bin/sh", ["-c", '/bin/rmdir "$PWD" && exec "$@"', "sh", file, ...full]] : [file, full];
      const done = spawnSync(command, argv, { cwd: at(gone ? "gone" : "launch"), env, encoding: "utf8", timeout: 60_000 });
      const tokens = (s: string) => s.split(t).join("$T").split(node).join("$NODE").split(repository).join("$REPO").replace(/\(node:\d+\)/g, "(node:$$PID)");
      let stderr = tokens(done.stderr);
      // Bash's own two lines about a deleted folder, which the port has no shell to print.
      if (gone) stderr = stderr.replace(/^(shell-init|chdir): error retrieving current directory: .*\n/gm, "");
      // An error nobody caught: Node adds the source line and the stack. A launcher that is not
      // there is Node's own answer, which the port gives whole.
      if (stderr.includes("\n    at ") && !stderr.includes("Cannot find module")) stderr = stderr.split("\n").filter((l) => /^\w*Error: /.test(l)).join("\n") + "\n";
      return [done.status, done.signal, tokens(done.stdout), stderr];
    });
    const log = fs.existsSync(at("log")) ? fs.readFileSync(at("log"), "utf8").split(t).join("$T") : "";
    const out = { runs, log, tree: tree(t) };
    const system = spec.runs.some((r) => r.gone) || /sig:(12|3\d)/.test(spec.env?.["APP"] ?? "");
    if (system === SYSTEM) record.case(name, "cli", JSON.parse(JSON.stringify(spec)), () => out);
  } finally {
    fs.rmSync(t, { recursive: true, force: true });
  }
}

const manifest = '{"type":"module"}\n';
const base = { "root/package.json": manifest, "root/src/index.ts": "APP:source", "root/dist/index.js": "APP:built" };
const modules = { "root/node_modules": "$REPO/node_modules" };
const run = (...args: string[]) => ({ args });
let n = 0;
const add = (spec: Spec) => world(`${n++} ${JSON.stringify(spec.runs.map((r) => r.args))}`.slice(0, 90), spec);

if (seed === undefined) {
  // The listed cases.
  for (const shell of ["/bin/zsh", "/bin/bash", "/usr/bin/fish", "/bin/sh"]) {
    add({ files: base, env: { SHELL: shell }, runs: [run("install-command"), run("install-command"), run("uninstall")] });
  }
  add({ files: base, env: { SHELL: "/bin/zsh", XDG_BIN_HOME: "$T/home/.local/bin", PATH: "$T/bin:$T/sys:$T/home/.local/bin" }, runs: [run("install-command"), run("refresh-command-bindings"), run("uninstall-command")] });
  add({ files: base, env: { STRADA_LAUNCHER_PATH: "$T/home/.local/bin/strada" }, runs: [run("refresh-command-bindings")] });
  add({ files: base, runs: [run("uninstall"), run("uninstall", "--purge-config"), { via: "js", args: ["install-command"] }, { via: "js", args: ["uninstall"] }] });
  for (const extra of [[], ["--force"]]) {
    for (const kind of [[], ["--wrapper-kind", "cmd"], ["--wrapper-kind", "powershell"], ["--wrapper-kind", "other"]]) {
      const files = { ...base, "root/.env": "LOG_FILE=x.log\n", "root/x.log": "x\n", "root/strada-brain-sync.log": "s\n" };
      add({ files, git: true, runs: [run(...kind, "uninstall", "--purge-config", ...extra)] });
    }
  }
  add({ files: { ...base, "root/.env": "A=1\n" }, env: { STRADA_SOURCE_CHECKOUT: "true" }, runs: [run("uninstall", "--purge-config", "--force")] });
  add({ files: { ...base, "root/.env": "A=1\n" }, git: true, without: ["git"], runs: [run("uninstall", "--purge-config", "--force")] });
  add({ files: { ...base, "home/.strada/.env": "A=1\n", "home/.strada/data/learning.db": "d\n" }, runs: [run("uninstall", "--purge-config")] });
  add({ files: { ...base, "home/.strada/data": "not a folder\n" }, runs: [run("uninstall", "--purge-config")] });
  add({ files: { ...base, "home/.local": "not a folder\n" }, runs: [run("install-command")] });
  add({ files: { ...base, "home/.zshrc/x": "" }, env: { SHELL: "/bin/zsh" }, runs: [run("install-command")] });
  add({ files: { "root/src/index.ts": "APP:source" }, runs: [run("cli")] });
  add({ files: base, without: ["npm"], runs: [run("cli")] });
  add({ files: base, env: { NPM_VERSION_STATUS: "3" }, runs: [run("doctor")] });
  add({ files: base, env: { STRADA_NODE_PATH: "/no/such/node" }, runs: [run("cli"), run("install-command")] });
  add({ files: base, env: { STRADA_NODE_PATH: "nodeless" }, runs: [run()] });
  for (const app of ["0", "3", "sig:9", "sig:15", "sig:2", "sig:1", "sig:6", "sig:13", "sig:34"]) {
    add({ files: base, links: modules, env: { APP: app }, runs: [run("cli")] });
    add({ files: base, links: modules, env: { APP: app }, runs: [run("foo")] });
  }
  for (const args of [[], ["cli", "a b", "--x=1"], ["doctor"], ["--help"], ["start"], ["start", "--channel", "cli"], ["setup", "--terminal"], ["daemon"], ["--web"], ["preset", "list"]]) {
    add({ files: base, links: modules, runs: [run(...args)] });
    add({ files: base, links: modules, runs: [{ via: "js", args }] });
  }
  // Preparing: no dependencies, no build, a stale portal.
  add({ files: base, runs: [run("cli")] });
  add({ files: base, env: { NPM_STATUS: "5" }, runs: [run("cli")] });
  add({ files: base, env: { NPM_KILL: "1" }, runs: [run("cli")] });
  const unbuilt = { "root/package.json": manifest, "root/src/index.ts": "APP:source" };
  for (const env of [{}, { NPM_STATUS: "7" }]) {
    add({ files: unbuilt, links: modules, env, runs: [run("start")] });
    add({ files: unbuilt, links: modules, env, runs: [run("other")] });
    add({ files: unbuilt, links: modules, env, runs: [run("doctor")] });
  }
  for (const [installed, env] of [[false, {}], [true, {}], [true, { NPM_STATUS: "4" }], [true, { STRADA_SKIP_STALE_REBUILD: "1" }]] as const) {
    const files: Record<string, string> = { ...base, "root/dist/channels/web/static/index.html": "o", "root/web-portal/src/a.ts": "n" };
    if (installed) files["root/web-portal/node_modules/k"] = "";
    add({ files, links: modules, times: { "root/dist/channels/web/static/index.html": 1000, "root/web-portal/src/a.ts": 2000 }, env: { ...env }, runs: [run("start")] });
  }
  // What the app is told.
  for (const env of [{ STRADA_SOURCE_CHECKOUT: "false" }, { STRADA_SOURCE_CHECKOUT: " No " }, { STRADA_SOURCE_CHECKOUT: "weird" }, { STRADA_LAUNCH_CWD: "  /elsewhere  " }, { STRADA_LAUNCH_CWD: "  " }, { STRADA_INSTALL_ROOT: "/x", STRADA_LAUNCHER_PATH: "/y" }]) {
    add({ files: base, links: modules, env, runs: [run("cli")] });
    add({ files: base, links: modules, env, runs: [run("other")] });
  }
  // Links: to the checkout, and to `strada.js` alone.
  const linked = { ...modules, link: "$T/root", "home/strada.js": "$T/root/strada.js" };
  for (const command of [["cli"], ["other"], ["install-command"], ["uninstall", "--purge-config"]]) {
    add({
      files: { ...base, "root/strada-brain.log": "x\n" },
      links: linked,
      git: true,
      runs: [{ at: "link", args: command }, { via: "js", at: "link", args: command }, { via: "js", at: "home", args: command }],
    });
  }
  // `strada` linked from another folder: the launcher is looked for beside the link.
  for (const command of [["cli"], ["install-command"], ["uninstall", "--purge-config", "--force"]]) {
    add({ files: { ...base, "root/.env": "A=1\n" }, links: { ...modules, "elsewhere/strada": "$T/root/strada" }, git: true, runs: [{ at: "elsewhere", args: command }] });
  }
  // A git that does not stop: more than Node's 1 MB on either stream, or on both together.
  for (const git of [
    "while :; do printf '%04096d' 0; done",
    "while :; do echo 'fatal: loop' >&2; done",
    "printf '%01048000d' 0; i=0; while [ $i -lt 100 ]; do echo 'fatal: together' >&2; i=$((i+1)); done",
    "printf '%01048576d' 0",
    "printf '%01048577d' 0",
  ]) {
    add({ files: { ...base, "root/.env": "A=1\n", "bin/git": `#!/bin/sh\n${git}\n` }, git: true, runs: [run("uninstall", "--purge-config", "--force")] });
  }
  // Portal source older than the served bundle, as old, and newer.
  for (const seconds of [1000, 2000, 3000]) {
    const files = { ...base, "root/dist/channels/web/static/index.html": "o", "root/web-portal/src/a.ts": "s", "root/web-portal/node_modules/k": "" };
    add({ files, links: modules, times: { "root/dist/channels/web/static/index.html": 2000, "root/web-portal/src/a.ts": seconds }, runs: [run("start")] });
  }
  // A current folder that is gone: the launch folder is the home folder.
  const gone = (via: "strada" | "js", ...args: string[]) => ({ via, gone: true, args });
  for (const command of [["install-command"], ["uninstall"], ["uninstall", "--purge-config"]]) {
    add({ files: { ...base, "home/state/.env": "A=1\n" }, env: { STRADA_HOME: "state", STRADA_SOURCE_CHECKOUT: "false" }, runs: [gone("js", ...command), gone("strada", ...command)] });
  }
  add({ files: base, links: modules, runs: [gone("js", "cli"), gone("strada", "cli")] });
} else {
  const words = ["install-command", "uninstall", "uninstall-command", "refresh-command-bindings", "--purge-config", "--force", "cli", "doctor", "start", "--channel", "web", "setup", "--terminal", "--web", "x y", "", "--wrapper-kind", "cmd", "--wrapper-path", "é😀"];
  for (let i = 0; i < 60; i++) {
    const files: Record<string, string> = { ...base };
    for (const file of ["root/.env", "root/strada-brain.log", "home/.strada/.env", "home/.strada/strada-brain.log", "home/.zshrc", "home/.profile", "root/dist/channels/web/static/index.html", "root/web-portal/src/a.ts"]) {
      if (chance(0.3)) files[file] = pick(["", "A=1\n", "LOG_FILE=strada-brain.log\r\n", "# >>> Strada command >>>\n# <<< Strada command <<<\n"]);
    }
    if (chance(0.15)) delete files["root/dist/index.js"];
    const env: Record<string, string> = {};
    if (chance(0.5)) env["SHELL"] = pick(["/bin/zsh", "/bin/bash", "fish", ""]);
    if (chance(0.3)) env["APP"] = pick(["1", "42", "sig:14", "sig:12", "sig:35"]);
    if (chance(0.3)) env["STRADA_SOURCE_CHECKOUT"] = pick(["true", "0", "", "maybe"]);
    if (chance(0.2)) env["STRADA_HOME"] = pick(["$T/home/state", "rel", " "]);
    if (chance(0.2)) env["STRADA_LAUNCHER_PATH"] = pick(["$T/home/.local/bin/strada", "$T/root/strada"]);
    add({ files, links: chance(0.85) ? modules : {}, git: chance(0.3), env, runs: some(4, () => ({ via: pick(["strada", "strada", "js"] as const), args: some(5, () => pick(words)) })) });
  }
}

record.write();
