// Records, from the original, the fixtures whose answers depend on the system, on the system this
// runs on. The Windows workflow uploads the folder it leaves:
//
//   node rust/ci/record-windows.mjs <out folder>
//
//   <out>/rust/fixtures/<unit>/<name>.full.json     every case as recorded here
//   <out>/rust/fixtures/<unit>/<name>.windows.json  the cases that differ from `<name>.json`, to
//                                                   be laid beside it (`sb_replay::load_here`)
//   <out>/<unit>-<name>.log, <out>/summary.txt
//
// Both are `.zst` over the size `pack.mjs` packs at. A case that names a folder of this machine is
// left out of `.windows.json` and listed. It always exits 0: what failed is in summary.txt.
//
// A copy of `process.env` is case-sensitive, and Windows' names are not (Git Bash hands on
// `SYSTEMROOT`): read `process.env` itself, and write the copy through `setEnv`.
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, closeSync, cpSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { delimiter, dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { isDeepStrictEqual } from "node:util";
import { existsFixture, readFixtureText, writeFixture } from "../crates/sb-replay/node/pack.mjs";

/** Fixture folder, recording script, fixture name, seed of the held-out inputs. */
const RECORDERS = [
  ["sb-workspace/W4-WS1", "record.ts", "cases"],
  ["sb-workspace/W4-WS1", "record.ts", "heldout", "90210"],
  // W4-VER2's heldout.json: the seed it was drawn with is not written down.
  ["sb-verify/W4-VER2", "record.ts", "cases"],
  ["sb-verify/W4-VER2", "record-review.ts", "review"],
  ["sb-verify/W4-VER3", "record.ts", "cases"],
  ["sb-verify/W4-VER3", "record.ts", "heldout", "90211"],
  ["sb-verify/W4-VER3", "check.ts", "check"],
  // W12-WIN5: the seeds of the held-out files that were not written down were found again.
  ["sb-verify/W4-VER2", "record.ts", "heldout", "918273"],
  ["sb-security/W2-SEC1", "record.ts", "cases"],
  ["sb-security/W2-SEC1", "record.ts", "heldout", "777001"],
  ["sb-security/W2-SEC2", "record.ts", "cases"],
  ["sb-security/W2-SEC2", "record.ts", "heldout", "4242"],
  ["sb-security/W2-SEC3", "record.ts", "cases"],
  ["sb-security/W2-SEC3", "record.ts", "heldout", "887766"],
  ["sb-backup", "record.ts", "scenarios"],
  ["sb-backup", "record-heldout.ts", "heldout"],
  ["sb-instance", "record.ts", "cases"],
  ["sb-instance", "record-heldout.ts", "heldout"],
  ["sb-instance", "record-check.ts", "check"],
  ["sb-instance", "ports.ts", "ports", undefined, { plain: true }],
  ["sb-net", "record.ts", "cases"],
  ["sb-net", "record.ts", "heldout", "424242"],
  ["sb-net", "record-pacing.ts", "pacing"],
  ["sb-net", "record-wire.ts", "wire", undefined, { plain: true }],
  ["sb-net", "record-wire.ts", "wire-heldout", "424242", { plain: true }],
  ["sb-net", "record-wire.ts", "wire-edges", undefined, { plain: true, env: { SB_EDGES: "1" } }],
  ["sb-extensions/W7-EXT1", "record.ts", "cases"],
  ["sb-extensions/W7-EXT1", "record.ts", "heldout", "7919"],
  ["sb-extensions/W7-EXT1", "checker.ts", "checker"],
  ["sb-extensions/W7-EXT2", "record.ts", "cases"],
  ["sb-extensions/W7-EXT2", "record.ts", "heldout", "20261225"],
  ["sb-extensions/W7-EXT2", "checker.ts", "checker"],
  ["sb-extensions/F1-DIFF", "record-mkdir.ts", "mkdir", undefined, { whole: true }],
  // The golden runs are one JSON array, not cases by line: recorded whole and compared by a reader.
  ["sb-testkit/W10-ITG2", "record.ts", "golden", undefined, { whole: true }],
  ["sb-testkit/W10-ITG2", "heldout-record.ts", "heldout", undefined, { whole: true }],
  // The groups that run a `/bin/sh` stand-in: only their operations are compared, the others are
  // read on Windows as recorded on Linux.
  ["sb-speech/W7-SPCH", "record.ts", "cases", undefined, { ops: ["local", "incoming", "ticks"] }],
  ["sb-speech/W7-SPCH", "record.ts", "heldout", "7001", { ops: ["local", "incoming", "ticks"] }],
  ["sb-config/W2-CFG2", "record.ts", "cases", undefined, { ops: ["world"] }],
  ["sb-unity/W7-UNI2", "record.ts", "cases", undefined, { ops: ["setup"] }],
  ["sb-unity/W7-UNI2", "record.ts", "heldout", "90417", { ops: ["setup"] }],
  ["sb-unity/W7-UNI3", "record.ts", "cases", undefined, { ops: ["prerender"] }],
  ["sb-unity/W7-UNI3", "record.ts", "heldout", "909090", { ops: ["prerender"] }],
  // Indented JSON with cases by kind and name: recorded whole and compared by a reader.
  ["sb-devtools/W11-REL1", "record.ts", "cases", undefined, { whole: true }],
];
/** Each program's own limit, so that one that hangs is named and the others still run. */
const LIMIT = 900_000;

const windows = process.platform === "win32";
const repository = resolve(fileURLToPath(new URL("../../", import.meta.url)));
const out = resolve(process.argv[2] ?? "");
if (process.argv[2] === undefined) throw new Error("usage: record-windows.mjs <out folder>");
mkdirSync(out, { recursive: true });
const say = (line) => {
  console.log(line);
  appendFileSync(join(out, "summary.txt"), `${line}\n`);
};

// Anything thrown, here or in a callback, is said in the summary and the job goes on.
process.on("uncaughtException", (error) => {
  say(`the recording stopped: ${error?.stack ?? error}`);
  process.exit(0);
});
say(`recording on ${process.platform} with node ${process.version}`);

const env = { ...process.env };
/** Sets `name` in the copy, or takes it away, whatever case it was held in. */
function setEnv(name, value) {
  for (const key of Object.keys(env)) if (key.toUpperCase() === name.toUpperCase()) delete env[key];
  if (value !== undefined) env[name] = value;
}
setEnv("SB_SEED", undefined);
const temp = realpathSync.native(mkdtempSync(join(process.env.RUNNER_TEMP ?? tmpdir(), "rec-")));
// A call of one of these through a shell is noted and refused.
const called = join(temp, "called.txt");
if (windows) {
  // Long names, and on PATH only node, git and the system's own, behind stand-ins for the CLIs a
  // recorder must never start (node's folder holds the real `npm.cmd`).
  const git = (process.env.PATH ?? "").split(delimiter).find((dir) => dir !== "" && existsSync(join(dir, "git.exe")));
  if (git === undefined) say("git.exe is not on PATH: the cases that run git are not Windows' answers");
  const stubs = join(temp, "stubs");
  mkdirSync(stubs);
  for (const name of ["gh", "npm", "claude", "codex"]) {
    writeFileSync(join(stubs, `${name}.cmd`), `@echo ${name} %*>> "${called}"\r\n@exit /b 99\r\n`);
  }
  // The launcher that runs a `/bin/sh` stand-in (`sb-replay/node/standin.rs`).
  if (git !== undefined) {
    const exe = join(temp, "launcher.exe");
    // `git.exe` stands in `cmd`, `bin` or `mingw64\bin` of its installation.
    const sh = [join(git, ".."), join(git, "..", "..")].map((root) => join(root, "usr", "bin", "sh.exe")).find(existsSync) ?? "";
    const built = spawnSync("rustc", [join(repository, "rust/crates/sb-replay/node/standin.rs"), "--edition", "2024", "-o", exe], {
      stdio: "inherit",
      env: { ...process.env, SB_SH: sh },
    });
    if (built.status === 0 && sh !== "") setEnv("SB_STANDIN", exe);
    else say(`no stand-in launcher (rustc ${built.status ?? built.error?.message}, sh "${sh}"): the cases that run a script are not recorded`);
  }
  const root = process.env.SystemRoot;
  const system = root === undefined ? [] : [join(root, "System32"), root];
  setEnv("PATH", [stubs, dirname(process.execPath), git, ...system].filter(Boolean).join(delimiter));
  setEnv("TEMP", temp);
  setEnv("TMP", temp);
}

/** Without both kinds of link the recorders' worlds are not the recorded ones. */
function linksWork() {
  try {
    writeFileSync(join(temp, "file"), "");
    mkdirSync(join(temp, "dir"));
    for (const kind of ["file", "dir"]) {
      symlinkSync(join(temp, kind), join(temp, `${kind}-link`), kind);
      if (!existsSync(join(temp, `${kind}-link`))) throw new Error(`the ${kind} link leads nowhere`);
    }
    return true;
  } catch (error) {
    say(`no links on this machine, nothing is recorded: ${error.message}`);
    return false;
  }
}

/** The folders of this machine that no expected result may name, in one spelling. */
const plain = (text) => text.replace(/\\+/g, "/").toLowerCase();
const { RUNNER_TEMP, GITHUB_WORKSPACE, USERPROFILE, SystemRoot } = process.env;
const machine = [temp, RUNNER_TEMP, GITHUB_WORKSPACE, repository, USERPROFILE, SystemRoot, homedir(), "sb-replay-"]
  .filter((dir) => dir !== undefined && dir.length > 5)
  .map(plain);

/** A script that listens is not run through `record.mjs`: plain Node, a home of its own, and the
 *  `openssl` that Git brings for the certificates. */
function plainEnv(full, own) {
  const home = mkdtempSync(join(temp, "home-"));
  const path = [env.PATH, ...(windows && process.env.PROGRAMFILES ? [join(process.env.PROGRAMFILES, "Git", "usr", "bin")] : [])];
  return { ...env, ...own, PATH: path.join(delimiter), HOME: home, USERPROFILE: home, STRADA_HOME: join(home, ".strada"), TZ: "UTC", LANG: "en_US.UTF-8", SB_REPLAY_OUT: full };
}

function record(script, full, seed, log, options = {}) {
  return new Promise((done) => {
    const file = openSync(log, "w");
    const args = options.plain ? ["--import", "tsx", script, full] : [join(repository, "rust/crates/sb-replay/node/record.mjs"), script, full];
    const base = options.plain ? plainEnv(full, options.env) : env;
    const child = spawn(process.execPath, args, {
      cwd: repository,
      env: seed === undefined ? base : { ...base, SB_SEED: seed },
      stdio: ["ignore", file, file],
      detached: !windows,
    });
    // The whole tree: record.mjs runs the script as its child.
    const timer = setTimeout(() => {
      try {
        if (windows) spawnSync("taskkill", ["/F", "/T", "/PID", String(child.pid)]);
        else process.kill(-child.pid, "SIGKILL");
      } catch (error) {
        say(`  not stopped: ${error.message}`);
      }
    }, LIMIT);
    // A program that never started gives `error`, then `close`.
    let ended = false;
    const end = (result) => {
      if (ended) return;
      ended = true;
      clearTimeout(timer);
      closeSync(file);
      done(result);
    };
    child.once("error", (error) => end(error.message));
    child.once("close", (code, signal) => end(code ?? signal));
  });
}

/** The drive-rooted paths of a line: a rooted input such as `/x` resolves onto the checkout's drive. */
// `cmd.exe` is where every Windows has it, so the errors that name it are kept.
const drives = (line) => new Set(plain(line).match(/(?<![a-z])[a-z]:\/[^"' ]*/g)?.filter((path) => !path.startsWith("c:/windows/system32/cmd.exe")));

/** The case lines of a fixture file, by name, as the recorder wrote them. */
function lines(text) {
  const held = new Map();
  for (const line of text.split(/\r?\n/).slice(1)) {
    const own = line.replace(/,$/, "");
    if (own.startsWith("{")) held.set(JSON.parse(own).name, own);
  }
  return held;
}

/** Writes the cases of `full` that differ from `base` to `to`, and says what was left out. */
function differing(full, base, to, ops) {
  const text = readFixtureText(full);
  const before = lines(readFixtureText(base));
  const kept = [];
  const leaked = [];
  const unknown = [];
  for (const [name, line] of lines(text)) {
    const old = before.get(name);
    if (old === undefined) unknown.push(name);
    else if (ops !== undefined && !ops.includes(JSON.parse(line).op)) continue;
    else if (!isDeepStrictEqual(JSON.parse(line), JSON.parse(old))) {
      const given = drives(old);
      const names = machine.some((dir) => plain(line).includes(dir)) || [...drives(line)].some((path) => !given.has(path));
      (names ? leaked : kept).push([name, line]);
    }
  }
  if (kept.length > 0) {
    const { unit } = JSON.parse(text);
    writeFixture(to, `{"unit":${JSON.stringify(unit)},"cases":[\n${kept.map(([, line]) => line).join(",\n")}\n]}\n`);
  }
  say(`  ${before.size} cases recorded on Linux, ${kept.length} differ here`);
  if (leaked.length > 0) say(`  LEFT OUT, naming a folder or drive of this machine: ${leaked.map(([name]) => name).join(" ")}`);
  if (leaked.length > 0) writeFileSync(to.replace(/windows\.json$/, "leaked.txt"), leaked.slice(0, 3).map(([, line]) => line.slice(0, 4000)).join("\n"));
  const here = lines(text);
  const missing = [...before.keys()].filter((name) => !here.has(name));
  if (missing.length > 0) say(`  not recorded here: ${missing.join(" ")}`);
  if (unknown.length > 0) say(`  not in the fixture: ${unknown.join(" ")}`);
}

if (!windows || linksWork()) {
  const only = process.env.SB_ONLY === undefined ? undefined : new RegExp(process.env.SB_ONLY);
  for (const [unit, script, name, seed, options = {}] of RECORDERS) {
    if (only !== undefined && !only.test(`${unit}/${name}`)) continue;
    try {
      const fixtures = join(repository, "rust/fixtures", unit);
      const to = join(out, "rust/fixtures", unit);
      // Recorded aside: record.mjs escapes what looks like a key only after a clean run, so
      // nothing reaches the upload from a run that failed or was cut off.
      const aside = join(temp, "recorded", unit, name);
      mkdirSync(aside, { recursive: true });
      const log = join(out, `${unit.replace("/", "-")}-${name}.log`);
      const started = Date.now();
      const code = await record(join(fixtures, script), join(aside, `${name}.full.json`), seed, log, options);
      say(`${unit}/${name}: exit ${code}, ${Math.round((Date.now() - started) / 1000)} s`);
      for (const line of readFixtureText(log).split("\n").filter((l) => l.startsWith("PROBE"))) console.log(line);
      const full = join(to, `${name}.full.json`);
      if (code === 0) cpSync(aside, to, { recursive: true });
      if (code === 0 && options.whole) say(`  recorded whole`);
      else if (code === 0 && existsFixture(full)) differing(full, join(fixtures, `${name}.json`), join(to, `${name}.windows.json`), options.ops);
      else console.log(readFixtureText(log).split("\n").slice(-30).join("\n"));
    } catch (error) {
      say(`${unit}/${name}: ${error.message}`);
    }
  }
}
if (existsSync(called)) say(`a recorder called a stand-in CLI:\n${readFixtureText(called)}`);
// Also into the job's log, for a reader who can fetch a log but not an artifact.
if (process.env.GITHUB_ACTIONS && existsSync(out)) {
  for (const file of readdirSync(out, { recursive: true })) {
    if (!/summary\.txt$|\.windows\.json(\.zst)?$|\.leaked\.txt$|(sb-testkit|F1-DIFF|sb-devtools)\/.*\.full\.json(\.zst)?$/.test(file.split(sep).join("/"))) continue;
    const text = readFileSync(join(out, file)).toString("base64");
    console.log(`=== recording ${file.split(sep).join("/")}`);
    for (let at = 0; at < text.length; at += 200) console.log(`+${text.slice(at, at + 200)}`);
    console.log("=== end of recording");
  }
}
try {
  rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
} catch (error) {
  console.log(`left behind: ${error.message}`);
}
