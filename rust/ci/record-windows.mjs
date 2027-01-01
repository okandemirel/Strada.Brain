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
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, openSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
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
];
/** Each program's own limit, so that one that hangs is named and the others still run. */
const LIMIT = 420_000;

const windows = process.platform === "win32";
const repository = resolve(fileURLToPath(new URL("../../", import.meta.url)));
const out = resolve(process.argv[2] ?? "");
if (process.argv[2] === undefined) throw new Error("usage: record-windows.mjs <out folder>");
mkdirSync(out, { recursive: true });
const say = (line) => {
  console.log(line);
  appendFileSync(join(out, "summary.txt"), `${line}\n`);
};

const env = { ...process.env };
delete env.SB_SEED;
const temp = realpathSync.native(mkdtempSync(join(env.RUNNER_TEMP ?? tmpdir(), "rec-")));
if (windows) {
  // Long names, and no program of the runner's but node, git and the system's own: a recorder
  // that misses a fake must not find a real `gh` or `npm`.
  const git = spawnSync("where", ["git"], { encoding: "utf8" }).stdout.split(/\r?\n/)[0];
  for (const key of Object.keys(env)) if (key.toUpperCase() === "PATH") delete env[key];
  env.PATH = [dirname(process.execPath), dirname(git), join(env.SystemRoot, "System32"), env.SystemRoot].join(delimiter);
  env.TEMP = env.TMP = temp;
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
const machine = [temp, env.RUNNER_TEMP, env.GITHUB_WORKSPACE, repository, env.USERPROFILE, homedir(), "sb-replay-"]
  .filter((dir) => dir !== undefined && dir.length > 5)
  .map(plain);

function record(script, full, seed, log) {
  return new Promise((done) => {
    const file = openSync(log, "w");
    const child = spawn(process.execPath, [join(repository, "rust/crates/sb-replay/node/record.mjs"), script, full], {
      cwd: repository,
      env: seed === undefined ? env : { ...env, SB_SEED: seed },
      stdio: ["ignore", file, file],
      detached: !windows,
    });
    // The whole tree: record.mjs runs the script as its child.
    const timer = setTimeout(() => {
      if (windows) spawnSync("taskkill", ["/F", "/T", "/PID", String(child.pid)]);
      else process.kill(-child.pid, "SIGKILL");
    }, LIMIT);
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      done(code ?? signal);
    });
  });
}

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
  const kept = [];
  const leaked = [];
  const unknown = [];
  for (const [name, line] of lines(text)) {
    const old = before.get(name);
    if (old === undefined) unknown.push(name);
    else if (!isDeepStrictEqual(JSON.parse(line), JSON.parse(old))) {
      (machine.some((dir) => plain(line).includes(dir)) ? leaked : kept).push([name, line]);
    }
  }
  if (kept.length > 0) {
    const { unit } = JSON.parse(text);
    writeFixture(to, `{"unit":${JSON.stringify(unit)},"cases":[\n${kept.map(([, line]) => line).join(",\n")}\n]}\n`);
  }
  say(`  ${before.size} cases recorded on Linux, ${kept.length} differ here`);
  if (leaked.length > 0) say(`  LEFT OUT, naming a folder of this machine: ${leaked.map(([name]) => name).join(" ")}`);
  if (unknown.length > 0) say(`  not in the fixture: ${unknown.join(" ")}`);
}

if (!windows || linksWork()) {
  for (const [unit, script, name, seed] of RECORDERS) {
    const fixtures = join(repository, "rust/fixtures", unit);
    const to = join(out, "rust/fixtures", unit);
    mkdirSync(to, { recursive: true });
    const full = join(to, `${name}.full.json`);
    const log = join(out, `${unit.replace("/", "-")}-${name}.log`);
    const started = Date.now();
    const code = await record(join(fixtures, script), full, seed, log);
    say(`${unit}/${name}: exit ${code}, ${Math.round((Date.now() - started) / 1000)} s`);
    try {
      if (code === 0 && existsFixture(full)) differing(full, join(fixtures, `${name}.json`), join(to, `${name}.windows.json`));
      else console.log(readFixtureText(log).split("\n").slice(-30).join("\n"));
    } catch (error) {
      say(`  not compared: ${error.message}`);
    }
  }
}
rmSync(temp, { recursive: true, force: true, maxRetries: 3 });
