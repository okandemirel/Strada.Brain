// The original's updater at its edges: what stands where it writes, locks of every kind, links in
// the copied package, git's odd output, delayed commands under a clock of our own, and the real
// runner over fake `git` and `npm` programs. Logs, notices, kills and the tree left are kept.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { AutoUpdater, spawnWithTimeout } from "../../../../src/core/auto-updater.js";
import { ChannelActivityRegistry } from "../../../../src/core/channel-activity-registry.js";
import { installLockPath } from "../../../../src/core/runtime-lock.js";
import { readProcessBootStart } from "../../../../src/core/process-start-time.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

type Step =
  | { t: "file"; p: string; c: string; m?: number }
  | { t: "dir"; p: string; m?: number }
  | { t: "link"; p: string; to: string }
  | { t: "rm"; p: string }
  /** The lock under the state root `state` for the install `p`. */
  | { t: "lock"; p: string; c: string };
interface Answer { match: string; ok?: string; err?: string; delay?: number; steps?: Step[] }
interface Scenario {
  install: string;
  setup: Step[];
  /** Absent: the updater finds it from the environment. */
  state?: string;
  global?: string;
  /** Absent: commands are really run, along a `PATH` that starts with the root's `bin`. */
  answers?: Answer[];
  config?: Record<string, unknown>;
  env?: Record<string, string>;
  health?: string;
  realHealth?: boolean;
  daemon?: boolean;
  runtimes?: { pid: number; command: string; cwd: string | null }[];
  ops: (string | [string, unknown])[];
}

const NOW = 1_790_000_000_000;
const real = { setTimeout, setInterval, clearTimeout, clearInterval, now: Date.now };
let clock = 0;
let sequence = 0;
let timers: { id: number; due: number; every?: number; run: () => void }[] = [];
const flush = async (): Promise<void> => {
  for (let i = 0; i < 4; i += 1) await new Promise((done) => setImmediate(done));
};
async function advance(ms: number): Promise<void> {
  const end = clock + ms;
  await flush();
  for (;;) {
    const next = timers.filter((t) => t.due <= end).sort((a, b) => a.due - b.due || a.id - b.id)[0];
    if (!next) break;
    clock = next.due;
    if (next.every === undefined) timers = timers.filter((t) => t !== next);
    else next.due += next.every;
    next.run();
    await flush();
  }
  clock = end;
}
function fakeTime(on: boolean): void {
  timers = [];
  clock = 0;
  if (!on) {
    Object.assign(globalThis, { setTimeout: real.setTimeout, setInterval: real.setInterval, clearTimeout: real.clearTimeout, clearInterval: real.clearInterval });
    Date.now = real.now;
    return;
  }
  const add = (run: () => void, ms: number, every?: number) => {
    const wait = ms >= 1 && ms <= 2 ** 31 - 1 ? Math.trunc(ms) : 1;
    const id = (sequence += 1);
    timers.push({ id, due: clock + wait, ...(every === undefined ? {} : { every: wait }), run });
    return { id, unref() {} };
  };
  const drop = (handle?: { id: number }) => void (timers = timers.filter((t) => t.id !== handle?.id));
  Object.assign(globalThis, {
    setTimeout: (run: () => void, ms: number) => add(run, ms),
    setInterval: (run: () => void, ms: number) => add(run, ms, ms),
    clearTimeout: drop,
    clearInterval: drop,
  });
  Date.now = () => NOW + clock;
}

const signal = process.kill.bind(process);
let kills: string[] = [];
process.kill = ((pid: number, sig?: string | number) => {
  if (sig === 0) return signal(pid, 0);
  kills.push(`${String(sig)} at ${clock}`);
  return true;
}) as typeof process.kill;

const boot = readProcessBootStart(process.pid) ?? "none";
let logDir = "";
let base = NOW;
/** What times are rounded to: a real run takes a moment. */
let unit = 1000;
/** `@NOW-5@`, `@PID@`, `@BOOT@` and `@ROOT@` in what a step writes. */
const fill = (text: string, root: string) =>
  text
    .replaceAll("@ROOT@", root)
    .replaceAll("@PID@", String(process.pid))
    .replaceAll("@BOOT@", boot)
    .replace(/@NOW([+-]\d+)?@/g, (_, by) => String(base + Number(by ?? 0)));

function mask(text: string, root: string): string {
  const rel = (at: number) => `T${Math.round((at - base) / unit)}`;
  return text
    .split(root).join("$S")
    .split(process.cwd()).join("$C")
    .replace(/locks\/[0-9a-f]{16}/g, "locks/H")
    .replace(/"startTime":\s*[\d.]+/g, '"startTime":"S"')
    .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, (iso) => rel(Date.parse(iso)))
    .replace(/(?<!\d)1\d{12}(?!\d)/g, (n) => rel(Number(n)))
    .replaceAll(`PID ${process.pid}`, "PID P")
    .replace(/"pid":\s*\d+/g, '"pid":"P"')
    .replace(/"pid":(\[|" ?)\d+/g, '"pid":$1P')
    .replace(/"bootStart":\s*"[^"]*"/g, '"bootStart":"B"')
    .replace(/"token":\s*"[^"]*"/g, '"token":"K"');
}
const keyed = (rel: string) => rel.replace(/[0-9a-f]{16,}/g, "H").replace(/\.\d+\.tmp$/, ".P.tmp");

function apply(steps: Step[], root: string): void {
  for (const step of steps) {
    const full = step.t === "lock" ? installLockPath(path.join(root, "state"), path.join(root, step.p), "update") : path.join(root, step.p);
    if (step.t !== "rm") fs.mkdirSync(path.dirname(full), { recursive: true });
    if (step.t === "file" || step.t === "lock") fs.writeFileSync(full, fill(step.c, root));
    else if (step.t === "dir") fs.mkdirSync(full, { recursive: true });
    else if (step.t === "link") fs.symlinkSync(fill(step.to, root), full);
    else fs.rmSync(full, { recursive: true, force: true });
    if ((step.t === "file" || step.t === "dir") && step.m !== undefined) fs.chmodSync(full, step.m);
  }
}

function tree(dir: string, rel: string, root: string, out: string[]): void {
  for (const name of fs.readdirSync(dir).sort()) {
    const full = path.join(dir, name);
    const at = rel ? `${rel}/${name}` : name;
    const found = fs.lstatSync(full);
    const mode = (found.mode & 0o7777).toString(8);
    if (found.isSymbolicLink()) out.push(`${keyed(at)} -> ${mask(fs.readlinkSync(full), root)}`);
    else if (found.isDirectory()) {
      out.push(`${keyed(at)}/ ${mode}`);
      tree(full, at, root, out);
    } else if (found.isFile()) out.push(`${keyed(at)} ${mode} ${mask(fs.readFileSync(full, "utf-8"), root)}`);
    else out.push(`${keyed(at)} other`);
  }
}

async function run(s: Scenario) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "edge-")));
  const scripted = s.answers !== undefined;
  fakeTime(scripted);
  base = Date.now();
  unit = scripted ? 1000 : 60_000;
  kills = [];
  apply(s.setup, root);
  const names = Object.keys(s.env ?? {});
  for (const name of names) process.env[name] = fill(s.env![name]!, root);
  const [usualPath, usualNode] = [process.env["PATH"], process.execPath];
  if (!scripted) {
    process.env["PATH"] = `${root}/bin:/usr/bin:/bin`;
    process.execPath = `${root}/bin/node`;
  }
  const calls: string[] = [];
  const answers = (s.answers ?? []).map((a) => ({ ...a }));
  const registry = new ChannelActivityRegistry(0);
  let running = false;
  const updater = new AutoUpdater(
    { autoUpdate: { enabled: true, intervalHours: 4, idleTimeoutMin: 5, channel: "stable", notify: true, autoRestart: false, ...s.config } as never },
    registry,
    { hasRunningTasks: () => running },
    {
      installRoot: path.join(root, s.install),
      ...(s.state === undefined ? {} : { stateRoot: path.join(root, s.state) }),
      ...(scripted
        ? {
            globalNpmRootResolver: () => (s.global === undefined ? null : path.join(root, s.global)),
            commandRunner: async (cmd: string, args: string[], timeoutMs: number, cwd?: string) => {
              const line = `${cmd} ${args.join(" ")}`;
              calls.push(mask(`${clock} ${line} | ${timeoutMs} | ${cwd ?? "-"}`, root));
              const found = answers.findIndex((a) => line.includes(a.match));
              if (found < 0) return "";
              const answer = answers[found]!;
              if (answers.some((a, i) => i > found && a.match === answer.match)) answers.splice(found, 1);
              if (answer.delay !== undefined) await new Promise<void>((done) => void setTimeout(done, answer.delay));
              apply(answer.steps ?? [], root);
              if (answer.err !== undefined) throw new Error(answer.err);
              return fill(answer.ok ?? "", root);
            },
          }
        : {}),
      ...(s.realHealth ? {} : { healthChecker: async () => { if (s.health !== undefined) throw new Error(s.health); } }),
      isDaemonProcess: () => s.daemon === true,
      ...(s.runtimes ? { runtimeInspector: async () => s.runtimes! } : {}),
    } as never,
  );
  const notices: string[] = [];
  updater.setNotifyFn((msg) => notices.push(`${scripted ? clock : "-"} ${mask(msg, root)}`));
  const last = getLogRingBuffer().at(-1);
  const results: unknown[] = [];
  const shown = (value: unknown) => mask(JSON.stringify(value ?? null), root);
  const threw = (error: unknown) => ({ threw: mask(String((error as Error).message), root) });
  const acts: Record<string, () => unknown> = {
    check: () => updater.checkForUpdate(),
    update: () => updater.performUpdate(),
    tick: () => updater.requestImmediateCheck(),
    notice: () => updater.getPostUpdateNotice(),
    inspect: () => updater.inspectLocalRuntimes(),
    init: () => updater.init(),
    schedule: () => updater.scheduleChecks(),
    shutdown: () => updater.shutdown(),
    acquire: () => updater.acquireLock(),
    release: () => updater.releaseLock(),
    lockedOut: () => updater.wasLockedOut(),
    records: () => updater.getUpdateRecordsRoot(),
    method: () => updater.detectInstallMethod(),
    chat: () => registry.recordActivity("web", "chat"),
  };
  for (const op of s.ops) {
    const [name, argument] = typeof op === "string" ? [op, undefined] : op;
    if (name === "advance") await advance(argument as number);
    else if (name === "busy") running = argument as boolean;
    else if (name === "do") apply(argument as Step[], root);
    else if (name === "start") {
      // Not waited for: what it came to is kept when it comes.
      const slot = results.push("unsettled") - 1;
      void Promise.resolve(acts[argument as string]!()).then(
        (value) => void (results[slot] = shown(value)),
        (error) => void (results[slot] = threw(error)),
      );
    } else {
      try {
        const made = acts[name === "quiet" ? (argument as string) : name]!();
        const value = made instanceof Promise ? await made : made;
        // A version that is not text is handed on as its text by the port: only what it does is kept.
        if (name !== "quiet") results.push(shown(value));
      } catch (error) {
        results.push(threw(error));
      }
    }
  }
  updater.shutdown();
  if (scripted) await flush();
  const buffer = getLogRingBuffer();
  const logs = buffer
    .slice(last === undefined ? 0 : buffer.lastIndexOf(last) + 1)
    .map((e) => mask(`${e.level} ${e.message} ${JSON.stringify(e.meta ?? null)}`, root));
  const left: string[] = [];
  tree(root, "", root, left);
  process.env["PATH"] = usualPath;
  process.execPath = usualNode;
  for (const name of names) delete process.env[name];
  fakeTime(false);
  fs.rmSync(root, { recursive: true, force: true });
  return { calls, results, notices, kills, logs, left };
}

logDir = fs.mkdtempSync(path.join(os.tmpdir(), "log-"));
createLogger("info", path.join(logDir, "log.txt"));
const record = recorder("sb-app/edges");
const see = async (name: string, s: Scenario) => record.caseAsync(name, "updater", s, () => run(s));
const file = (p: string, c: string, m?: number): Step => ({ t: "file", p, c, ...(m === undefined ? {} : { m }) });
const dir = (p: string, m?: number): Step => ({ t: "dir", p, ...(m === undefined ? {} : { m }) });
const link = (p: string, to: string): Step => ({ t: "link", p, to });
const pkg = (version: unknown, extra: Record<string, unknown> = {}) => JSON.stringify({ name: "strada-brain", version, ...extra });

// ---- locks ----
const lockOps = ["acquire", "lockedOut", "release", "lockedOut"];
const plainLock: Scenario = { install: "inst", state: "state", setup: [dir("inst/.git")], answers: [], ops: lockOps };
const bodies: Record<string, string> = {
  "own pid and boot": '{"pid":@PID@,"timestamp":1,"bootStart":"@BOOT@"}',
  "own pid, other boot": '{"pid":@PID@,"timestamp":@NOW@,"bootStart":"1"}',
  "own pid, boot not text": '{"pid":@PID@,"timestamp":@NOW@,"bootStart":7}',
  "own pid, other start": '{"pid":@PID@,"timestamp":@NOW@,"startTime":5}',
  "own pid, start not a number": '{"pid":@PID@,"timestamp":@NOW-1000@,"startTime":"5"}',
  "own pid, no timestamp": '{"pid":@PID@}',
  "own pid, text timestamp": '{"pid":@PID@,"timestamp":"12"}',
  "own pid, null timestamp": '{"pid":@PID@,"timestamp":null}',
  "just inside the age": '{"pid":@PID@,"timestamp":@NOW-6600000@}',
  "just past the age": '{"pid":@PID@,"timestamp":@NOW-6600001@}',
  "text pid": '{"pid":" @PID@","timestamp":@NOW@}',
  "text pid and boot": '{"pid":"@PID@","timestamp":1,"bootStart":"@BOOT@"}',
  "pid in a list": '{"pid":[@PID@],"timestamp":@NOW@}',
  "pid zero": '{"pid":0,"timestamp":@NOW@}',
  "pid empty text": '{"pid":"","timestamp":@NOW@}',
  "pid true": '{"pid":true,"timestamp":@NOW@}',
  "pid false": '{"pid":false,"timestamp":@NOW@}',
  "pid null": '{"pid":null,"timestamp":@NOW@}',
  "pid missing": '{"timestamp":@NOW@}',
  "pid fraction": '{"pid":1.5,"timestamp":@NOW@}',
  "pid huge": '{"pid":4294967297,"timestamp":@NOW@}',
  "pid object": '{"pid":{},"timestamp":@NOW@}',
  "pid empty list": '{"pid":[],"timestamp":@NOW@}',
  "a number": "5", "null": "null", "a list": "[1]", "empty": "", "text": '"x"',
};
for (const [label, body] of Object.entries(bodies)) {
  await see(`legacy lock ${label}`, { ...plainLock, setup: [dir("inst/.git"), file("inst/.strada-update.lock", body)] });
}
for (const [label, body] of Object.entries(bodies)) {
  await see(`state lock ${label}`, { ...plainLock, setup: [dir("inst/.git"), { t: "lock", p: "inst", c: body }] });
}
await see("state lock and update", { ...plainLock, setup: [dir("inst/.git"), { t: "lock", p: "inst", c: bodies["own pid and boot"]! }], ops: ["update", "lockedOut"] });
await see("both locks stale", { ...plainLock, setup: [dir("inst/.git"), { t: "lock", p: "inst", c: "" }, file("inst/.strada-update.lock", "")] });
await see("another install's lock", { ...plainLock, setup: [dir("inst/.git"), { t: "lock", p: "inst2", c: bodies["own pid and boot"]! }] });
await see("legacy lock is a folder", { ...plainLock, setup: [dir("inst/.git"), dir("inst/.strada-update.lock")] });
await see("legacy lock links to nothing", { ...plainLock, setup: [dir("inst/.git"), link("inst/.strada-update.lock", "gone")] });
await see("legacy lock links to a live one", {
  ...plainLock,
  setup: [dir("inst/.git"), file("other", bodies["own pid and boot"]!), link("inst/.strada-update.lock", "../other")],
});
await see("no install root", { ...plainLock, setup: [] });
await see("install root is a file", { ...plainLock, setup: [file("inst", "x")] });
await see("state root is a file", { ...plainLock, setup: [dir("inst/.git"), file("state", "x")], ops: ["acquire", "update", "lockedOut"] });
await see("state folder is a file", { ...plainLock, setup: [dir("inst/.git"), file("state/.strada", "x")] });
await see("locks folder is a file", { ...plainLock, setup: [dir("inst/.git"), file("state/.strada/locks", "x")] });
await see("locks folder links to nothing", { ...plainLock, setup: [dir("inst/.git"), dir("state/.strada"), link("state/.strada/locks", "gone")] });
await see("taken twice by one updater", { ...plainLock, ops: ["acquire", "acquire", "lockedOut", "release", "acquire"] });
await see("lock replaced before release", {
  ...plainLock,
  ops: ["acquire", ["do", [file("inst/.strada-update.lock", "theirs")]], "release"],
});
await see("state root from the environment", {
  install: "g/lib/node_modules/strada-brain",
  global: "g/lib/node_modules",
  setup: [file("g/lib/node_modules/strada-brain/package.json", pkg("1.0.0"))],
  env: { STRADA_HOME: "@ROOT@/home" },
  answers: [],
  ops: ["records", "method", "acquire", "release"],
});

// ---- the copied package and its way back ----
const owner = "owner";
const inst = "owner/node_modules/strada-brain";
const localBase: Step[] = [file("owner/package.json", '{"dependencies":{}}'), file(`${inst}/package.json`, pkg("1.0.0"))];
const localAnswers: Answer[] = [
  { match: "view strada-brain@", ok: "1.1.0\n" },
  { match: "install strada-brain@", steps: [file(`${inst}/package.json`, pkg("1.1.0")), file(`${inst}/new.txt`, "new")] },
];
const local: Scenario = { install: inst, state: "state", setup: localBase, answers: localAnswers, ops: ["update"] };
const shapes: Record<string, Step[]> = {
  "modes": [file(`${inst}/bin/run.sh`, "#!", 0o755), file(`${inst}/ro.txt`, "r", 0o444), dir(`${inst}/closed`, 0o700), dir(`${inst}/empty`)],
  "closed package": [dir(inst, 0o750)],
  "relative link to a file": [link(`${inst}/l`, "package.json")],
  "relative link below": [file(`${inst}/a/b/f`, "f"), link(`${inst}/a/b/up`, "../../package.json")],
  "link to a folder": [file(`${inst}/lib/x`, "x"), link(`${inst}/current`, "lib")],
  "absolute link": [file("far/x", "x"), link(`${inst}/far`, "@ROOT@/far")],
  "link out": [link(`${inst}/node_modules/.bin/tool`, "../../../../package.json")],
  "link to nothing": [link(`${inst}/dangling`, "gone/away")],
  "link up the tree": [link(`${inst}/a/self`, "..")],
  "link to the package itself": [link(`${inst}/self`, ".")],
  "link with dots": [dir(`${inst}/x`), link(`${inst}/dotted`, "./x/../package.json")],
  "link through a link": [file(`${inst}/one/f`, "f"), link(`${inst}/two`, "one"), link(`${inst}/three`, "two/f")],
  "link by a linked folder to nothing": [dir(`${inst}/one`), link(`${inst}/two`, "one"), link(`${inst}/three`, "two/gone/../f")],
  "link above a linked folder": [dir(`${inst}/one/deep`), file(`${inst}/one/f`, "f"), link(`${inst}/two`, "one/deep"), link(`${inst}/three`, "two/../f")],
  "absolute link through a link": [file(`${inst}/one/f`, "f"), link(`${inst}/two`, "one"), link(`${inst}/three`, `@ROOT@/${inst}/two/f`)],
  "link in a linked folder": [file("far/f", "f"), link("far/l", "f"), link(`${inst}/far`, "../../../far")],
  "link to a link outside": [file("far/f", "f"), link("far/l", "f"), link(`${inst}/far`, "../../../far/l")],
  "links to nothing, each its own way": [
    link(`${inst}/a`, "gone/"), link(`${inst}/b`, "gone/.."), link(`${inst}/c`, "gone/."), link(`${inst}/d`, "gone//x/./y/../z"), link(`${inst}/e`, "/no/such/../where"),
    link(`${inst}/f`, "package.json/../gone"), link(`${inst}/g`, "a"), link(`${inst}/h`, "a/more"), link(`${inst}/i`, "é gone"),
  ],
  "link below a file": [link(`${inst}/a`, "package.json/x")],
  "link with a slash at its end": [dir(`${inst}/x`), link(`${inst}/a`, "x/")],
  "link to its own folder from below": [dir(`${inst}/x/y`), link(`${inst}/x/y/a`, "../..")],
  "backups in the way": [
    file("owner/.strada-update-backup-package.json", "old"), file("owner/.strada-update-backup-package-lock.json", "old"),
    file("owner/.strada-update-backup-node_modules/stale", "old"),
  ],
  "lock backup without a lockfile": [file("owner/.strada-update-backup-package-lock.json", "stale lock")],
  "package backup is a folder": [dir("owner/.strada-update-backup-package.json/x")],
  "lock backup is a folder": [file("owner/package-lock.json", "{}"), dir("owner/.strada-update-backup-package-lock.json")],
  "modules backup is a file": [file("owner/.strada-update-backup-node_modules", "f")],
  "modules backup links away": [file("far/keep", "k"), link("owner/.strada-update-backup-node_modules", "../far")],
  "lockfile": [file("owner/package-lock.json", '{"lockfileVersion":3}', 0o600)],
  "manifest links away": [file("shared.json", "{}"), { t: "rm", p: "owner/package.json" }, link("owner/package.json", "../shared.json")],
};
for (const [label, steps] of Object.entries(shapes)) {
  const setup = [...localBase, ...steps];
  await see(`copy ${label}`, { ...local, setup });
  await see(`copy ${label}, back`, { ...local, setup, health: "no boot" });
  // What the backup holds while the install runs.
  await see(`copy ${label}, kept`, {
    ...local,
    setup,
    answers: [localAnswers[0]!, { match: "install strada-brain@", steps: [{ t: "rm", p: "owner/package.json" }, dir("owner/package.json/taken")], err: "no install" }],
    config: { channel: "latest" },
  });
}
await see("package is linked into the project", {
  ...local,
  setup: [file("owner/package.json", "{}"), file("src/package.json", pkg("1.0.0")), link(inst, "../../src")],
  health: "no boot",
});
await see("package is linked into the project, updated", {
  ...local,
  setup: [file("owner/package.json", "{}"), file("src/package.json", pkg("1.0.0")), link(inst, "../../src")],
});
await see("package gone after the install", {
  ...local,
  answers: [localAnswers[0]!, { match: "install strada-brain@", steps: [{ t: "rm", p: inst }] }],
  health: "no boot",
});
await see("modules folder gone after the install", {
  ...local,
  answers: [localAnswers[0]!, { match: "install strada-brain@", steps: [{ t: "rm", p: "owner/node_modules" }] }],
  health: "no boot",
});
await see("rollback's own install fails", {
  ...local,
  answers: [...localAnswers, { match: "npm install", err: `npm exited with code 1: ${"e".repeat(700)}` }],
  health: "no boot",
});
await see("no owner", { ...local, setup: [file(`${inst}/package.json`, pkg("1.0.0"))] });
await see("a plain project", { ...local, install: "plain", setup: [file("plain/package.json", pkg("1.0.0"))], health: "no boot" });
await see("nested node_modules", {
  ...local,
  install: "owner/node_modules/other/node_modules/strada-brain",
  setup: [file("owner/package.json", "{}"), file("owner/node_modules/other/package.json", "{}"), file("owner/node_modules/other/node_modules/strada-brain/package.json", pkg("1.0.0"))],
});
for (const [label, version] of [["a number", 1], ["empty", ""], ["null", null], ["a list", ["1.0.0"]], ["long", "1.0.0-beta.2"], ["words", "one"]] as const) {
  await see(`local version ${label}`, { ...local, setup: [file("owner/package.json", "{}"), file(`${inst}/package.json`, pkg(version))], ops: [["quiet", "check"], "update", ["quiet", "tick"]] });
}
for (const [label, listed] of [
  ["a version", '{"dependencies":{"strada-brain":{"version":"0.9.1"}}}'], ["nothing", "{}"], ["null", "null"], ["empty", '{"dependencies":{"strada-brain":{"version":""}}}'],
  ["a number", '{"dependencies":{"strada-brain":{"version":9}}}'], ["noise", "npm warn\n{}"],
] as const) {
  for (const health of [undefined, "no boot"]) {
    await see(`global list says ${label}${health ? ", back" : ""}`, {
      install: "g/lib/node_modules/strada-brain",
      global: "g/lib/node_modules",
      state: "state",
      setup: [file("g/lib/node_modules/strada-brain/package.json", pkg("1.0.0"))],
      answers: [{ match: "list -g", ok: listed }, { match: "view", ok: "1.1.0" }],
      health,
      ops: ["update", "tick"],
    });
  }
}

// ---- what a checkout lacks ----
const gitAnswers: Answer[] = [
  { match: "--symbolic-full-name", ok: "origin/main\n" },
  { match: "rev-parse HEAD", ok: "aaaaaaaaaaaaaaaa\n" },
  { match: "rev-parse HEAD", ok: "bbbbbbbbbbbbbbbb\n" },
  { match: "rev-parse origin/main", ok: "bbbbbbbbbbbbbbbb\n" },
  { match: "rev-list --count", ok: "2\n" },
  { match: ":package.json", ok: pkg("1.1.0") },
];
const git: Scenario = { install: "inst", state: "state", setup: [dir("inst/.git"), file("inst/package.json", pkg("1.0.0"))], answers: gitAnswers, ops: ["update"] };
const hidden = "inst/node_modules/.package-lock.json";
const lockOf = (packages: unknown) => JSON.stringify({ packages });
const lacks: Record<string, [unknown, unknown, unknown]> = {
  "nothing": [{ "node_modules/a": { version: "1" } }, { "": {}, "node_modules/a": { version: "1" } }, { dependencies: { a: "1" } }],
  "another version": [{ "node_modules/a": { version: "2" } }, { "node_modules/a": { version: "1" } }, {}],
  "an optional one": [{}, { "node_modules/a": { version: "1", optional: true } }, {}],
  "a null one": [{}, { "node_modules/a": null }, {}],
  "a null in place": [{ "node_modules/a": null }, { "node_modules/a": { version: "1" } }, {}],
  "no versions": [{ "node_modules/a": {} }, { "node_modules/a": {} }, {}],
  "a dev one": [{}, {}, { devDependencies: { b: "1" } }],
  "a null for a dependency": [{ "node_modules/b": null }, {}, { dependencies: { b: "1" } }],
  "packages empty text": ["", "", {}],
  "packages as text": ["x", "y", {}],
  "packages as lists": [[1], [2], {}],
  "dependencies as a list": [{}, {}, { dependencies: ["x"] }],
  "manifest null": [{}, {}, null],
  "version objects": [{ "node_modules/a": { version: {} } }, { "node_modules/a": { version: {} } }, {}],
};
for (const [label, [have, want, manifest]] of Object.entries(lacks)) {
  await see(`installed lacks ${label}`, {
    ...git,
    setup: [dir("inst/.git"), file(hidden, lockOf(have)), file("inst/package-lock.json", lockOf(want)), file("inst/package.json", JSON.stringify(manifest)),
      file("inst/web-portal/package.json", "{}"), file("inst/web-portal/package-lock.json", lockOf(want)), file("inst/web-portal/node_modules/.package-lock.json", lockOf(have))],
  });
}

// ---- git's words ----
const status = (text: string): Answer => ({ match: "--untracked-files=no", ok: text });
const statuses: Record<string, string> = {
  "arrows": 'R  a -> b\nR  "x -> y" -> "-> z"\n',
  "arrows that overlap": "R  a -> -> b\n",
  "arrows quoted": '?? "a -> -> b"\n',
  "quotes": ' M "a \\"b\\".txt"\n M "\n M ""\n M "open\n',
  "carriage returns": " M a\r\n M b\r\r\n\r\n   \n",
  "short lines": "M\nMM\nM  \n",
  "many": Array.from({ length: 23 }, (_, i) => ` M f${i}`).join("\n"),
  "five": " M 1\n M 2\n M 3\n M 4\n M 5",
  "six": " M 1\n M 2\n M 3\n M 4\n M 5\n M 6",
  "own lockfiles": " M package-lock.json\n M web-portal/package-lock.json\n",
  "a portal lockfile elsewhere": " M x/package-lock.json\n",
  "outside the plane": " M \u{1F600}é\nM\u{1F600}x\u{1F600}y\n",
  "line separators": ' M "a\u2028b"\n',
};
for (const [label, text] of Object.entries(statuses)) {
  await see(`edited ${label}`, {
    ...git,
    setup: [...git.setup, file("inst/web-portal/package.json", "{}")],
    answers: [status(text), ...gitAnswers],
    health: "no boot",
  });
}
for (const [label, text] of Object.entries({
  "a lock in quotes": '?? ".strada-update.lock"\n', "a lock below": "?? sub/.strada-update.lock\n", "lock and more": "?? .strada-update.lock\n M a\n M b\n",
  "blank": " \n\t\n", "a lock with a return": "?? .strada-update.lock\r\n M a\r\n",
})) {
  for (const stash of ["1", "true", ""]) {
    await see(`dirty ${label}, stash ${stash || "unset"}`, {
      ...git,
      env: stash ? { STRADA_AUTO_UPDATE_STASH: stash } : {},
      answers: [{ match: "status --porcelain", ok: text }, ...gitAnswers],
      ops: ["update", "update"],
    });
  }
}
const stashing: Scenario = {
  ...git,
  env: { STRADA_AUTO_UPDATE_STASH: "1" },
  answers: [{ match: "status --porcelain", ok: " M a\n" }, ...gitAnswers],
};
for (const [label, extra] of Object.entries({
  "check-ignore fails": [{ match: "check-ignore", err: "git exited with code 1: " }],
  "check-ignore with a return": [{ match: "check-ignore", ok: "  .strada-update.lock\r\n" }],
  "stash fails": [{ match: "stash push", err: "git exited with code 1: no" }],
  "status fails after the pop": [{ match: "stash pop", err: "p" }, { match: "status --porcelain", ok: " M a\n" }, { match: "status --porcelain", err: "gone" }],
  "UU later": [{ match: "stash pop", err: `pop\n${"l".repeat(900)}` }, { match: "status --porcelain", ok: " M a\n" }, { match: "status --porcelain", ok: " UU b\nUUb\nUU c\n" }],
  "UU inside": [{ match: "stash pop", err: "pop" }, { match: "status --porcelain", ok: " M a\n" }, { match: "status --porcelain", ok: "AA b\n M UU c" }],
} satisfies Record<string, Answer[]>)) {
  for (const health of [undefined, "no boot"]) {
    await see(`stash ${label}${health ? ", back" : ""}`, { ...stashing, answers: [...extra, ...stashing.answers!], health });
  }
}
await see("stash, pull fails", { ...stashing, answers: [{ match: "git pull", err: "git exited with code 1: refused" }, ...stashing.answers!] });
for (const upstream of ["fork/feature/x\n", "/main", "main", "", "a/", "  up/stream  \n"]) {
  await see(`upstream ${JSON.stringify(upstream)}`, { ...git, answers: [{ match: "--symbolic-full-name", ok: upstream }, ...gitAnswers], ops: ["check"] });
}
await see("no upstream", { ...git, answers: [{ match: "--symbolic-full-name", err: "none" }, ...gitAnswers], ops: ["check"] });
for (const [label, shown] of Object.entries({
  "a number version": '{"version":3}', "a false version": '{"version":false}', "an empty version": '{"version":""}', "text": '"x"', "a marked file": "\uFEFF{\"version\":\"3\"}",
})) {
  await see(`remote package is ${label}`, { ...git, answers: [{ match: ":package.json", ok: shown }, ...gitAnswers], ops: [["quiet", "check"], ["quiet", "tick"], ["advance", 30_000]] });
}
for (const rev of ["", "  ", "abc", "\u{1F600}\u{1F600}\u{1F600}\u{1F600}\u{1F600}"]) {
  await see(`remote revision ${JSON.stringify(rev)}`, {
    ...git, answers: [{ match: "rev-parse origin/main", ok: rev }, { match: ":package.json", err: "none" }, ...gitAnswers], ops: ["check", "tick"],
  });
}
await see("merge abort fails", {
  ...git,
  answers: [{ match: "git pull", err: `pull\n${"p".repeat(1500)}\nend` }, { match: "MERGE_HEAD", ok: "dd\n" }, { match: "merge --abort", err: `abort ${"a".repeat(600)}` }, ...gitAnswers],
});
await see("the pull moves nothing and the build fails", {
  ...git, answers: [{ match: "rev-parse HEAD", ok: "aaaaaaaaaaaaaaaa\n" }, { match: "run build", err: "npm exited with code 2: " }],
});
await see("the pulled commit cannot be named", {
  ...git, answers: [{ match: "rev-parse origin/main", err: "x" }, { match: "run build", err: "npm exited with code 2: " }, ...gitAnswers],
});
await see("head unknown at the rollback", {
  ...git,
  answers: [{ match: "rev-parse HEAD", ok: "aaaaaaaaaaaaaaaa" }, { match: "rev-parse HEAD", ok: "bbbbbbbbbbbbbbbb" }, { match: "rev-parse HEAD", err: "gone" }, { match: "--symbolic-full-name", ok: "origin/main" }],
  health: "no boot",
});

// ---- records left by others ----
const holdFile = "inst/.strada/auto-update-hold.json";
const day = 86_400_000;
const holds: Record<string, string> = {
  "newer target": '{"target":"cccccccccccc","step":"npm run build","cause":"c\\nd","at":@NOW-60000@,"failures":2,"retryAfter":@NOW+7200000@,"rollback":"refused"}',
  "same target, time over": '{"target":"bbbbbbbbbbbbbbbb","step":"npm run build","cause":"c","at":@NOW-90000000@,"failures":1,"retryAfter":@NOW-5@,"rollback":"rolled-back"}',
  "newer target, time over": '{"target":"cccc","step":"s","cause":"c","at":@NOW-90000000@,"failures":1,"retryAfter":@NOW@,"rollback":"incomplete"}',
  "old record": '{"target":"cccc","step":"s","cause":"c","at":@NOW-5400000@,"failures":4,"retryAfter":@NOW+90000000@}',
  "odd rollback": '{"target":"cccc","step":"s","cause":"c","at":@NOW@,"failures":4,"retryAfter":@NOW+1@,"rollback":"toString"}',
  "null rollback": '{"target":"bbbbbbbbbbbbbbbb","step":"s","cause":"c","at":@NOW@,"failures":4,"retryAfter":@NOW+1@,"rollback":null}',
  "nothing said": '{"target":"cccc","retryAfter":@NOW+1000@}',
  "null cause": '{"target":"cccc","cause":null,"retryAfter":@NOW+1000@,"failures":null,"at":null}',
  "text failures": '{"target":"cccc","cause":"c","step":"s","at":"5","retryAfter":@NOW-1@,"failures":"3"}',
  "endless": '{"target":"cccc","cause":"c","step":"s","at":@NOW-1@,"retryAfter":1e300,"failures":1}',
  "not a hold": '{"target":5,"retryAfter":1}',
  "a list": "[]",
};
for (const [label, hold] of Object.entries(holds)) {
  const setup = [...git.setup, file(holdFile, hold), file("inst/.strada/pending-update", "1.0.5\n")];
  await see(`hold ${label}, tick`, { ...git, setup, ops: ["tick", "tick", ["advance", 30_000]] });
  await see(`hold ${label}, nothing new`, { ...git, setup, answers: [{ match: "rev-list", ok: "0" }, ...gitAnswers], ops: ["init", ["advance", 0], "tick"] });
  await see(`hold ${label}, fails again`, { ...git, setup, health: "no boot", ops: ["update"] });
  await see(`hold ${label}, updated`, { ...git, setup, ops: ["update"] });
}
await see("hold cannot be written", { ...git, setup: [...git.setup, dir(`${holdFile}/x`)], health: "no boot", ops: ["update"] });
await see("records folder is a file", { ...git, setup: [...git.setup, file("inst/.strada", "x")], health: "no boot", ops: ["update", "tick", ["advance", 30_000]] });
await see("history is a folder", { ...git, setup: [...git.setup, dir("inst/.strada/auto-update.json/x")], ops: ["update"] });
for (const [label, history] of Object.entries({
  "full": JSON.stringify(Array.from({ length: 25 }, (_, at) => ({ at, kind: "pulled" }))),
  "mixed": '[1,null,{"at":"1","kind":"x"},{"at":1,"kind":"x","more":{"a":[1.50,"\\ud800"]}},[],{"at":2}]',
  "an object": "{}", "cut": "[{",
})) {
  await see(`history ${label}`, { ...git, setup: [...git.setup, file("inst/.strada/auto-update.json", history)] });
}

// ---- time ----
const busyBuild: Answer[] = [{ match: "run build", delay: 90_000 }, ...gitAnswers];
const pending = file("inst/.strada/pending-update", " 1.0.9 \n");
const POLL = 30_000;
await see("init, nothing pending", { ...git, ops: ["init", ["advance", POLL], ["advance", POLL * 2]] });
await see("init disabled", { ...git, setup: [...git.setup, pending], config: { enabled: false }, ops: ["init", "schedule", ["advance", day]] });
await see("init resumes when the check fails", {
  ...git, setup: [...git.setup, pending], answers: [{ match: "git fetch", err: "offline" }, { match: "git fetch", err: "offline" }, { match: "git fetch" }, ...gitAnswers],
  ops: ["init", ["advance", POLL - 1], ["advance", 1], ["advance", POLL]],
});
await see("init resumes, notices off", {
  ...git, setup: [...git.setup, pending], config: { notify: false }, answers: [{ match: "git fetch", err: "offline" }, ...gitAnswers], ops: ["init", ["advance", POLL]],
});
await see("init with blank pending", { ...git, setup: [...git.setup, file("inst/.strada/pending-update", " \n")], answers: [{ match: "git fetch", err: "offline" }, ...gitAnswers], ops: ["init", ["advance", POLL]] });
await see("init with a folder pending", { ...git, setup: [...git.setup, dir("inst/.strada/pending-update/x")], ops: ["init", ["advance", 1], "shutdown", "init", ["advance", POLL]] });
await see("schedule", { ...git, ops: ["schedule", ["advance", 4 * 3_600_000 - 1], ["advance", 1], ["advance", POLL], ["advance", 4 * 3_600_000]] });
await see("schedule beyond the timer's reach", { ...git, config: { intervalHours: 1000 }, answers: [{ match: "rev-list", ok: "0" }, ...gitAnswers], ops: ["schedule", ["advance", 3]] });
await see("schedule, always failing", { ...git, answers: [{ match: "git fetch", err: "offline" }], ops: ["schedule", ["advance", day]] });
await see("waits for tasks, then a chat", { ...git, ops: [["busy", true], "tick", ["advance", POLL * 2], ["busy", false], "chat", ["advance", 5 * 60_000], ["advance", POLL]] });
await see("tick during the update", {
  ...git, answers: busyBuild, ops: ["tick", ["advance", POLL], ["advance", 10_000], ["start", "tick"], ["advance", 10_000], ["advance", 100_000], ["advance", day / 8]],
});
await see("tick of something newer during the update", {
  ...git,
  daemon: true,
  config: { autoRestart: true },
  answers: [
    { match: "run build", delay: 90_000 },
    { match: "rev-parse origin/main", ok: "bbbbbbbbbbbbbbbb\n" }, { match: "rev-parse origin/main", ok: "bbbbbbbbbbbbbbbb\n" }, { match: "rev-parse origin/main", ok: "dddddddddddddddd\n" },
    ...gitAnswers,
  ],
  ops: ["tick", ["advance", POLL], ["advance", 10_000], ["start", "tick"], ["busy", true], ["advance", 100_000], "tick", ["advance", POLL * 2], ["busy", false], ["advance", POLL], "tick", ["advance", day]],
});
await see("update asked for twice", { ...git, answers: busyBuild, ops: [["start", "update"], ["advance", 1], "update", "lockedOut", ["advance", 90_000], "lockedOut"] });
await see("shutdown during the check of the idle poll", {
  ...git, answers: [{ match: "git fetch" }, { match: "git fetch", delay: 5_000 }, ...gitAnswers], ops: ["tick", ["advance", POLL], "shutdown", ["advance", POLL]],
});
await see("shutdown during the update", { ...git, answers: busyBuild, daemon: true, config: { autoRestart: true }, ops: ["tick", ["advance", POLL], "shutdown", ["advance", day]] });
await see("two idle polls overlap", {
  ...git, answers: [{ match: "git fetch" }, { match: "git fetch", delay: 70_000 }, { match: "git fetch" }, ...gitAnswers], ops: ["tick", ["advance", POLL], "tick", ["advance", POLL], ["advance", day / 24]],
});
const restarting: Scenario = { ...git, daemon: true, config: { autoRestart: true } };
await see("restart after two seconds", { ...restarting, ops: ["tick", ["advance", POLL], ["advance", 1999], ["advance", 1], ["advance", day]] });
await see("restart after its own delay", { ...restarting, config: { autoRestart: true, autoRestartDelayMs: 0 }, ops: ["tick", ["advance", POLL], ["advance", 1]] });
await see("restart waits half a day", { ...restarting, answers: [{ match: "run build" }, ...gitAnswers], ops: ["tick", ["advance", POLL], ["busy", true], ["advance", day / 2], ["busy", false], ["advance", POLL], ["advance", POLL]] });
await see("restart waits, notices off", { ...restarting, config: { autoRestart: true, notify: false }, ops: ["tick", ["advance", POLL], ["busy", true], ["advance", 3 * 3_600_000], "shutdown", ["advance", day]] });
await see("not a daemon", { ...git, config: { autoRestart: true }, ops: ["tick", ["advance", POLL], ["advance", day]] });
await see("a daemon without auto restart", { ...git, daemon: true, ops: ["tick", ["advance", POLL], ["advance", day]] });
await see("found up to date by hand", {
  ...git, answers: [{ match: "rev-list", ok: "1" }, { match: "rev-list", ok: "0" }, ...gitAnswers], ops: ["tick", ["advance", POLL], ["advance", POLL]],
});
await see("the recheck fails", { ...git, answers: [{ match: "git fetch" }, { match: "git fetch", err: "offline" }, ...gitAnswers], ops: ["tick", ["advance", POLL]] });
await see("the pull fails, and again", { ...git, answers: [{ match: "git pull", err: `git exited with code 1: ${"x".repeat(900)}` }, ...gitAnswers], ops: ["tick", ["advance", POLL], ["advance", POLL], "tick", ["advance", POLL]] });
await see("a failure is held", { ...git, health: `smoke\n${"y".repeat(900)}`, ops: ["tick", ["advance", POLL], "tick", ["advance", 4 * 3_600_000], "tick"] });
await see("the lock is another's", {
  ...git, setup: [...git.setup, file("inst/.strada-update.lock", bodies["own pid and boot"]!)],
  ops: ["tick", ["advance", POLL], ["advance", POLL], ["do", [{ t: "rm", p: "inst/.strada-update.lock" }]], ["advance", POLL]],
});
await see("the lock cannot be made", { ...git, setup: [...git.setup, file("state", "x")], ops: ["tick", ["advance", POLL]] });
await see("a deferred update is told once", {
  ...git,
  answers: [{ match: "status --porcelain", ok: " M a\n" }, { match: "status --porcelain", ok: " M a\n" }, { match: "status --porcelain", ok: "" }, { match: "status --porcelain", ok: " M a\n" }, ...gitAnswers],
  ops: ["tick", ["advance", POLL], ["advance", POLL], ["advance", POLL], "tick", ["advance", POLL]],
});
const seed = random(Number(process.env.SB_SEED ?? 20261228));
const pick = <T>(items: readonly T[]): T => items[Math.floor(seed() * items.length)]!;
for (let i = 0; i < 60; i += 1) {
  // Odd delays, so that timers of different delays seldom fall due together: Node orders those by its own lists.
  const slow = (match: string): Answer[] => (pick([true, false]) ? [{ match, delay: pick([503, 29_011, 70_019]) }] : pick([true, false]) ? [{ match, err: `${match} failed` }, { match }] : []);
  await see(`random time ${i}`, {
    ...git,
    setup: pick([true, false]) ? [...git.setup, pending] : git.setup,
    daemon: pick([true, true, false]),
    config: { autoRestart: pick([true, false]), notify: pick([true, true, false]), intervalHours: pick([1, 4]), autoRestartDelayMs: pick([undefined, 45_037]) },
    ...(pick([true, false, false]) ? { health: "no boot" } : {}),
    answers: [...slow("git fetch"), ...slow("run build"), ...slow("git pull"), { match: "rev-list", ok: "1" }, { match: "rev-list", ok: pick(["0", "2"]) }, { match: "rev-list", ok: pick(["0", "2", "z"]) }, ...gitAnswers],
    ops: Array.from({ length: 9 }, () =>
      pick<string | [string, unknown]>([["start", "init"], "schedule", ["start", "tick"], ["start", "update"], ["advance", 1_000], ["advance", POLL], ["advance", POLL], ["advance", 100_000], ["advance", 3_600_000], ["busy", true], ["busy", false], "chat"])),
  });
}

// ---- runtimes ----
const ps = "  11 node /a/dist/index.js start\n  12 node src/index.ts cli\n  13 node dist/index.js supervise\n  14 node dist/index.js start\n @PID@ node dist/index.js start\n";
const home = (p: string, body: string) => file(`${p}/package.json`, body);
const runtimeSetup = [...git.setup, home("two", pkg("1")), home("not", '{"name":"x"}'), home("nil", "null"), home("strada", '{"name":["strada-brain"]}')];
for (const [label, answers] of Object.entries({
  "lsof": [{ match: "-p 11 ", ok: "p11\nn@ROOT@/two\n" }, { match: "-p 12 ", ok: "n@ROOT@/inst/\n" }, { match: "-p 13 ", ok: "n@ROOT@/not" }, { match: "-p 14 ", ok: "n@ROOT@/nil" }],
  "pwdx": [{ match: "lsof", err: "no lsof" }, { match: "pwdx 11", ok: "11: @ROOT@/two\n" }, { match: "pwdx 12", ok: "junk\n  12:   @ROOT@/two/../inst  \n" }, { match: "pwdx 13", ok: "13:  \n" }, { match: "pwdx 14", err: "gone" }],
  "only another": [{ match: "-p 11 ", ok: "n@ROOT@/two\n" }, { match: "-p 13 ", ok: "n@ROOT@/strada\n" }],
  "nobody": [{ match: "lsof", ok: "" }, { match: "pwdx", ok: "12\n" }],
} satisfies Record<string, Answer[]>)) {
  await see(`runtimes by ${label}`, { ...git, setup: runtimeSetup, answers: [{ match: "ps -Ao", ok: ps }, ...answers], ops: ["inspect", "notice"] });
}
await see("no ps", { ...git, answers: [{ match: "ps -Ao", err: "none" }], ops: ["inspect", "notice"] });
for (const [label, cwds] of Object.entries({ "unknown": [null], "unknown and ours": [null, "@"], "two others": ["/x", "/y"] })) {
  await see(`notice ${label}`, { ...git, runtimes: cwds.map((cwd, i) => ({ pid: i + 5, command: "c", cwd })), ops: ["notice"] });
}

// ---- really run ----
const script = (body: string) => `#!/bin/sh\necho "$(basename "$0") $* | $(pwd) | \${STRADA_DAEMON-unset}" >> @ROOT@/log\n${body}\n`;
const program = (name: string, body: string) => file(`bin/${name}`, script(body), 0o755);
const fakeGit = program("git", `case "$*" in
  *symbolic-full-name*) echo origin/main;;
  "rev-parse HEAD") cat @ROOT@/head;;
  "rev-parse origin/main") echo bbbbbbbbbbbbbbbb;;
  "rev-list"*) echo 1;;
  "show"*) echo '{"version":"1.1.0"}';;
  "pull"*) echo bbbbbbbbbbbbbbbb > @ROOT@/head;;
  "reset --hard "*) echo "$3" > @ROOT@/head;;
esac`);
const head = file("head", "aaaaaaaaaaaaaaaa\n");
const npmOk = program("npm", 'case "$*" in "root -g") echo @ROOT@/g/lib/node_modules;; "view"*) echo 1.1.0;; "list"*) echo \'{"dependencies":{"strada-brain":{"version":"1.0.0"}}}\';; esac');
const npmBad = program("npm", 'case "$*" in "run build") echo "src/a.ts(1,2): error"; echo "build failed é" >&2; exit 2;; esac');
const realGit: Scenario = { install: "inst", state: "state", setup: [...git.setup, head, fakeGit, npmOk, program("node", "echo booted")], realHealth: true, ops: ["check", "update"] };
await see("really git", realGit);
await see("really git, smoke and launcher", {
  ...realGit,
  setup: [...realGit.setup, file("inst/dist/index.js", ""), file("inst/scripts/ci/boot-smoke.mjs", ""), file("inst/scripts/source-launcher.mjs", "")],
  env: { STRADA_LAUNCHER_PATH: "/x" },
});
await see("really git, launcher path empty", {
  ...realGit, setup: [...realGit.setup, file("inst/dist/index.js", ""), file("inst/scripts/source-launcher.mjs", "")], env: { STRADA_LAUNCHER_PATH: "" },
});
await see("really git, launcher and version fail", {
  ...realGit,
  setup: [...git.setup, head, fakeGit, npmOk, program("node", 'echo out; echo "bad $1" >&2; exit 9'), file("inst/dist/index.js", ""), file("inst/scripts/source-launcher.mjs", "")],
  env: { STRADA_LAUNCHER_PATH: "x" },
});
await see("really git, build fails", { ...realGit, setup: [...git.setup, head, fakeGit, npmBad] });
await see("really no git", { ...realGit, setup: [...git.setup, npmOk], env: { GIT_DIR: "/nonexistent" }, ops: ["method"] });
await see("really global", {
  install: "g/lib/node_modules/strada-brain", state: "state", realHealth: true,
  setup: [file("g/lib/node_modules/strada-brain/package.json", pkg("1.0.0")), npmOk], ops: ["method", "check", "update"],
});
for (const [label, body] of Object.entries({ "fails": "echo /x; exit 1", "says nothing": "echo", "is elsewhere": "echo /elsewhere", "is the package": "echo @ROOT@/owner/node_modules/strada-brain" })) {
  await see(`npm root ${label}`, { ...local, answers: undefined, realHealth: true, setup: [...localBase, program("npm", body)], ops: ["method"] });
}
await see("really no npm", { ...local, answers: undefined, realHealth: true, env: { }, setup: [...localBase, file("bin/npm", "not a program", 0o644)], ops: ["check"] });

// ---- one command ----
const spawned = async (name: string, input: { cmd: string; args: string[]; timeout: number; grace?: number; cwd?: string }) =>
  record.caseAsync(`spawn ${name}`, "spawn", input, async () => {
    try {
      const out = await spawnWithTimeout(input.cmd, input.args, input.timeout, input.cwd, input.grace === undefined ? {} : { killGraceMs: input.grace });
      return { ok: out.length > 5000 ? `${out.length} units` : out };
    } catch (error) {
      return { err: (error as Error).message };
    }
  });
const sh = (body: string, timeout = 20_000, more: { grace?: number; cwd?: string } = {}) => ({ cmd: "/bin/sh", args: ["-c", body], timeout, ...more });
await spawned("missing program", { cmd: "no-such-program", args: ["a"], timeout: 5000 });
await spawned("missing folder", sh("pwd", 5000, { cwd: "/no/such/folder" }));
await spawned("not executable", { cmd: "/etc/passwd", args: [], timeout: 5000 });
await spawned("a folder", { cmd: "/etc", args: [], timeout: 5000 });
await spawned("no arguments", { cmd: "false", args: [], timeout: 5000 });
await spawned("killed by a signal", sh("echo a; echo b >&2; kill -KILL $$"));
await spawned("ended by TERM itself", sh("kill -TERM $$"));
await spawned("ended by a signal without a name", sh("echo a; kill -40 $$"));
await spawned("silent failure", sh("exit 7"));
await spawned("code 255", sh("exit -1"));
await spawned("cut characters", sh("printf 'a\\303'; sleep 0.3; printf '\\251b\\360\\237'; sleep 0.3; printf '\\230\\200c'"));
await spawned("bytes that are no text", sh("printf '\\377\\376x\\200'"));
await spawned("long outputs", sh("i=0; while [ $i -lt 400 ]; do echo \"line $i é\"; echo \"err $i\" >&2; i=$((i+1)); done; exit 1"));
await spawned("long tail of wide characters", sh("i=0; while [ $i -lt 1001 ]; do printf '\\360\\237\\230\\200'; i=$((i+1)); done; printf x; exit 1"));
await spawned("much output", sh("head -c 3000000 /dev/zero | tr '\\0' z"));
await spawned("only blanks", sh("printf ' \\n\\t '; printf ' \\n' >&2; exit 4"));
await spawned("a grandchild holds the pipe", sh("sleep 1 & echo done"));
await spawned("a grandchild holds the pipe past the deadline", sh("sleep 3 & echo early; wait", 700, { grace: 300 }));
await spawned("a grandchild outlives a finished command", sh("sleep 2 & echo early", 700, { grace: 300 }));
await spawned("ignores TERM", sh("trap '' TERM; echo on; while :; do sleep 0.05; done", 500, { grace: 300 }));
await spawned("finishes well after TERM", sh("trap 'echo bye; exit 0' TERM; echo on; while :; do sleep 0.05; done", 500, { grace: 2000 }));
await spawned("timed out in silence", sh("sleep 5", 300));
await spawned("half a second", sh("sleep 5", 499));
await spawned("a second and a half", sh("sleep 5", 1500));
await spawned("last output of both streams", sh("echo one; sleep 0.2; echo two >&2; sleep 0.2; printf ' three  \\n\\n'; sleep 5", 1000));
await spawned("arguments with spaces", { cmd: "printf", args: ["%s|", "a b", "", "$HOME", "é"], timeout: 5000 });
await spawned("a NUL in an argument", { cmd: "echo", args: ["a\0b"], timeout: 5000 });
await spawned("an empty command", { cmd: "", args: [], timeout: 5000 });
await spawned("no deadline to speak of", sh("sleep 1", 0, { grace: 50 }));
await spawned("a deadline beyond the timer's reach", sh("sleep 1; echo late", 3_000_000_000, { grace: 50 }));
fs.rmSync(logDir, { recursive: true, force: true });
record.write();
process.exit(0);
