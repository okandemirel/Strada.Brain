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

/** Fixture folder, recording script, fixture name, seed of the held-out inputs, time zone. */
const RECORDERS = [
  ["sb-workspace/W4-WS1", "record.ts", "cases"],
  ["sb-workspace/W4-WS1", "record.ts", "heldout", "90210"],
  // W4-VER2's heldout.json: the seed it was drawn with is not written down.
  ["sb-verify/W4-VER2", "record.ts", "cases"],
  ["sb-verify/W4-VER2", "record-review.ts", "review"],
  ["sb-verify/W4-VER3", "record.ts", "cases"],
  ["sb-verify/W4-VER3", "record.ts", "heldout", "90211"],
  ["sb-verify/W4-VER3", "check.ts", "check"],
  ["sb-app", "record-preset.ts", "preset"],
  // Reports, verdicts and reported paths that name the system's.
  ["sb-app/W10-BOOT1", "record-check.ts", "check"],
  ["sb-app/W10-BOOT3", "record-finalization.ts", "finalization"],
  ["sb-app/W10-BOOT3", "record.ts", "verdicts"],
  ["sb-app/W10-BOOT3", "heldout.ts", "heldout"],
  // A `.env` laid over an environment.
  ["sb-app/W10-ENV1", "heldout.ts", "heldout"],
  // Log lines end as the system's do, and the rotation counts their bytes.
  ["sb-log", "record-logger.ts", "logger", undefined, "America/St_Johns"],
  // The root commands as processes.
  ["sb-app/W10-SWT1", "record.ts", "root"],
  // `path.join` names the folders of the commands' reports.
  ["sb-app/W10-CLI1", "record.ts", "cli"],
  ["sb-app/W10-CLI1", "held-out-record.ts", "held-out"],
  ["sb-app/W10-SET1", "record-doctor.ts", "doctor"],
  ["sb-app/W10-SET1", "record-wizard.ts", "wizard"],
  ["sb-app/W10-SET1", "heldout-doctor.ts", "heldout-doctor"],
  ["sb-app/W10-SET1", "heldout-wizard.ts", "heldout-wizard"],
  // The updater's runs name the paths of their installs.
  ["sb-app/W10-UPD1", "record-updater.ts", "updater"],
  ["sb-app/W10-UPD1", "record-around.ts", "around"],
  ["sb-app/W10-UPD1", "record-system.ts", "system"],
  ["sb-app/F1-DIFF", "record-version.ts", "version"],
  // How the updater's backup holds links, and the exit codes the supervisor reads.
  ["sb-app/W10-WIN3", "record-copy-links.ts", "copy-links"],
  ["sb-app/W10-WIN3", "record-exit-codes.ts", "exit-codes"],
  // The chat commands that run a shell.
  ["sb-tasks/W8-TSK3", "record-world.ts", "world"],
  ["sb-tasks/W8-TSK3", "record-world.ts", "held"],
  // The tasks', the delegation's and the campaign's worlds, which hold paths.
  ["sb-tasks/W8-TSK1", "record-world.ts", "world"],
  ["sb-tasks/W8-TSK2", "record-world.ts", "world"],
  ["sb-orchestrate/W8-DEL1", "record-delegation-providers.ts", "providers"],
  ["sb-campaign/W9-CAM2", "record-manager.ts", "manager"],
  ["sb-campaign/W9-CAM2", "record-modules.ts", "modules"],
  ["sb-campaign/W9-CAM3", "record-held-out.ts", "held-out"],
  ["sb-campaign/W9-CAM3", "record-settle.ts", "settle"],
  ["sb-campaign/W9-CAM4", "record.ts", "part3"],
  ["sb-campaign/W9-CAM4", "record-held-out.ts", "held-out"],
  ["sb-campaign/W9-CAM5", "record-part4.ts", "part4"],
  ["sb-campaign/W9-CAMT1", "record-held-out.ts", "held-out"],
  ["sb-campaign/W9-CAMT3", "record-held-out.ts", "held-out"],
  ["sb-campaign/W9-CAMT3", "record-failed-builds.ts", "failed-builds"],
  // The deployment's worlds run `sh` scripts, which Windows cannot start.
  ["sb-daemon/W9-DMN4", "deploy.ts", "deploy"],
  ["sb-daemon/W9-DMN4", "deploy.ts", "system", "system"],
  ["sb-daemon/W9-DMN4", "deploy.ts", "edges", "edges"],
];
/** Each program's own limit, so that one that hangs is named and the others still run. */
const LIMIT = 420_000;
/** The command line's worlds are a process each, near two thousand of them. */
const LONGER = { "sb-app/W10-CLI1": 1_500_000 };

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
  const root = process.env.SystemRoot;
  const system = root === undefined ? [] : [join(root, "System32"), root];
  // Git's own tools: beside `cmd` or `bin`, or two levels up from `mingw64/bin`.
  const tools = git === undefined ? undefined : [join(git, "..", "usr", "bin"), join(git, "..", "..", "usr", "bin")].find((dir) => existsSync(join(dir, "sh.exe")));
  // The shim a recorder lays beside a `sh` stand-in, as the ports' tests do.
  if (tools !== undefined) {
    const named = join(temp, "sh.path");
    writeFileSync(named, join(tools, "sh.exe"));
    const shim = join(temp, "shim.exe");
    const source = join(repository, "rust/crates/sb-app/tests/win_fakes/sh.rs");
    const built = spawnSync("rustc", ["--edition", "2024", "-o", shim, source], { env: { ...process.env, SB_SH_PATH: named }, stdio: "inherit" });
    if (built.status === 0) setEnv("SB_SH_SHIM", shim);
    else say("the sh shim was not built: the recorders' sh stand-ins cannot be started");
  }
  setEnv("PATH", [stubs, dirname(process.execPath), git, ...system, tools].filter(Boolean).join(delimiter));
  setEnv("TEMP", temp);
  setEnv("TMP", temp);
  // The worlds that work in `/tmp`, which a drive does not have of its own.
  mkdirSync("/tmp", { recursive: true });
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

function record(script, full, seed, log, tz, limit = LIMIT) {
  return new Promise((done) => {
    const file = openSync(log, "w");
    const child = spawn(process.execPath, [join(repository, "rust/crates/sb-replay/node/record.mjs"), script, full, ...(tz === undefined ? [] : ["--tz", tz])], {
      cwd: repository,
      env: seed === undefined ? env : { ...env, SB_SEED: seed },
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
    }, limit);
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
const drives = (line) => new Set(plain(line).match(/(?<![a-z])[a-z]:\/[^"' ]*/g));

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
function differing(full, base, to) {
  const text = readFixtureText(full);
  const before = lines(readFixtureText(base));
  // A recording that is one document, not a line a case, is laid whole.
  if (before.size === 0) {
    const old = readFixtureText(base);
    if (isDeepStrictEqual(JSON.parse(text), JSON.parse(old))) return say("  the same here as on Linux");
    const given = drives(old);
    const names = machine.some((dir) => plain(text).includes(dir)) || [...drives(text)].some((path) => !given.has(path));
    if (!names) writeFixture(to, text);
    return say(`  differs here${names ? ", LEFT OUT, naming a folder or drive of this machine" : ""}`);
  }
  const kept = [];
  const leaked = [];
  const unknown = [];
  for (const [name, line] of lines(text)) {
    const old = before.get(name);
    if (old === undefined) unknown.push(name);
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
  // Where: what stands around the first drive-rooted path, which a runner's log may show.
  for (const [name, line] of leaked.slice(0, 2)) {
    const at = line.search(/(?<![a-zA-Z])[a-zA-Z]:[\\/]/);
    say(`    ${name}: ${at < 0 ? "a machine folder without a drive" : line.slice(Math.max(0, at - 80), at + 120)}`);
  }
  const here = lines(text);
  const missing = [...before.keys()].filter((name) => !here.has(name));
  if (missing.length > 0) say(`  not recorded here: ${missing.join(" ")}`);
  if (unknown.length > 0) say(`  not in the fixture: ${unknown.join(" ")}`);
}

if (!windows || linksWork()) {
  for (const [unit, script, name, seed, tz] of RECORDERS.filter((r) => r[0] === "sb-app/W10-CLI1")) {
    try {
      const fixtures = join(repository, "rust/fixtures", unit);
      const to = join(out, "rust/fixtures", unit);
      // Recorded aside: record.mjs escapes what looks like a key only after a clean run, so
      // nothing reaches the upload from a run that failed or was cut off.
      const aside = join(temp, "recorded", unit, name);
      mkdirSync(aside, { recursive: true });
      const log = join(out, `${unit.replace("/", "-")}-${name}.log`);
      const started = Date.now();
      const code = await record(join(fixtures, script), join(aside, `${name}.full.json`), seed, log, tz, LONGER[unit]);
      say(`${unit}/${name}: exit ${code}, ${Math.round((Date.now() - started) / 1000)} s`);
      const full = join(to, `${name}.full.json`);
      if (code === 0) cpSync(aside, to, { recursive: true });
      if (code === 0 && existsFixture(full)) differing(full, join(fixtures, `${name}.json`), join(to, `${name}.windows.json`));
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
    if (!/summary\.txt$|\.windows\.json(\.zst)?$/.test(file)) continue;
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
