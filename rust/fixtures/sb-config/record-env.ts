// Records `src/config/presets.ts` and `src/common/setup-env-persistence.ts` at their exports,
// and `dotenv.parse`, which the second reads a file back with. Every value is invented.
//
// In lock cases `<pid>` stands for a running process (the recorder itself), `<dead>` for one
// that is gone and `<host>` for this machine; the replay puts its own in their place.
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { hostname, tmpdir } from "node:os";
import { join } from "node:path";
import { parse } from "dotenv";
import {
  describeEffectiveBudget,
  ENV_SAVE_LOCK,
  formatEnvValue,
  mergeEnvContent,
  parseEnvLines,
  persistSetup,
  redactEffectiveConfig,
} from "../../../src/common/setup-env-persistence.js";
import { getPreset, getProviderModels, listPresets } from "../../../src/config/presets.js";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-config/env");
const rand = random(Number(process.env.SB_SEED ?? 20261222));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const some = (items: readonly string[], most: number): string =>
  Array.from({ length: Math.floor(rand() * most) }, () => pick(items)).join("");

// ── presets ──────────────────────────────────────────────────────────────────
record.case("list presets", "listPresets", [], () => listPresets());
for (const name of ["free", "budget", "balanced", "performance", "premium", "", "Free", " free", "nope"]) {
  record.case(`get preset ${JSON.stringify(name)}`, "getPreset", [name], () => getPreset(name));
}
for (const name of ["claude", "openai", "deepseek", "gemini", "groq", "mistral", "kimi", "qwen", "minimax",
  "together", "fireworks", "opencode", "", "nope", "Claude"]) {
  record.case(`provider models ${JSON.stringify(name)}`, "getProviderModels", [name], () => getProviderModels(name));
}

// ── dotenv.parse ─────────────────────────────────────────────────────────────
const ENV_PIECES = [
  "A", "B_2", "KEY", "_", "=", "=", "=", ":", ": ", " ", " ", "\t", "\n", "\n", "\r", "\r\n", '"', '"', "'", "'",
  "`", "#", "\\", "\\n", "\\r", "export ", "export", ".", "-", "7", "é", "😀", "\uFEFF", "\u00a0", "\u2028", "$",
  "__proto__", "value", "C:\\", "x y",
];
const PARSE_BY_HAND = [
  "", "A=1", "\uFEFFA=1\nB=2", "A='x\ny'\nB=\"c\\nd\\re\"\nC=`f'g\"h`", "A: 1\nB:2\nC : 3", "export A=1\n  export  B = 2 # c",
  "A=#\nB= #x\nC=x#y\nD='#'", "__proto__=x\nconstructor=y\ntoString=z", "10=a\n2=b\nA=c\n2=d", "A.B-C=1",
  "A=\"unterminated\nB=2", "A='\\''\nB=1", "A=  spaced  \nB='  kept  '", "A=1\rB=2\r\nC=3", "A=\"x\"  # c\nB='y'z",
  "A=\nB", "A\n=1", "=1", "  =2", "A==1", "A=\"a\nb\"\n'c'\n",
];
PARSE_BY_HAND.forEach((text, i) => record.case(`dotenv hand ${i}`, "dotenv", [text], () => parse(text)));
for (let i = 0; i < 1500; i += 1) {
  const text = some(ENV_PIECES, 30);
  record.case(`dotenv random ${i}`, "dotenv", [text], () => parse(text));
}

// ── formatEnvValue ───────────────────────────────────────────────────────────
const VALUES: unknown[] = [undefined, null, 7, "", "plain", "C:\\", 'a"b', "a'b", "a'b`c", "a'b\"c`d",
  "it's `x` C:\\new", "it's `x` \\r", "line\nbreak\r\n", "  padded  ", "key#fragment", "😀'", "\\n", "'`\\t"];
VALUES.forEach((value, i) => record.case(`format hand ${i}`, "format", [value], () => formatEnvValue(value)));
for (let i = 0; i < 300; i += 1) {
  const value = some(["a", "'", '"', "`", "\\", "n", "r", "\n", "\r", " ", "#"], 12);
  record.case(`format random ${i}`, "format", [value], () => formatEnvValue(value));
}

// ── parseEnvLines and mergeEnvContent ────────────────────────────────────────
const KEYS = ["A", "B", "KIMI_API_KEY", "LOG_LEVEL", "SYSTEM_PRESET", "_x", "__proto__", "constructor"];
const VALUE_PIECES = ["1", "x", '"', "'", "`", " ", "#", "\\", "\n", "é", "=", "$"];
const line = (): string =>
  pick([
    () => `${pick(KEYS)}=${some(VALUE_PIECES, 5)}`,
    () => `${pick(KEYS)}=${pick(['"', "'", "`"])}${some(VALUE_PIECES, 6)}`,
    () => `  export ${pick(KEYS)} = ${some(VALUE_PIECES, 4)}  `,
    () => `# ${some(VALUE_PIECES, 4)}`,
    () => "",
    () => some(VALUE_PIECES, 5),
    () => `${pick(KEYS)}: ${some(VALUE_PIECES, 3)}`,
    () => `\uFEFF${pick(KEYS)}=${some(VALUE_PIECES, 3)}`,
    () => `${pick(KEYS)}=${some(VALUE_PIECES, 3)}\u2028`,
  ])();
const document = (): string => {
  const lines = Array.from({ length: Math.floor(rand() * 8) }, line);
  return lines.join(pick(["\n", "\n", "\r\n"])) + pick(["", "\n", "\n\n", "\r\n", "\r"]);
};
const merge = (name: string, existing: string, lines: string[], ownedKeys: string[], defaultKeys?: string[]) =>
  record.case(name, "merge", [existing, lines, ownedKeys, defaultKeys ?? null], () =>
    mergeEnvContent(existing, parseEnvLines(lines), { ownedKeys, ...(defaultKeys ? { defaultKeys } : {}) }),
  );
merge("merge nothing into nothing", "", [], []);
merge("merge newline only", "\n", ["A=1"], []);
merge("merge blank end", "X=1\n\n", ["A=1"], []);
merge("merge bom first line", "\uFEFFSYSTEM_PRESET=free\nB=2\n", ["SYSTEM_PRESET=budget"], []);
merge("merge crlf", "A=1\r\nSYSTEM_PRESET=free\r\n# c\r\n", ["SYSTEM_PRESET=budget"], []);
merge("merge trailing space lines", "A=1\n", ["SYSTEM_PRESET=budget   "], []);
merge("merge duplicate updates", "", ["A=1", "A=2", "B=3"], []);
for (let i = 0; i < 1200; i += 1) {
  const lines = Array.from({ length: Math.floor(rand() * 4) }, line);
  record.case(`parse lines random ${i}`, "parseLines", [lines], () => parseEnvLines(lines));
  const owned = KEYS.filter(() => rand() < 0.3);
  const defaults = rand() < 0.5 ? KEYS.filter(() => rand() < 0.25) : undefined;
  merge(`merge random ${i}`, document(), lines, owned, defaults);
}
for (let i = 0; i < 100; i += 1) {
  const entries = Array.from({ length: Math.floor(rand() * 4) }, () => {
    const key = pick(["A", "B", "C"]);
    return { key, line: `${key}=${Math.floor(rand() * 10)}` };
  });
  const existing = document();
  record.case(`merge entries ${i}`, "mergeEntries", [existing, entries], () =>
    mergeEnvContent(existing, entries, { ownedKeys: ["B"] }),
  );
}

// ── the two views ────────────────────────────────────────────────────────────
for (const [i, raw] of ["0", "12.5", "", "  ", "-1", "-0", "abc", "Infinity", "1e3", "0x10", " 7 ", "1e21",
  "0.005", "1.005", "12abc", "NaN"].entries()) {
  const effective = { STRADA_BUDGET_DAILY_USD: raw };
  record.case(`budget ${i}`, "budget", [effective], () => describeEffectiveBudget(effective));
}
record.case("budget absent", "budget", [{ OTHER: "1" }], () => describeEffectiveBudget({ OTHER: "1" }));
const SECRETS = { KIMI_API_KEY: "made-up", X_TOKEN: "t", X_SECRET: "", PASSWORD: "p", DB_PASSWORD: "p",
  AUTH_TOKEN: "t", API_KEY_X: "v", api_key: "v", LOG_LEVEL: "info", EMPTY_API_KEY: "", "10": "a", "2": "b" };
record.case("redact without a list", "redact", [SECRETS, null], () => redactEffectiveConfig(SECRETS));
record.case("redact with a list", "redact", [SECRETS, ["LOG_LEVEL", "KIMI_API_KEY", "X_SECRET"]], () =>
  redactEffectiveConfig(SECRETS, new Set(["LOG_LEVEL", "KIMI_API_KEY", "X_SECRET"])),
);

// Values that are no strings, which the declared type rules out and the functions meet all the same.
const ODD: unknown[] = [null, 0, 5, true, false, [], ["a"], [""], [1, 2], {}, { length: 3 }, { length: 0 },
  { length: "2" }, { length: "x" }, { length: [5] }, { length: [] }, { length: true }, { length: -1 },
  { length: null }, { length: {} }, { trim: 1 }, ""];
for (const [i, value] of ODD.entries()) {
  const budget = { STRADA_BUDGET_DAILY_USD: value } as unknown as Record<string, string>;
  record.case(`budget odd ${i}`, "budget", [budget], () => describeEffectiveBudget(budget));
  for (const key of ["X_API_KEY", "PLAIN"]) {
    const effective = { BEFORE: "b", [key]: value } as unknown as Record<string, string>;
    record.case(`redact odd ${i} ${key}`, "redact", [effective, null], () => redactEffectiveConfig(effective));
    record.case(`redact odd ${i} ${key} shown`, "redact", [effective, [key]], () =>
      redactEffectiveConfig(effective, new Set([key])),
    );
    record.case(`redact odd ${i} ${key} hidden`, "redact", [effective, []], () =>
      redactEffectiveConfig(effective, new Set()),
    );
  }
}

// A quoted value of millions of characters, given as the pieces it is made of: the pattern that
// looks for its end keeps one step of backtracking for each, and V8's room for them ends.
for (const pairs of [2_000_000, 2_200_000, 4_500_000, 8_300_000, 8_500_000]) {
  const recipe: Array<[string, number]> = [["A='", 1], ["\\'", pairs], ["\nB=1\n", 1]];
  const existing = recipe.map(([piece, count]) => piece.repeat(count)).join("");
  record.case(`merge a value of ${pairs} escaped quotes`, "mergeBig", [recipe], () => {
    const merged = mergeEnvContent(existing, parseEnvLines(["B=2"]), { ownedKeys: [] });
    return { ...merged, content: merged.content.length };
  });
}

// ── persistSetup ─────────────────────────────────────────────────────────────
const HOST = hostname();
const DEAD = 0x7ffffffe;
const fill = (text: string): string =>
  text.replaceAll("<pid>", String(process.pid)).replaceAll("<dead>", String(DEAD)).replaceAll("<host>", HOST);

interface Setup {
  /** Path under the case's folder -> content, `-> target` for a link, `dir` for a folder. */
  files?: Record<string, string>;
  /** Modification time, in seconds since 1970, of files under the folder. */
  mtimes?: Record<string, number>;
  modes?: Record<string, number>;
  at?: string;
  lines: string[];
  owned?: string[];
  defaults?: string[];
  timeoutMs?: number;
  staleMs?: number;
}

/** The reverse of `fill`, for what a case leaves on disk. */
const unfill = (text: string): string =>
  text
    .replaceAll(HOST, "<host>")
    .replaceAll(`"pid":${process.pid}`, '"pid":<pid>')
    .replaceAll(`"pid":"${process.pid}"`, '"pid":"<pid>"')
    .replaceAll(`"pid":${DEAD}`, '"pid":<dead>');

function snapshot(dir: string, under = ""): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const entry of readdirSync(join(dir, under), { withFileTypes: true })) {
    const name = under ? `${under}/${entry.name}` : entry.name;
    if (entry.isSymbolicLink()) out[name] = "link";
    else if (entry.isDirectory()) {
      out[name] = "dir";
      Object.assign(out, snapshot(dir, name));
    } else {
      const content = unfill(readFileSync(join(dir, name)).toString("utf8"));
      out[name] = [content, statSync(join(dir, name)).mode & 0o777];
    }
  }
  return out;
}

async function persist(name: string, setup: Setup): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), "p-"));
  const real = (await import("node:fs")).realpathSync(dir);
  for (const [path, content] of Object.entries(setup.files ?? {})) {
    if (content === "dir") mkdirSync(join(dir, path), { recursive: true });
    else if (content.startsWith("-> ")) symlinkSync(content.slice(3), join(dir, path));
    else writeFileSync(join(dir, path), fill(content), { mode: 0o644 });
  }
  for (const [path, seconds] of Object.entries(setup.mtimes ?? {})) utimesSync(join(dir, path), seconds, seconds);
  for (const [path, mode] of Object.entries(setup.modes ?? {})) chmodSync(join(dir, path), mode);
  const original = { ...ENV_SAVE_LOCK };
  if (setup.timeoutMs !== undefined) ENV_SAVE_LOCK.timeoutMs = setup.timeoutMs;
  if (setup.staleMs !== undefined) ENV_SAVE_LOCK.staleMs = setup.staleMs;
  const clean = (text: string): string =>
    text
      .replaceAll(real, "<dir>")
      .replaceAll(dir, "<dir>")
      .replaceAll(`pid ${process.pid} `, "pid <pid> ")
      .replaceAll(`pid ${DEAD} `, "pid <dead> ")
      .replaceAll(HOST, "<host>")
      .replace(/\.env\.\d+\.\d+\.\d+\.[0-9a-f]{8}\.tmp/g, ".env.<tmp>.tmp");
  let outcome: unknown;
  try {
    const result = await persistSetup(join(dir, setup.at ?? ".env"), setup.lines, {
      ownedKeys: setup.owned ?? [],
      ...(setup.defaults ? { defaultKeys: setup.defaults } : {}),
    });
    outcome = { result: { ...result, envPath: clean(result.envPath) } };
  } catch (error) {
    const thrown = error as Error;
    outcome = { error: [thrown.name, clean(thrown.message)] };
  } finally {
    Object.assign(ENV_SAVE_LOCK, original);
  }
  for (const path of Object.keys(setup.modes ?? {})) chmodSync(join(dir, path), 0o755);
  const after = Object.fromEntries(
    Object.entries(snapshot(dir))
      .sort(([a], [b]) => (a < b ? -1 : 1))
      // A temp file a failed save leaves behind has a name of its own each time.
      .map(([key, value]) => [clean(key), value]),
  );
  await record.caseAsync(name, "persist", [setup], async () => ({ outcome, after }));
  rmSync(dir, { recursive: true, force: true });
}

const OLD = 1000;
const lock = (body: Record<string, unknown> | string): string =>
  typeof body === "string" ? body : JSON.stringify(body);
const L = ["KIMI_API_KEY=made-up"];

await persist("first run", { lines: ["# Generated", 'KIMI_API_KEY="made-up"', "STRADA_BUDGET_DAILY_USD=0"] });
await persist("empty file", { files: { ".env": "" }, lines: ["A=1"] });
await persist("blank file", { files: { ".env": " \n\t\n" }, lines: ["A=1", "", "# c"] });
await persist("bom only file", { files: { ".env": "\uFEFF" }, lines: ["A=1"] });
await persist("no lines at all", { lines: [] });
await persist("merge keeps the rest", {
  files: { ".env": "# c\nHAND=yes\nKIMI_API_KEY=old\nSTALE=1\n" },
  lines: ["KIMI_API_KEY=new", "LOG_LEVEL=info"],
  owned: ["KIMI_API_KEY", "STALE"],
  defaults: ["LOG_LEVEL"],
});
await persist("everything removed", { files: { ".env": "STALE=1\n" }, lines: [], owned: ["STALE"] });
await persist("missing folder", { at: "no/.env", lines: ["A=1"] });
await persist("parent is a file", { files: { no: "x" }, at: "no/.env", lines: ["A=1"] });
await persist("env is a folder", { files: { ".env": "dir" }, lines: ["A=1"] });
await persist("env cannot be read", { files: { ".env": "A=1\n" }, modes: { ".env": 0 }, lines: ["B=1"] });
await persist("folder cannot be written", { files: { sub: "dir", "sub/.env": "A=1\n" }, modes: { sub: 0o555 }, at: "sub/.env", lines: ["B=1"] });
await persist("link is written through", { files: { "shared.env": "A=1\n", ".env": "-> shared.env" }, lines: ["B=2"] });
await persist("dangling link", { files: { ".env": "-> nowhere.env" }, lines: ["B=2"] });
await persist("linked folder", { files: { real: "dir", sub: "-> real" }, at: "sub/.env", lines: ["B=2"] });
await persist("dead owner", { files: { ".env": "H=1\n", ".env.lock": lock('{"token":"x","pid":<dead>,"host":"<host>","startedAt":1}') }, lines: L });
await persist("unreadable lock old", { files: { ".env.lock": "not json" }, mtimes: { ".env.lock": OLD }, lines: L });
await persist("unreadable lock fresh", { files: { ".env.lock": "not json" }, timeoutMs: 40, lines: L });
await persist("live owner old", { files: { ".env": "K=held\n", ".env.lock": '{"token":"x","pid":<pid>,"host":"<host>","startedAt":0}' }, mtimes: { ".env.lock": OLD }, staleMs: 0, timeoutMs: 40, lines: L });
await persist("other host old", { files: { ".env.lock": '{"token":"x","pid":1,"host":"elsewhere","startedAt":0}' }, mtimes: { ".env.lock": OLD }, lines: L });
await persist("other host fresh", { files: { ".env.lock": '{"token":"x","pid":<dead>,"host":"elsewhere"}' }, timeoutMs: 40, lines: L });
const BODIES: Record<string, string> = {
  "null body": "null",
  "number body": "5",
  "string body": '"x"',
  "array body": "[]",
  "empty object": "{}",
  "pid without host": '{"pid":<dead>}',
  "pid as text": '{"pid":"<pid>","host":"<host>"}',
  "pid zero": '{"pid":0,"host":"<host>"}',
  "pid minus one": '{"pid":-1,"host":"<host>"}',
  "pid fraction": '{"pid":1.5,"host":"<host>"}',
  "pid huge": '{"pid":1e20,"host":"<host>"}',
  "host number": '{"pid":<pid>,"host":7}',
  "host missing": '{"pid":<pid>}',
  "host null": '{"pid":<pid>,"host":null}',
  "host array": '{"pid":<pid>,"host":[1,[null,"a"]]}',
  "host object": '{"pid":<pid>,"host":{}}',
  "host with toString": '{"pid":<pid>,"host":{"toString":1}}',
};
for (const [name, body] of Object.entries(BODIES)) {
  await persist(`lock ${name} fresh`, { files: { ".env.lock": body }, timeoutMs: 40, lines: L });
  await persist(`lock ${name} old`, { files: { ".env.lock": body }, mtimes: { ".env.lock": OLD }, timeoutMs: 40, lines: L });
}
await persist("lock is a folder", { files: { ".env.lock": "dir" }, timeoutMs: 40, lines: L });
await persist("recovery in progress", {
  files: {
    ".env": "K=held\n",
    ".env.lock": '{"pid":<dead>,"host":"<host>"}',
    ".env.lock.recovery": '{"pid":<pid>,"host":"<host>"}',
  },
  timeoutMs: 40,
  lines: L,
});
await persist("recovery abandoned by the dead", {
  files: { ".env.lock": '{"pid":<dead>,"host":"<host>"}', ".env.lock.recovery": '{"pid":<dead>,"host":"<host>"}' },
  timeoutMs: 40,
  lines: L,
});

record.write();
