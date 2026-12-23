// Records `src/tasks/task-checkpoint-store.ts` in sessions: a list of calls on one store over
// one database file in a throwaway folder, and what each gave back. `$T` stands for that folder
// and `$PID` for the recording process.
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { TaskCheckpointStore } from "../../../src/tasks/task-checkpoint-store.js";
import { encode, random, recorder } from "../../crates/sb-replay/node/recorder.mjs";
import { dump } from "../../crates/sb-replay/node/schema.mjs";

const record = recorder("sb-records/checkpoint-store");
const rand = random(Number(process.env.SB_SEED ?? 20261222));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;
const chance = (p: number) => rand() < p;
const legacy = join(dirname(fileURLToPath(import.meta.url)), "legacy.db");

type Step = [string, ...unknown[]];
interface Options {
  path?: string;
  /** `verbatim`: the path is used as written, not under the session's folder. */
  from?: "legacy" | "verbatim";
}

/** A value `depth` containers deep, too large to write into a case. */
const nest = (shape: string, depth: number): unknown => {
  let value: unknown = "leaf";
  for (let i = 0; i < depth; i++) {
    value = shape === "array" || (shape === "mixed" && i % 2) ? [value] : { a: value };
  }
  return value;
};
/** What is compared of a checkpoint too deep to write into a case. */
const summary = (found: unknown) => {
  if (found === null) return null;
  const text = JSON.stringify(found);
  return [text.length, text.slice(0, 250), text.slice(-120)];
};

const DB = "db/task-checkpoints.db";

async function session(name: string, steps: Step[], options: Options = {}) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "sb-ck-")));
  const home = join(root, "home");
  mkdirSync(home);
  process.env.STRADA_HOME = home;
  const relative = options.path ?? DB;
  const file = options.from === "verbatim" ? relative : join(root, relative);
  if (options.from === "legacy") {
    mkdirSync(dirname(file), { recursive: true });
    copyFileSync(legacy, file);
  }
  const clean = (text: string) =>
    text.replaceAll(root, "$T").replaceAll(`pid ${process.pid}`, "pid $PID");
  const store = new TaskCheckpointStore(file);
  const beside = <T>(use: (db: Database.Database) => T): T => {
    const db = new Database(file.trim());
    try {
      return use(db);
    } finally {
      db.close();
    }
  };
  const started = new Map<string, Promise<unknown>>();
  const run = async ([op, ...args]: Step): Promise<unknown> => {
    const a = args as any[];
    switch (op) {
      case "init": return store.initialize();
      case "close": return store.close();
      case "save": return store.save(a[0]);
      case "loadLatest": return store.loadLatest(a[0], a[1]);
      case "loadLatestForUser": return store.loadLatestForUser(a[0], a[1]);
      case "loadByTaskId": return store.loadByTaskId(a[0]);
      case "loadByTaskIdSync": return store.loadByTaskIdSync(a[0]);
      case "clear": return store.clear(a[0]);
      case "clearRun": return store.clearRun(a[0]);
      case "listRecent": return store.listRecent(a[0], a[1], a[2]);
      case "sql": return beside((db) => void db.exec(a[0]));
      case "dump": return beside(dump);
      case "exists": return existsSync(join(root, a[0]));
      case "lock": {
        const lock = join(home, "maintenance.lock");
        if (a[0] === null) rmSync(lock, { force: true });
        else writeFileSync(lock, a[0].replaceAll("$PID", String(process.pid)));
        return undefined;
      }
      case "file": {
        mkdirSync(dirname(join(root, a[0])), { recursive: true });
        return writeFileSync(join(root, a[0]), a[1]);
      }
      case "dir": return void mkdirSync(join(root, a[0]), { recursive: true });
      // The call is made and nobody waits for it yet.
      case "start": {
        const promise = run([a[1], ...a.slice(2)]);
        promise.catch(() => {});
        started.set(a[0], promise);
        return undefined;
      }
      case "await": return started.get(a[0]);
      case "saveDeep": {
        const [over, field, shape, depth] = a;
        const deep = nest(shape, depth);
        const property = field === "args" ? { lastToolCall: { toolName: "t", args: { v: deep } } }
          : field === "touchedFiles" ? { touchedFiles: [deep] }
          : { [field]: deep };
        return store.save(cp({ ...over, ...property }) as any);
      }
      case "rowDeep": {
        const [taskId, shape, depth] = a;
        const payload = JSON.stringify({ x: nest(shape, depth) });
        return beside((db) => void db.prepare(
          "INSERT INTO task_checkpoints (task_id, chat_id, timestamp, stage, payload, user_id) VALUES (?, 'chat-1', 5, 'manual_pause', ?, NULL)",
        ).run(taskId, payload));
      }
      case "stored": return beside((db) => db.prepare(
        "SELECT length(payload) AS length, substr(payload, 1, 250) AS head, substr(payload, -120) AS tail FROM task_checkpoints WHERE task_id = ?",
      ).get(a[0]));
      case "loadShape": return summary(await store.loadByTaskId(a[0]));
      case "listShape": return (await store.listRecent(a[0])).map(summary);
      default: throw new Error(`unknown step ${op}`);
    }
  };
  // A blob column reaches the caller as a Buffer; keep it as `JSON.stringify` shows one.
  const plain = (value: any): any =>
    Buffer.isBuffer(value) ? value.toJSON()
    : Array.isArray(value) ? value.map(plain)
    : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, plain(v)]))
    : value;
  const results: unknown[] = [];
  for (const step of steps) {
    try {
      results.push({ ok: encode(plain(await run(step))) });
    } catch (error: any) {
      results.push({
        err: { name: error.name, message: clean(String(error.message)), code: error.code ?? null },
      });
    }
  }
  store.close();
  rmSync(root, { recursive: true, force: true });
  record.case(name, "session", [relative, options.from ?? null, steps], () => results);
}

const NOW = 1_780_000_000_000;
const cp = (over: Record<string, unknown> = {}) => ({
  taskId: "task_1",
  chatId: "chat-1",
  timestamp: NOW,
  stage: "budget_exceeded",
  lastUserMessage: "please finish the task",
  touchedFiles: [],
  ...over,
});
const save = (over: Record<string, unknown> = {}): Step => ["save", cp(over)];
const id = (taskId: string): Step => ["loadByTaskId", taskId];
const open = (name: string, steps: Step[], options?: Options) =>
  session(name, [["init"], ...steps], options);

// The tests of `task-checkpoint-store.test.ts`.
await open("test: legacy save", [save({ taskId: "task-legacy" }), ["loadLatest", "chat-1"], ["dump"]]);
await open("test: back-compat", [save({ taskId: "task-a", userId: "user-A" }), ["loadLatest", "chat-1"]]);
await open("test: user match", [save({ taskId: "task-a", userId: "user-A" }), ["loadLatest", "chat-1", "user-A"]]);
await open("test: legacy fallback", [
  save({ taskId: "task-a", userId: "user-A" }),
  save({ taskId: "task-legacy", timestamp: NOW - 1000 }),
  ["loadLatest", "chat-1", "user-B"],
]);
await open("test: strict isolation", [save({ taskId: "task-a", userId: "user-A" }), ["loadLatestForUser", "chat-1", "user-B"]]);
await open("test: shared chat", [
  save({ taskId: "task-a", chatId: "chat-shared", userId: "user-A" }),
  save({ taskId: "task-b", chatId: "chat-shared", userId: "user-B", timestamp: NOW + 1000 }),
  ["loadLatestForUser", "chat-shared", "user-A"],
  ["loadLatestForUser", "chat-shared", "user-B"],
  ["loadLatestForUser", "chat-shared", "user-C"],
]);
await open("test: empty user id", [save({ userId: "user-A" }), ["loadLatestForUser", "chat-1", ""]]);
await open("test: listRecent filter", [
  save({ taskId: "task-a", userId: "user-A" }),
  save({ taskId: "task-b", userId: "user-B", timestamp: NOW + 1 }),
  save({ taskId: "task-legacy", timestamp: NOW + 2 }),
  ["listRecent", "chat-1", 10, "user-A"],
]);
await open("test: migrate idempotent", [
  ["close"], ["init"], save({ taskId: "task-after-remigrate", userId: "user-A" }), ["dump"], ["close"], ["init"], ["dump"],
]);
await open("test: legacy NULL rows", [
  save({ taskId: "legacy-null-userid-row", timestamp: NOW - 5000 }),
  ["loadLatest", "chat-1"],
  ["loadLatestForUser", "chat-1", "user-A"],
]);
await open("test: concurrent save", [
  save({ taskId: "task-concurrent" }),
  save({ taskId: "task-concurrent", timestamp: NOW + 500, stage: "manual_pause" }),
  id("task-concurrent"),
  ["dump"],
]);
await open("test: channel round-trip", [
  save({ taskId: "task-web", chatId: "conn-5b1d", userId: "profile-7", channelType: "web", conversationId: "profile-7" }),
  id("task-web"),
]);
await open("test: clamps channel", [
  save({ taskId: "task-long-route", channelType: "w".repeat(5000), conversationId: "c".repeat(5000) }),
  id("task-long-route"),
]);
await open("test: change review id", [
  save({ taskId: "task-with-review", changeReviewId: "9f3a1c2d", userId: "user-A" }),
  ["loadLatest", "chat-1"], id("task-with-review"), ["loadLatestForUser", "chat-1", "user-A"], ["listRecent", "chat-1"],
]);
await open("test: no review id", [
  save({ taskId: "task-no-review" }), save({ taskId: "task-empty-review", changeReviewId: "" }),
  id("task-no-review"), id("task-empty-review"),
]);
await open("test: clamps review id", [save({ taskId: "task-long-review", changeReviewId: "x".repeat(5000) }), id("task-long-review")]);

// The object shapes the callers build (task-manager.ts, orchestrator.ts), and a resave of what
// was loaded: the payload keeps the caller's key order and unknown keys.
await open("callers: orchestrator", [
  save({ userId: "u", channelType: "web", conversationId: "p", budgetState: { used: 9, budget: 10 } }),
  ["save", { taskId: "t2", chatId: "chat-1", timestamp: NOW, stage: "provider_failed", lastUserMessage: "m", touchedFiles: ["a", "b"] }],
  ["dump"],
]);
await open("callers: task manager", [
  ["save", { inferredIntent: "i", custom: { z: 1, a: [null, true, -0, 1.5] }, taskId: "t", chatId: "chat-1", timestamp: NOW,
    stage: "manual_pause", lastUserMessage: "prompt", touchedFiles: ["x"], userId: undefined, channelType: undefined, changeReviewId: "r" }],
  ["dump"], id("t"), ["listRecent", "chat-1", undefined, undefined],
]);
await open("callers: integer keys", [
  ["save", { b: 1, "10": 2, "2": 3, ...cp({ taskId: "keys" }), "__proto__x": 4 }],
  ["dump"], id("keys"),
]);

// Values the types forbid and the code passes on.
const odd: Array<[string, unknown]> = [
  ["absent", undefined], ["null", null], ["true", true], ["number", 7], ["fraction", 7.5],
  ["object", {}], ["empty array", []], ["one-element array", ["solo"]], ["two-element array", ["a", "b"]],
  ["nested array", [["a"]]], ["empty string", ""], ["NaN", NaN], ["infinity", Infinity], ["string", "later"],
];
for (const field of ["taskId", "chatId", "timestamp", "stage", "userId", "lastUserMessage", "touchedFiles",
  "inferredIntent", "changeReviewId", "channelType", "conversationId"]) {
  for (const [label, value] of odd) {
    await open(`odd ${field}: ${label}`, [save({ [field]: value }), ["dump"], ["loadLatest", "chat-1"], ["listRecent", "chat-1", 5]]);
  }
}
await open("odd: two plain objects", [save({ taskId: {}, chatId: {} })]);

// Limits.
for (const limit of [undefined, null, 0, 1, 2, -1, 2.5, NaN, Infinity, 1e19]) {
  await open(`limit ${String(limit)} ${typeof limit}`, [
    save({ taskId: "a" }), save({ taskId: "b", timestamp: NOW + 1 }), save({ taskId: "c", timestamp: NOW + 2 }),
    ["listRecent", "chat-1", limit], ["listRecent", "chat-1", limit, "user-A"],
  ]);
}

// Cuts through surrogate pairs, and lone surrogates the caller hands in.
const astral = "\u{1F3AE}";
await open("cut: task and chat id", [
  save({ taskId: "t".repeat(255) + astral, chatId: "c".repeat(255) + astral, userId: "user-A" }),
  ["dump"],
  id("t".repeat(255) + astral), id("t".repeat(255) + "\ud83c"), id("t".repeat(255) + "�"),
  ["loadLatest", "c".repeat(255) + astral], ["loadLatest", "c".repeat(255) + "\ud83c"],
  ["clear", "t".repeat(255) + "\ud83c"], id("t".repeat(255) + "�"),
]);
await open("cut: long ids are not found by themselves", [
  save({ taskId: "t".repeat(300), chatId: "c".repeat(300), userId: "u".repeat(300) }),
  id("t".repeat(300)), id("t".repeat(256)), ["loadLatest", "c".repeat(300)],
  ["loadLatestForUser", "c".repeat(256), "u".repeat(300)], ["clear", "t".repeat(300)], id("t".repeat(256)),
]);
await open("cut: message, intent, files", [
  save({ taskId: "m", lastUserMessage: "m".repeat(7999) + astral, inferredIntent: "i".repeat(1999) + astral,
    channelType: "w".repeat(63) + astral, conversationId: "v".repeat(255) + astral, changeReviewId: "r".repeat(127) + astral,
    touchedFiles: Array.from({ length: 203 }, (_, i) => `f${i}`) }),
  ["dump"], id("m"),
]);
await open("lone surrogates given", [
  save({ taskId: "a\ud800", chatId: "\udc00", userId: "\ud83d", stage: "s\ud800", lastUserMessage: "\udfff x" }),
  ["dump"], id("a\ud800"), id("a�"), ["loadLatest", "\udc00"], ["loadLatestForUser", "�", "�"],
]);
await open("nul characters", [save({ taskId: "a\u0000b", chatId: "c\u0000d" }), ["dump"], id("a\u0000b"), id("a"), ["loadLatest", "c\u0000d"]]);

// Ties on the timestamp: no total order in the statements.
for (const [name, ids] of [["ascending", ["a", "b", "c"]], ["descending", ["c", "b", "a"]]] as const) {
  await open(`ties ${name}`, [
    ...ids.map((taskId) => save({ taskId, userId: "user-A" })),
    ["loadLatest", "chat-1"], ["loadLatest", "chat-1", "user-A"], ["loadLatestForUser", "chat-1", "user-A"],
    ["listRecent", "chat-1"], ["listRecent", "chat-1", 2, "user-A"],
    save({ taskId: ids[0], userId: "user-A", stage: "manual_pause" }),
    ["loadLatest", "chat-1"], ["listRecent", "chat-1"],
  ]);
}

// Rows another writer left.
const insert = (taskId: string, payload: string, more: { userId?: string; timestamp?: string; stage?: string } = {}): Step => [
  "sql",
  `INSERT INTO task_checkpoints (task_id, chat_id, timestamp, stage, payload, user_id) VALUES ('${taskId}', 'chat-1', ${more.timestamp ?? "5"}, ${more.stage ?? "'column-stage'"}, ${payload}, ${more.userId ?? "NULL"})`,
];
const payloads: Array<[string, string]> = [
  ["array", "'[1,2]'"], ["empty-array", "'[]'"], ["string", "'\"x\"'"], ["number", "'12'"], ["zero", "'0'"],
  ["null", "'null'"], ["true", "'true'"], ["broken", "'{\"a\":'"], ["empty", "''"], ["empty-object", "'{}'"],
  ["bom", "cast(x'EFBBBF7B7D' AS TEXT)"], ["bad-utf8", "cast(x'7B226D223A22EDA080C0AFE282227D' AS TEXT)"],
  ["blob", "x'7B226D223A317D'"], ["blob-bad", "x'FF'"], ["spaces", "'  {\"m\": 1}  '"],
  ["stage-null", "'{\"stage\":null}'"], ["stage-zero", "'{\"stage\":0}'"], ["stage-empty", "'{\"stage\":\"\"}'"],
  ["user-in-payload", "'{\"userId\":\"from-payload\",\"z\":1,\"taskId\":\"other\"}'"],
  ["user-empty", "'{\"userId\":\"\"}'"], ["user-number", "'{\"userId\":7}'"],
  ["files-text", "'{\"touchedFiles\":\"a\"}'"], ["files-mixed", "'{\"touchedFiles\":[1,null,{}]}'"],
  ["proto", "'{\"__proto__\":{\"a\":1}}'"], ["dupe-keys", "'{\"m\":1,\"n\":2,\"m\":3}'"],
  ["lone-escape", "'{\"m\":\"\\ud800\"}'"], ["big-number", "'{\"m\":1e400,\"n\":-0,\"o\":9007199254740993}'"],
];
for (const [name, payload] of payloads) {
  await open(`row payload ${name}`, [insert("r", payload), id("r"), ["listRecent", "chat-1"]]);
}
await open("row user column wins", [insert("r", "'{\"userId\":\"payload\"}'", { userId: "'column'" }), id("r")]);
await open("row user column empty", [insert("r", "'{\"userId\":\"payload\"}'", { userId: "''" }), id("r")]);
await open("row user column blob", [insert("r", "'{}'", { userId: "x'01'" }), id("r")]);
for (const [name, timestamp] of [["text", "'soon'"], ["numeric-text", "'12'"], ["real", "1.25"], ["huge", "9007199254740993"],
  ["blob", "x'0102'"], ["infinity", "9e999"]] as const) {
  await open(`row timestamp ${name}`, [insert("r", "'{}'", { timestamp }), id("r"), ["dump"]]);
}
await open("row stage blob", [insert("r", "'{}'", { stage: "x'41'" }), id("r")]);
await open("a broken row takes a place of the limit", [
  insert("bad", "'nope'", { timestamp: "9" }), insert("good", "'{}'", { timestamp: "8" }),
  ["listRecent", "chat-1", 1], ["loadLatest", "chat-1"], ["listRecent", "chat-1", 2],
]);

// Lifecycle.
const calls: Step[] = [
  save(), ["loadLatest", "chat-1"], ["loadLatestForUser", "chat-1", "u"], ["loadLatestForUser", "chat-1", ""],
  id("x"), ["loadByTaskIdSync", "x"], ["clear", "x"], ["listRecent", "chat-1"],
];
await session("before initialize", calls);
await open("after close", [["close"], ["close"], ...calls]);
await open("initialize twice", [save(), ["init"], id("task_1"), ["close"], ["init"], id("task_1")]);
await open("clear", [save(), ["clear", "task_1"], id("task_1"), ["clear", "never"], save(), id("task_1")]);
await open("upsert replaces every column", [
  save({ userId: "u1" }), save({ chatId: "chat-2", timestamp: 4, stage: "manual_pause" }), ["dump"], id("task_1"),
]);
const live = `{"pid":$PID,"startedAtIso":"2026-01-02T03:04:05.000Z","purpose":"restore"}`;
await session("maintenance refuses initialize", [["lock", live], ["init"], ["exists", DB], ...calls, ["lock", null], ["init"], save(), id("task_1")]);
await session("maintenance: dead holder", [["lock", live.replace("$PID", "999999999")], ["init"], save()]);
await open("maintenance does not stop an open store", [["lock", live], save(), id("task_1"), ["init"], save({ taskId: "old" }), id("old")]);
await session("maintenance over a store that was closed", [["init"], ["close"], ["lock", live], ["init"], save(), ["close"], save()]);

// Where the file goes.
await session("directory made", [["exists", "deep/er/x.db"], ["init"], ["exists", "deep/er/x.db"]], { path: "deep/er/x.db" });
await session("directory is a file", [["file", "plain", "x"], ["init"]], { path: "plain/x.db" });
await session("directory through a file", [["file", "plain", "x"], ["init"]], { path: "plain/below/x.db" });
await session("path is a directory", [["dir", "db/task-checkpoints.db"], ["init"], save()]);
await session("trailing space", [["init"], ["exists", "db/x.db"], ["exists", "db/x.db "], save(), ["dump"]], { path: "db/x.db " });
await session("not a database", [["file", DB, "plain text, not a database. ".repeat(40)], ["init"], save()]);
await session("a failed initialize leaves the statements of the first", [
  ["init"], save(), ["dir", "other"], ["lock", live], ["init"], save({ taskId: "second" }), ["lock", null], id("second"),
]);
await session("a table that lacks columns", [
  ["dir", "db"], ["sql", "CREATE TABLE task_checkpoints (task_id TEXT PRIMARY KEY, chat_id TEXT, timestamp INTEGER)"],
  ["init"], save(), id("x"), ["dump"],
]);
await session("a table without a key", [
  ["dir", "db"], ["sql", "CREATE TABLE task_checkpoints (task_id TEXT, chat_id TEXT, timestamp INTEGER, stage TEXT, payload TEXT)"],
  ["init"], save(), ["dump"],
]);
await session("a view in the way", [["dir", "db"], ["sql", "CREATE VIEW task_checkpoints AS SELECT 1 AS task_id"], ["init"], save()]);

// The historical database.
await open("legacy: opened and read", [
  ["dump"], id("legacy-1"), ["loadLatest", "chat-1"], ["loadLatest", "chat-1", "user-A"], ["loadLatestForUser", "chat-1", "user-A"],
  ["listRecent", "chat-2"],
  save({ taskId: "after", userId: "user-A", timestamp: 2e12 }), ["loadLatest", "chat-1", "user-A"], ["dump"],
  ["close"], ["init"], ["dump"],
], { from: "legacy" });
await session("legacy: as written", [["dump"]], { from: "legacy" });
await session("legacy: opened", [["init"], ["close"], ["dump"]], { from: "legacy" });
await session("fresh: opened", [["init"], ["close"], ["dump"]]);
await session("legacy: opened under maintenance", [["lock", live], ["init"], ["dump"]], { from: "legacy" });

// Random sessions.
const words = () => pick(["", "a", "chat-1", "chat-2", "user-A", "user-B", "é", "İ", astral, "\ud800", "x y", "'\"\\", "\n\t", " ", " "]) + (chance(0.2) ? pick(["1", "2", astral]) : "");
const ids = ["t0", "t1", "t2", "t3", "t4", astral, "a'b"];
const chats = ["chat-1", "chat-2", astral, ""];
const users = ["user-A", "user-B", "", undefined];
const times = () => pick([NOW, NOW + 1, NOW + 2, 0, -1, 1.5, 1e21, -0, 3, 3, Math.floor(rand() * 1000)]);
const shuffled = (entries: Array<[string, unknown]>) => {
  for (let i = entries.length - 1; i > 0; i--) {
    const j = Math.floor(rand() * (i + 1));
    [entries[i], entries[j]] = [entries[j]!, entries[i]!];
  }
  return Object.fromEntries(entries);
};
const checkpoint = () => {
  const entries: Array<[string, unknown]> = [
    ["taskId", pick(ids)], ["chatId", pick(chats)], ["timestamp", times()],
    ["stage", pick(["budget_exceeded", "provider_failed", "manual_pause"])],
    ["lastUserMessage", words()], ["touchedFiles", chance(0.5) ? [] : [words(), words()]],
  ];
  if (chance(0.6)) entries.push(["userId", pick(users)]);
  if (chance(0.3)) entries.push(["channelType", words()]);
  if (chance(0.3)) entries.push(["conversationId", words()]);
  if (chance(0.3)) entries.push(["changeReviewId", words()]);
  if (chance(0.3)) entries.push(["inferredIntent", words()]);
  if (chance(0.3)) entries.push(["lastToolCall", { toolName: words(), args: { n: times(), s: words() }, ...(chance(0.5) ? { error: words() } : {}) }]);
  if (chance(0.2)) entries.push(["budgetState", { used: rand() * 1000, budget: 1000 }]);
  if (chance(0.2)) entries.push([words() || "k", words()]);
  return shuffled(entries);
};
for (let n = 0; n < 200; n++) {
  const steps: Step[] = [];
  const length = 4 + Math.floor(rand() * 24);
  for (let i = 0; i < length; i++) {
    const roll = rand();
    if (roll < 0.45) steps.push(["save", checkpoint()]);
    else if (roll < 0.55) steps.push(["loadLatest", pick(chats), pick(users)]);
    else if (roll < 0.63) steps.push(["loadLatestForUser", pick(chats), pick(["user-A", "user-B", ""])]);
    else if (roll < 0.75) steps.push([pick(["loadByTaskId", "loadByTaskIdSync"]), pick(ids)]);
    else if (roll < 0.8) steps.push(["clear", pick(ids)]);
    else if (roll < 0.95) steps.push(["listRecent", pick(chats), pick([undefined, 1, 3, 10]), pick(users)]);
    else steps.push(["close"], ["init"]);
  }
  steps.push(["dump"]);
  await open(`random ${n}`, steps, chance(0.15) ? { from: "legacy" } : {});
}

// What an independent check of the port found. No random draws from here on.

// Nesting: Node 26 parses any depth and writes plain arrays and objects of any depth.
for (const shape of ["array", "object", "mixed"]) {
  for (const depth of [4999, 5000, 5001, 6000, 20000]) {
    await open(`deep ${shape} ${depth}`, [
      ["saveDeep", { taskId: "saved" }, "x", shape, depth], ["stored", "saved"], ["loadShape", "saved"],
      ["rowDeep", "row", shape, depth], ["loadShape", "row"], ["listShape", "chat-1"],
    ]);
  }
}
for (const field of ["args", "touchedFiles", "budgetState"]) {
  await open(`deep in ${field}`, [["saveDeep", {}, field, "array", 40000], ["stored", "task_1"], ["loadShape", "task_1"]]);
}
await open("deep: 200000 arrays", [["saveDeep", {}, "x", "array", 200000], ["stored", "task_1"], ["loadShape", "task_1"]]);

// The work of a method is done when it is called.
await open("at the call: loaded before the save is awaited", [
  ["start", "a", "save", cp()], ["loadByTaskIdSync", "task_1"], ["await", "a"],
]);
await open("at the call: saves awaited in reverse order", [
  ["start", "a", "save", cp({ timestamp: 1 })], ["start", "b", "save", cp({ timestamp: 2 })],
  ["await", "b"], ["await", "a"], id("task_1"),
]);
await open("at the call: a save nobody awaits", [["start", "a", "save", cp()], id("task_1")]);
await open("at the call: reads and clear", [
  ["start", "a", "loadByTaskId", "task_1"], save({ userId: "u" }), ["await", "a"],
  ["start", "b", "loadLatest", "chat-1"], ["start", "c", "listRecent", "chat-1"],
  ["start", "e", "loadLatestForUser", "chat-1", "u"], ["start", "d", "clear", "task_1"], id("task_1"),
  ["await", "e"], ["await", "d"], ["await", "c"], ["await", "b"],
]);
await session("at the call: before initialize", [
  ["start", "a", "save", cp()], ["start", "b", "loadByTaskId", "task_1"], ["init"], ["await", "a"], ["await", "b"], id("task_1"),
]);

// Another connection changes the schema under an open store.
const reads: Step[] = [
  id("task_1"), ["loadByTaskIdSync", "task_1"], ["loadLatest", "chat-1"], ["loadLatest", "chat-1", "u"],
  ["loadLatestForUser", "chat-1", "u"], ["listRecent", "chat-1"], ["listRecent", "chat-1", 5, "u"],
];
const COLUMNS = "task_id TEXT PRIMARY KEY, chat_id TEXT NOT NULL, timestamp INTEGER NOT NULL, stage TEXT NOT NULL, payload TEXT NOT NULL, user_id TEXT";
const changes: Array<[string, string]> = [
  ["a column dropped", "DROP INDEX idx_checkpoints_chat_user_ts; ALTER TABLE task_checkpoints DROP COLUMN user_id"],
  ["the columns in another order", "DROP TABLE task_checkpoints; CREATE TABLE task_checkpoints (user_id TEXT, payload TEXT, stage TEXT, timestamp INTEGER, chat_id TEXT, task_id TEXT PRIMARY KEY)"],
  ["a column renamed", "ALTER TABLE task_checkpoints RENAME COLUMN payload TO body"],
  ["the stage column renamed", "ALTER TABLE task_checkpoints RENAME COLUMN stage TO phase"],
  ["a column added", "ALTER TABLE task_checkpoints ADD COLUMN note TEXT DEFAULT 'n'"],
  ["the table dropped", "DROP TABLE task_checkpoints"],
];
for (const [name, change] of changes) {
  for (const readFirst of [false, true]) {
    await open(`schema: ${name}${readFirst ? " after reads" : ""}`, [
      save({ userId: "u" }), ...(readFirst ? reads : []), ["sql", change], ...reads,
      save({ userId: "u", taskId: "later", timestamp: NOW + 1 }), ...reads, id("later"), ["clear", "later"], ["dump"],
    ]);
  }
}
await open("schema: reordered before the first row", [
  ["sql", changes[1]![1]], save({ userId: "u" }), ...reads, ["dump"],
]);

// A statement that cannot be prepared: those before it stay.
const TRIGGER = "CREATE TRIGGER t AFTER DELETE ON task_checkpoints BEGIN INSERT INTO nosuch VALUES (1); END";
await session("the last statement cannot be prepared", [
  ["dir", "db"], ["sql", `CREATE TABLE task_checkpoints (${COLUMNS}); ${TRIGGER}`], ["init"], save({ userId: "u" }),
  ...reads, ["clear", "task_1"], id("task_1"), ["sql", "DROP TRIGGER t"], ["clear", "task_1"], ["init"], ["clear", "task_1"], id("task_1"),
]);
await session("a later initialize cannot prepare the last statement", [
  ["init"], save(), ["sql", TRIGGER], ["init"], ["clear", "task_1"], save({ taskId: "second" }), id("second"),
  ["clear", "second"], id("second"), ["close"], ["clear", "task_1"], ["init"], id("task_1"), ["clear", "task_1"],
]);

// NUL in the path: SQLite takes the name up to it, `mkdirSync` refuses it.
await session("nul in the file name", [
  ["init"], ["exists", "db/cp"], ["exists", "db/cp\u0000.db"], save(), id("task_1"), ["dump"],
], { path: "db/cp\u0000.db" });
const refusedDirectories = [
  "a\u0000b", "a'\u0000b", "a'\"\u0000", "'`\"${\u0000", "é\u0000\n\t\r\b\f\\\u0001\u001f\u007f\u0085🎮",
  `${"x".repeat(150)}\u0000`, `ab\n\u0000${"z".repeat(80)}\n`, `\u0000${"q".repeat(70)}`, `a'\n\u0000${"q".repeat(75)}`,
];
for (const [i, dir] of refusedDirectories.entries()) {
  await session(`nul in the directory ${i}`, [["init"], save()], { path: `${dir}/cp.db`, from: "verbatim" });
}

// A lock holder whose words cannot be turned into text.
await session("maintenance: a purpose with a toString of its own", [
  ["lock", live.replace('"restore"', '{"toString":1}')], ["init"], save(),
]);

// `clearRun`: a task's row and the rows of its steps, by a prefix compare and not by `LIKE`.
const saved = (...ids: string[]): Step[] => ids.map((taskId) => save({ taskId }));
const cleared = (name: string, ids: string[], ...targets: string[]) =>
  open(`clear run: ${name}`, [...saved(...ids), ...targets.flatMap((t): Step[] => [["clearRun", t], ["dump"]])]);
await cleared("own row and its steps", ["task_1", "task_1:n1", "task_1:n2:x", "task_1:", "task_10", "task_1;n", "xtask_1:n", "task"], "task_1");
await cleared("a step id takes only what is below it", ["a", "a:b", "a:b:c", "a:bc"], "a:b", "never");
await cleared("empty id", ["", ":x", "a", "a:b"], "");
await cleared("case and wildcards", ["T", "T:n", "t", "t:n", "%:n", "_:n", "ab:n"], "t", "%", "_");
await cleared("quotes", ["a'b", "a'b:n", "a", 'q"', 'q":n'], "a'b", 'q"');
await cleared("an id that save cut", ["x".repeat(300), `${"y".repeat(250)}:node-1`], "x".repeat(300), "x".repeat(256), "y".repeat(250));
await cleared("nul in the id", ["a\u0000b", "a\u0000b:n", "a\u0000c:n", "a", "a:n"], "a\u0000b", "a");
await cleared("astral", [astral, `${astral}:n`, `${astral}x`, `${astral}${astral}:n`], astral);
await cleared("lone surrogates", ["\ud800", "\ud800:n", "\ufffd:n", "\udc00:n"], "\ud800");
await open("clear run: rows other writers left", [
  ["save", cp({ taskId: undefined })], insert("5", "'{}'"), insert("5:n", "'{}'"), insert("6", "'{}'"),
  ["sql", "INSERT INTO task_checkpoints (task_id, chat_id, timestamp, stage, payload, user_id) VALUES (x'37', 'chat-1', 5, 's', '{}', NULL), (x'373A6E', 'chat-1', 5, 's', '{}', NULL)"],
  ["clearRun", "5"], ["clearRun", "7"], ["clearRun", ""], ["dump"],
]);
await session("clear run: before initialize", [["clearRun", "x"]]);
await open("clear run: after close", [save(), ["close"], ["clearRun", "task_1"], ["init"], ["clearRun", "task_1"], id("task_1")]);
await open("clear run: under maintenance", [save(), ["lock", live], ["clearRun", "task_1"], id("task_1")]);
await open("clear run: at the call", [
  save(), save({ taskId: "task_1:n" }), ["start", "a", "clearRun", "task_1"], id("task_1"), id("task_1:n"), ["await", "a"],
]);
await session("clear run: the statement cannot be prepared", [
  ["dir", "db"], ["sql", `CREATE TABLE task_checkpoints (${COLUMNS}); ${TRIGGER}`], ["init"], save(),
  ["clearRun", "task_1"], ["sql", "DROP TRIGGER t"], ["clearRun", "task_1"], ["init"], ["clearRun", "task_1"], id("task_1"),
]);
await open("clear run: the table changed", [
  save(), ["sql", "ALTER TABLE task_checkpoints RENAME COLUMN task_id TO other"], ["clearRun", "task_1"],
  ["sql", "DROP TABLE task_checkpoints"], ["clearRun", "task_1"],
]);

// Held out: with `SB_SEED` set, sessions drawn at random around `clearRun` are added.
if (process.env.SB_SEED !== undefined) {
  const parts = ["", "a", "A", "b", ":", "%", "_", "'", " ", "\u0000", "n1", "é", "\ud83c\udfae", "\ud800",
    "x".repeat(254), "x".repeat(255), "x".repeat(256)];
  const anId = () => Array.from({ length: 1 + Math.floor(rand() * 3) }, () => pick(parts)).join(chance(0.5) ? ":" : "");
  for (let n = 0; n < 200; n++) {
    const ids = Array.from({ length: 2 + Math.floor(rand() * 6) }, anId);
    const some = () => (chance(0.75) ? pick(ids) : chance(0.5) ? pick(ids).slice(0, 1 + Math.floor(rand() * 3)) : anId());
    const steps: Step[] = saved(...ids);
    for (let k = 1 + Math.floor(rand() * 5); k > 0; k--) {
      steps.push(["clearRun", some()], chance(0.6) ? ["dump"] : id(some()));
      if (chance(0.3)) steps.push(save({ taskId: some() }));
    }
    await open(`held out clear run ${n}`, [...steps, ["dump"]], chance(0.1) ? { from: "legacy" } : {});
  }
}

record.write();
