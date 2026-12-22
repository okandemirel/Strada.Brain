// utils/logger.ts: what one sequence of calls writes to the console, the file and the ring
// buffer, with the clock pinned. One logger a session, each from its own copy of the module.
import { gunzipSync } from "node:zlib";
import { mkdtempSync, readFileSync, readdirSync, statSync, symlinkSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { pack } from "./pack.mjs";

const seed = Number(process.env.SB_SEED ?? 1);
const record = recorder("sb-log logger");

const RealDate = Date;
let now = 0;
class PinnedDate extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(now);
    else super(...(args as [number]));
  }
  static now() {
    return now;
  }
}
globalThis.Date = PinnedDate as DateConstructor;

let printed: string[] = [];
const stdoutWrite = process.stdout.write.bind(process.stdout);
const capture = () => {
  process.stdout.write = ((chunk: string) => {
    // As the bytes leave the process: a lone surrogate is U+FFFD.
    printed.push(Buffer.from(String(chunk), "utf8").toString("utf8"));
    return true;
  }) as typeof process.stdout.write;
};
const release = () => {
  process.stdout.write = stdoutWrite;
};
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The value a descriptor stands for. */
function real(v: any): any {
  if (Array.isArray(v)) return v.map(real);
  if (v === null || typeof v !== "object") return v;
  const keys = Object.keys(v);
  if (keys.length === 1 && keys[0]!.startsWith("$")) {
    const d = v[keys[0]!];
    switch (keys[0]) {
      case "$undef":
        return undefined;
      case "$num":
        return Number(d);
      case "$date":
        return new RealDate(d === "bad" ? NaN : d);
      case "$map":
        return new Map(d.map(([k, x]: [string, unknown]) => [k, real(x)]));
      case "$set":
        return new Set(d.map(real));
      case "$rep":
        return d[0].repeat(d[1]);
      case "$nums":
        return Array.from({ length: d }, () => 1);
      case "$chain": {
        let out: unknown = real(d[1]);
        for (let i = 0; i < d[0]; i++) out = i % 2 ? [out] : { n: out };
        return out;
      }
      case "$err": {
        const e: any = new Error(d.message);
        e.name = d.name;
        e.stack = d.stack;
        if ("code" in d) e.code = real(d.code);
        if ("cause" in d) e.cause = real(d.cause);
        e.dropped = "an own property the redaction leaves out";
        return e;
      }
    }
  }
  const out: Record<string, unknown> = {};
  for (const k of keys) Object.defineProperty(out, k, { value: real(v[k]), enumerable: true, writable: true, configurable: true });
  return out;
}

/** The meta argument itself: an `Error` passed as the meta. */
function realMeta(m: any): any {
  if (m && typeof m === "object" && "$errmeta" in m) {
    const d = m.$errmeta;
    const e: any = new Error(d.message, "cause" in d ? { cause: real(d.cause) } : undefined);
    e.stack = d.stack;
    if ("code" in d) e.code = d.code;
    return e;
  }
  return real(m);
}

type Call = { level: "error" | "warn" | "info" | "debug"; message: string; meta?: unknown };

const root = mkdtempSync(join(tmpdir(), "sb-log-record-"));
let instance = 0;
async function load() {
  instance += 1;
  return (await import(`../../../src/utils/logger.js?instance=${instance}`)) as typeof import("../../../src/utils/logger.js");
}

async function session(name: string, level: string, start: number, calls: Call[]) {
  const module = await load();
  const file = join(root, `s${instance}.log`);
  now = start;
  const logger = module.createLogger(level, file);
  const outcomes: unknown[] = [];
  let seen: unknown;
  for (const [i, call] of calls.entries()) {
    now = start + i * 86_399_123;
    printed = [];
    let threw: string | null = null;
    capture();
    try {
      if ("meta" in call) logger[call.level](real(call.message), realMeta(call.meta) as never);
      else logger[call.level](real(call.message));
    } catch (error: any) {
      threw = `${error.name}: ${error.message}`;
    } finally {
      release();
    }
    const entry = module.getLogRingBuffer().at(-1);
    const added = entry !== seen;
    seen = entry;
    outcomes.push({
      console: printed.join(""),
      ring: added && entry ? JSON.stringify(entry) : null,
      threw,
    });
    await new Promise((r) => setImmediate(r));
  }
  await sleep(300);
  const text = readFileSync(file, "utf8");
  record.case(name, "session", pack([level, start, calls]), () => pack({ calls: outcomes, file: text }));
  return module;
}

const join_ = (...p: string[]) => p.join("");
const key = join_("sk-", "proj-", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6");
const bearer = join_("Bear", "er ", "abc123def456ghi789jkl012");
const r = (c: string, n: number) => ({ $rep: [c, n] });
const stack = `Error: boom ${key}\n    at invented (file.ts:1:2)`;

const calls: Call[] = [
  { level: "info", message: "" },
  { level: "info", message: "plain" },
  { level: "warn", message: "empty meta", meta: {} },
  { level: "error", message: "with meta", meta: { chatId: "c-1", n: 1.5, ok: true, none: null, z: 1, a: 2 } },
  { level: "debug", message: "debug line", meta: { k: "v" } },
  { level: "info", message: `key ${key} inline`, meta: { apiKey: key, nested: { inner: [key, { deeper: bearer }] } } },
  { level: "info", message: `auth header was Authorization: ${bearer}` },
  { level: "info", message: "MY_TOKEN=abcdef0123456789abcdef0123" },
  { level: "info", message: "conn-meta", meta: { chatId: "chat-1234", conn: "host=db password=hunter22longvalue", OPENAI_API_KEY: key } },
  { level: "info", message: "order", meta: { b: 1, "10": "ten", "2": "two", "-1": "neg", a: { "3": 0, c: 1, "1": [] }, B: 2, _: 3, "é": 4, "\u{1F600}": 5, "\uFF21": 6 } },
  { level: "info", message: "undefined only", meta: { a: { $undef: true } } },
  { level: "info", message: "undefined inside", meta: { a: [{ $undef: true }, 1], o: { x: { $undef: true }, y: {} } } },
  { level: "info", message: "numbers", meta: { nan: { $num: "NaN" }, inf: { $num: "-Infinity" }, neg: { $num: "-0" }, big: 1e21, tiny: 1e-7 } },
  { level: "info", message: "escapes \" \\ \n \t \u0001 \u007f \u2028", meta: { "k\"ey\n": "v\u2028\u0000", lone: "\ud800 x \udfff" } },
  { level: "info", message: "reserved keys", meta: { level: "fatal", message: "and more", service: "other", timestamp: "then", x: 1 } },
  { level: "info", message: "service only", meta: { service: "other" } },
  { level: "info", message: "message number", meta: { message: 42 } },
  { level: "info", message: "message object", meta: { message: { a: 1 } } },
  { level: "info", message: "message array", meta: { message: [1, null, "x", [2, 3], {}] } },
  { level: "info", message: "message falsy", meta: { message: "" , other: 1 } },
  { level: "info", message: "message zero", meta: { message: 0 } },
  { level: "info", message: "stack and cause", meta: { stack: "at x", cause: "because" } },
  { level: "info", message: "percent %s drops meta", meta: { a: 1 } },
  { level: "info", message: "percent %d", meta: { message: "kept out" } },
  { level: "info", message: "percent %% twice", meta: { a: 1 } },
  { level: "info", message: "percent %z stays 100% done %", meta: { a: 1 } },
  { level: "info", message: "percent %s without meta" },
  { level: "info", message: "proto", meta: { __proto__: { x: 1 }, kept: { __proto__: "y", z: 1 } } },
  { level: "info", message: "typed-meta", meta: { at: { $date: 0 }, bad: { $date: "bad" }, m: { $map: [["k", "v"], ["s", key]] }, s: { $set: [1, key] } } },
  { level: "error", message: "nested error", meta: { error: { $err: { name: "Error", message: `boom ${key}`, stack, code: "EBOOM" } } } },
  { level: "error", message: "error with cause", meta: { error: { $err: { name: "TypeError", message: "outer", stack: "", code: 7, cause: { $err: { name: "Error", message: "inner", stack: "at y", cause: "leaf" } } } } } },
  { level: "error", message: "error as meta", meta: { $errmeta: { message: "it broke", stack, code: "E1" } } },
  { level: "warn", message: "error as meta with cause", meta: { $errmeta: { message: "", stack: "at z", cause: { $err: { name: "Error", message: "why", stack: "s" } } } } },
  { level: "info", message: "depth", meta: { deep: { $chain: [14, key] }, edge: { $chain: [10, key] }, over: { $chain: [11, "x"] } } },
  { level: "info", message: "array of meta", meta: ["a", key] },
  { level: "info", message: "string meta", meta: "dropped" },
  { level: "info", message: "number meta", meta: 7 },
  { level: "info", message: "null meta", meta: null },
  { level: "info", message: "undefined meta", meta: { $undef: true } },
  { level: "info", message: r("m", 5000) as never, meta: { a: 1 } },
  { level: "info", message: `${"c ".repeat(2047)}c😀tail` },
  { level: "info", message: "long-meta", meta: { body: r("a ", 10_000), tail: "END-OF-BODY" } },
  { level: "info", message: "preview cut", meta: { ["k".repeat(5)]: `${"v".repeat(244)}😀${"w".repeat(2000)}` } },
  { level: "info", message: "preview with secret", meta: { a: `Authorization: ${bearer}`, b: r("b ", 1200) } },
  { level: "info", message: "exactly 2048", meta: { a: r("x", 2040) } },
  { level: "info", message: "over 2048", meta: { a: r("x", 2041) } },
  { level: "info", message: r("y ", 40_000) as never },
  { level: "info", message: "long value", meta: { v: r("z ", 40_000), w: `${"q".repeat(65_535)}😀` } },
  { level: "info", message: "keys are kept", meta: { [key]: "v" } },
  { level: "info", message: "env in meta", meta: { line: "EXIT=1", two: "a\nB=2\nc" } },
];

const START = 1_772_323_200_789; // 2026-03-01T00:00:00.789Z
for (const level of ["debug", "info", "warn", "error", "bogus", "silly", "http"]) {
  await session(`the calls at ${level}`, level, START, calls);
}
await session("across a daylight-saving change", "info", 1_773_551_000_000, Array.from({ length: 4 }, (_, i) => ({ level: "info" as const, message: `t${i}` })));

const next = random(seed);
const words = ["a", "b", "10", "2", "level", "message", "stack", "cause", "service", "timestamp", "token", "password", "key", "%s", " ", "=", ": ", "A_B=1", key, bearer, "\n", "😀", "\ud800", "%", "d", '"', "}", ";", ""];
const word = () => words[Math.floor(next() * words.length)]!;
const text = () => Array.from({ length: Math.floor(next() * 5) }, word).join("");
const value = (depth: number): unknown => {
  const at = Math.floor(next() * (depth > 3 ? 5 : 9));
  if (at === 0) return null;
  if (at === 1) return next() < 0.5;
  if (at === 2) return Math.floor(next() * 1000) / 8;
  if (at === 3) return text();
  if (at === 4) return { $undef: true };
  if (at <= 6) return Array.from({ length: Math.floor(next() * 3) }, () => value(depth + 1));
  return Object.fromEntries(Array.from({ length: Math.floor(next() * 4) }, () => [word(), value(depth + 1)]));
};
for (let s = 0; s < 6; s++) {
  const list: Call[] = Array.from({ length: 40 }, () => {
    const call: Call = { level: (["error", "warn", "info", "debug"] as const)[Math.floor(next() * 4)]!, message: text() };
    if (next() < 0.8) call.meta = Object.fromEntries(Array.from({ length: Math.floor(next() * 5) }, () => [word(), value(0)]));
    return call;
  });
  await session(`random ${seed}.${s}`, "debug", START + s * 1000, list);
}

// The ring keeps the newest 500.
{
  const module = await load();
  const logger = module.createLogger("info", join(root, "ring.log"));
  now = START;
  capture();
  for (let i = 0; i < 503; i++) logger.info(`n${i}`);
  // Under a burst the transports lag behind the calls; the ring is read once they have caught up.
  await sleep(500);
  release();
  record.case("the ring keeps 500", "ring", [503], () => {
    const ring = module.getLogRingBuffer();
    return [ring.length, ring[0]!.message, ring.at(-1)!.message];
  });
}

// Rotation: which lines end up in which file. `seeded` bytes are in the file beforehand.
async function rotation(name: string, fileName: string, seeded: number, count: number, numbers: number) {
  const module = await load();
  const dir = join(root, `rot${instance}`, "logs");
  mkdirSync(dir, { recursive: true });
  if (seeded) writeFileSync(join(dir, fileName), "s".repeat(seeded));
  const logger = module.createLogger("info", join(dir, fileName));
  await sleep(200);
  capture();
  const payload = Array.from({ length: numbers }, () => 1);
  const sizes = () =>
    readdirSync(dir)
      .map((f) => `${f}:${statSync(join(dir, f), { throwIfNoEntry: false })?.size}`)
      .join();
  for (let i = 0; i < count; i++) {
    const before = sizes();
    logger.info(`r${i}`, { n: payload });
    // The original writes and rotates behind the call. Where it rotates depends on how far it
    // has got when the next call comes, so each call waits for the folder to come to rest.
    for (let last = before, rest = 0; rest < 5; ) {
      await sleep(40);
      const now = sizes();
      rest = now === last && now !== before ? rest + 1 : 0;
      last = now;
    }
  }
  release();
  // The archives are written after the calls; wait until two looks agree.
  const look = () =>
    readdirSync(dir)
      .sort()
      .map((f) => {
        const raw = readFileSync(join(dir, f));
        const text = (f.endsWith(".gz") ? gunzipSync(raw) : raw).toString("utf8");
        const lines = text.split("\n").filter(Boolean);
        return [f, lines.map((l) => (l.startsWith("s") ? `seeded ${l.indexOf("{") < 0 ? l.length : l.indexOf("{")}` : JSON.parse(l).message)), text.length];
      });
  let listing: unknown;
  for (let previous = ""; listing === undefined; ) {
    await sleep(1000);
    try {
      const seen = look();
      // Agreement alone is not enough on a busy machine: the last line has to be there too.
      const last = seen.some(([, lines]) => (lines as string[]).includes(`r${count - 1}`));
      if (last && JSON.stringify(seen) === previous) listing = seen;
      previous = JSON.stringify(seen);
    } catch {
      previous = "";
    }
  }
  record.case(name, "rotation", [fileName, seeded, count, numbers], () => listing);
}
// Lines of a little over 1 MB: ten a file.
await rotation("rotates by size and keeps four archives", "strada-brain.log", 0, 57, 520_000);
await rotation("a full file is rotated at start", "full.log", 10 * 1024 * 1024, 3, 3);
await rotation("a file one byte short is appended to", "short.log", 10 * 1024 * 1024 - 1, 2, 3);
await rotation("a name without an extension", "plain", 0, 23, 520_000);

// Meta that winston itself reads: `exception` keeps a line from every transport.
await session("meta winston reads", "info", START, [
  { level: "error", message: "request failed", meta: { exception: true, code: 5 } },
  { level: "error", message: "the string", meta: { exception: "true", code: 5 } },
  { level: "error", message: "the number", meta: { exception: 1 } },
  { level: "error", message: "false", meta: { exception: false } },
  { level: "error", message: "percent %s keeps the line", meta: { exception: true } },
  { level: "error", message: "rejection", meta: { rejection: true } },
  { level: "info", message: "nested", meta: { a: { exception: true } } },
  { level: "debug", message: "filtered", meta: { exception: true } },
  { level: "info", message: `dropped with a key ${key}`, meta: { exception: true, message: "and more" } },
  { level: "info", message: "after", meta: { a: 1 } },
]);

// `meta.message` is joined to the message with `String()`, before any level is looked at.
const toStringKey = { toString: "x" };
const joined: Call[] = [
  { level: "info", message: "when", meta: { message: { $date: 0 } } },
  { level: "info", message: "later", meta: { message: { $date: 1_782_871_200_789 } } },
  { level: "info", message: "long ago", meta: { message: { $date: -62_198_755_200_000 } } },
  { level: "info", message: "far off", meta: { message: { $date: 8.64e15 } } },
  { level: "info", message: "never", meta: { message: { $date: "bad" } } },
  { level: "info", message: "err", meta: { message: { $err: { name: "TypeError", message: "boom", stack: "at x" } } } },
  { level: "info", message: "err without a message", meta: { message: { $err: { name: "TypeError", message: "", stack: "at x" } } } },
  { level: "info", message: "err without a name", meta: { message: { $err: { name: "", message: `bare ${key}`, stack: "" } } } },
  { level: "info", message: "map", meta: { message: { $map: [["k", "v"]] } } },
  { level: "info", message: "empty map", meta: { message: { $map: [] } } },
  { level: "info", message: "set", meta: { message: { $set: [1] } } },
  { level: "info", message: "array of them", meta: { message: [{ $date: "bad" }, { $map: [] }, { $err: { name: "Error", message: "m", stack: "" } }, { $set: [] }, null, { $undef: true }, [2, [3]]] } },
  { level: "info", message: "own toString", meta: { message: toStringKey } },
  { level: "info", message: "own toString in an array", meta: { message: [toStringKey] } },
  { level: "info", message: "own toString deeper", meta: { message: [1, [[{ toString: null }]]] } },
  { level: "info", message: "own valueOf", meta: { message: { valueOf: "x" } } },
  { level: "info", message: "own toString %s", meta: { message: toStringKey } },
  { level: "info", message: "own toString of another key", meta: { other: toStringKey } },
  { level: "info", message: "empty array", meta: { message: [] } },
  { level: "info", message: "deep array", meta: { message: { $chain: [1, "x"] } } },
  { level: "info", message: "deeper array", meta: { message: [[[[[[[[[[[[[[["bottom"]]]]]]]]]]]]]]] } },
];
for (const level of ["info", "warn", "bogus"]) await session(`message joined at ${level}`, level, START, joined);

// What JSON cannot hold, at the depth where the walk gives up: it looks at the depth before it
// converts, and a Map or a Set costs two levels.
const typed: Array<[string, unknown]> = [
  ["date", { $date: 0 }],
  ["bad date", { $date: "bad" }],
  ["error", { $err: { name: "Error", message: "m", stack: "s", code: { $date: 0 }, cause: { $map: [["k", 1]] } } }],
  ["map", { $map: [["k", 1]] }],
  ["set", { $set: [1] }],
];
const nested = (depth: number, leaf: unknown) => {
  let out = leaf;
  for (let i = 0; i < depth; i++) out = { n: out };
  return out;
};
await session(
  "typed values at depth",
  "info",
  START,
  typed.flatMap(([what, leaf]) => [6, 7, 8, 9, 10, 11].map((depth): Call => ({ level: "info", message: `${what} ${depth}`, meta: { r: nested(depth, leaf) } }))),
);
await session("typed values", "info", START, [
  { level: "info", message: "names", meta: { e: { $err: { name: key, message: "m", stack: "s" } } } },
  { level: "info", message: "map keys", meta: { m: { $map: [["b", 1], ["2", key], ["a", { $set: [{ $date: 1 }] }], ["1", 4], ["__proto__", 5]] } } },
  { level: "info", message: "inside", meta: { a: [{ $date: 0 }, { $set: [] }], b: { c: { $map: [] } }, d: { $set: [{ $err: { name: "Error", message: "m", stack: "" } }] } } },
  { level: "info", message: "own keys", meta: { level: { $date: 0 }, timestamp: { $date: 0 }, service: { $date: 0 }, message: { $undef: true } } },
  { level: "info", message: "long error", meta: { e: { $err: { name: "Error", message: "m".repeat(3000), stack: "s" } } } },
]);

// A log file that cannot be had. `$D` is the case's folder.
type Step = [string, string, (string | number)?];
function prepare(dir: string, steps: Step[]) {
  mkdirSync(dir, { recursive: true });
  for (const [kind, path, more] of steps) {
    const at = join(dir, path);
    if (kind === "file") writeFileSync(at, "x");
    else if (kind === "sized") writeFileSync(at, "s".repeat(more as number));
    else if (kind === "dir") mkdirSync(at);
    else symlinkSync(more as string, at);
  }
}
async function broken(name: string, steps: Step[], file: string, lines: number) {
  const module = await load();
  const dir = join(root, `broken${instance}`);
  prepare(dir, steps);
  let error: string | null = null;
  const caught = (e: Error) => {
    error ??= e.message;
  };
  process.on("uncaughtException", caught);
  printed = [];
  capture();
  try {
    const logger = module.createLogger("info", join(dir, file));
    await sleep(300);
    // The lines of a logger that could be had.
    if (error === null) for (let i = 0; i < lines; i++) logger.info(`b${i}`);
    await sleep(300);
  } catch (e: any) {
    error = e.message;
  } finally {
    release();
    process.off("uncaughtException", caught);
  }
  const ring = module.getLogRingBuffer().length;
  const message = (error as string | null)?.replaceAll(dir, "$D") ?? null;
  record.case(name, "broken", [steps, file, lines], () => pack([message, ring, printed.length]));
}
const MAX = 10 * 1024 * 1024;
const long = "n".repeat(300);
await broken("a file as the folder", [["file", "f"]], "f/app.log", 0);
await broken("a file above the folder", [["file", "f"]], "f/g/app.log", 0);
await broken("a link to a file as the folder", [["file", "f"], ["link", "d", "f"]], "d/app.log", 0);
await broken("a log that links to itself", [["link", "app.log", "app.log"]], "app.log", 0);
await broken("a name too long", [], long, 0);
await broken("a folder name too long", [], `${long}/app.log`, 0);
await broken("a dangling folder", [["link", "d", "nowhere"]], "d/app.log", 0);
await broken("a loop as the folder", [["link", "d", "d"]], "d/app.log", 0);
await broken("a loop above the folder", [["link", "d", "d"]], "d/e/app.log", 0);
await broken("folders to be made", [], "a/b/c/app.log", 2);
await broken("a dangling log", [["link", "app.log", "nowhere/x.log"]], "app.log", 2);
await broken("a folder as the log", [["dir", "app.log"]], "app.log", 2);
await broken("a folder as the archive of a full log", [["sized", "app.log", MAX], ["dir", "app.log.gz"]], "app.log", 0);
await broken("a folder as the archive of a filling log", [["sized", "app.log", MAX - 10], ["dir", "app.log.gz"]], "app.log", 1);
await broken("a folder as the first archive", [["sized", "app.log", MAX], ["dir", "app1.log.gz"]], "app.log", 2);

globalThis.Date = RealDate;
record.write();
