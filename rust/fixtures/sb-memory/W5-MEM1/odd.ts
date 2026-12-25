// Records what the original does with stored rows whose members are not what their names say, and
// how many microtasks each async function takes.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-memory/W5-MEM1/odd.ts \
//        rust/fixtures/sb-memory/W5-MEM1/odd.json
//
// SB_SEED draws other inputs, and more of them.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { createLogger } from "../../../../src/utils/logger.js";
import * as sqlite from "../../../../src/memory/unified/agentdb-sqlite.js";
import * as vector from "../../../../src/memory/unified/agentdb-vector.js";
import { MemoryConsolidationEngine, ownershipKey } from "../../../../src/memory/unified/consolidation-engine.js";
import { UserProfileStore, resolveAutonomousModeWithDefault } from "../../../../src/memory/unified/user-profile-store.js";
import { TaskExecutionStore } from "../../../../src/memory/unified/task-execution-store.js";
import { matchesRetrievalFilters } from "../../../../src/memory/retrieval-filters.js";
import { createHNSWVectorStore } from "../../../../src/rag/hnsw/hnsw-vector-store.js";
import { HnswWriteMutex } from "../../../../src/memory/unified/hnsw-write-mutex.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_500_000_000_000;
pin({ now: NOW });
const logger: any = createLogger("error", join(mkdtempSync(join(tmpdir(), "sb-mem-odd-")), "record.log"));
for (const level of ["debug", "info", "warn", "error"]) logger[level] = () => {};

const rand = random(Number(process.env.SB_SEED ?? 1));
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const record = recorder("W5-MEM1");
const thrown = (e: any) => `${e?.name}: ${e?.message}`;

// --- what both sides mask: the clock's times and the random ids -----------------------------------
function mask(value: unknown): unknown {
  const ids = new Map<string, string>();
  const text = (s: string) =>
    s
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => {
        if (!ids.has(id)) ids.set(id, `<u${ids.size + 1}>`);
        return ids.get(id)!;
      })
      .replace(/\d{13}/g, (n) => (Math.abs(Number(n) - NOW) < 1e10 ? `T${Number(n) - NOW}` : n));
  const walk = (v: unknown): unknown => {
    if (typeof v === "number") return Math.abs(v - NOW) < 1e10 ? `T${v - NOW}` : v;
    if (typeof v === "string") return text(v);
    if (Array.isArray(v)) return v.map(walk);
    if (v && typeof v === "object") {
      return Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined).map(([k, x]) => [text(k), walk(x)]));
    }
    return v;
  };
  return walk(value);
}

async function step(trace: unknown[], name: string, call: () => unknown): Promise<void> {
  try {
    trace.push([name, "ok", (await call()) ?? null]);
  } catch (e) {
    trace.push([name, "err", thrown(e)]);
  }
}

// --- odd rows ------------------------------------------------------------------------------------
const FIELDS = ["id", "content", "type", "tier", "domain", "importance", "importanceScore", "embedding",
  "embeddingProvenance", "createdAt", "lastAccessedAt", "accessCount", "tags", "archived", "metadata",
  "chatId", "userId", "projectId", "shared", "version", "hnswIndex", "expiresAt", "decayedAt"];
const rowsOf = (db: any, sql: string) => db.prepare(sql).all().map((r: any) => Object.values(r));

function openRows(rows: any[]) {
  const db = new Database(":memory:");
  db.exec(sqlite.MEMORY_SCHEMA_SQL);
  sqlite.ensureConsolidationColumns(db);
  const put = db.prepare("INSERT INTO memories (id, key, value, metadata, embedding, created_at, updated_at) VALUES (?, 'k', ?, ?, ?, ?, ?)");
  for (const r of rows) {
    const blob = Array.isArray(r.embedding) ? Buffer.from(new Float32Array(r.embedding).buffer) : r.embedding;
    put.run(r.id, r.value, r.metadata, blob, NOW - r.age, NOW - 1);
  }
  const ctx: any = { dbPath: "/nonexistent-sb-memory", sqliteDb: db, sqliteInitFailed: false, sqliteStatements: new Map(), entries: new Map() };
  sqlite.prepareSqliteStatements(ctx);
  return ctx;
}

async function odd(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const ctx = openRows(world.rows);
  const db = ctx.sqliteDb;
  const dump = (name: string) => {
    trace.push([`${name} map`, [...ctx.entries.values()].map((e: any) => FIELDS.map((f) => e[f] ?? null))]);
    trace.push([`${name} rows`, rowsOf(db, "SELECT id, key, value, metadata, hex(embedding), consolidated_into FROM memories ORDER BY rowid")]);
  };
  await sqlite.loadEntriesWithoutHnsw(ctx);
  dump("load");
  const entries: any[] = [...ctx.entries.values()];
  const config: any = { dimensions: 4, embeddingProvider: () => [], embeddingProviderId: "embedder-a" };
  trace.push(["matches", world.filters.map((f: any) => entries.map((e) => matchesRetrievalFilters(e, f, NOW)))]);
  trace.push(["keys", entries.map((e) => ownershipKey(e))]);
  trace.push(["reembed", entries.map((e) => vector.needsReEmbedding(config, e)), vector.countEntriesNeedingReEmbedding({ config, entries: ctx.entries }), entries.map((e) => vector.canEnterIndex(config, e))]);
  for (const e of entries) await step(trace, "persist", () => sqlite.persistEntry(ctx, e));
  dump("persist");
  for (const e of entries) e.decayedAt ??= NOW - 3;
  sqlite.persistDecayedEntries(ctx, entries.map((e) => e.id));
  trace.push(["decayed", rowsOf(db, "SELECT * FROM memory_decay ORDER BY id")]);

  const hnsw = {
    async search() {
      return [...ctx.entries.keys()].map((id) => ({ id, score: 0.9 }));
    },
    async remove(ids: string[]) {
      trace.push(["remove", [...ids]]);
    },
    async upsert(list: any[]) {
      trace.push(["upsert", list.map((v) => [v.id, v.vector, v.chunk.content, v.addedAt])]);
    },
  };
  const terms = (name: string) => (list: string[]) => void trace.push([name, [...list]]);
  const engine = new MemoryConsolidationEngine({
    sqliteDb: db,
    entries: ctx.entries,
    hnswStore: hnsw,
    hnswWriteMutex: new HnswWriteMutex(),
    textIndex: { addDocument: terms("add"), removeDocument: terms("drop") },
    config: { enabled: true, idleMinutes: 5, modelTier: "fast", threshold: 0.7, batchSize: 10, minClusterSize: 2, maxDepth: 3, minAgeMs: 0 },
    generateEmbedding: async () => [1, 2, 3, 4],
    summarizeWithLLM: async (contents: string[]) => ({ summary: `sum ${contents.length}`, cost: 0.5, model: "m" }),
    eventEmitter: { emit: () => {} },
    logger: { debug: () => {}, info: () => {}, error: () => {}, warn: (m: string, meta: unknown) => void trace.push(["warn", m, meta ?? {}]) },
  } as any);
  await step(trace, "stats", () => engine.getStats());
  await step(trace, "preview", () => engine.preview());
  await step(trace, "run", () => engine.runCycle(new AbortController().signal));
  dump("run");
  const logs = db.prepare("SELECT id FROM consolidation_log ORDER BY rowid").all() as any[];
  if (logs[0] && world.sources !== null) db.prepare("UPDATE consolidation_log SET source_entry_ids = ? WHERE id = ?").run(world.sources, logs[0].id);
  for (const log of logs) await step(trace, "undo", () => engine.undo(log.id));
  dump("undo");
  for (const e of [...ctx.entries.values()]) await step(trace, "again", () => sqlite.persistEntry(ctx, e as any));
  dump("again");
  db.close();
  return mask(trace);
}

const MINUS_ZERO = "minus zero"; // `stringify` writes -0 as 0
const LONE = ["\ud800", "a\ud801", "\udc00b", "😀"];
/** Members rows must share to be merged: often taken from the row before. */
const OWNED = ["tier", "chatId", "userId", "projectId", "embeddingProvenance", "shared"];
let previous: Record<string, unknown> = {};
function oddRow(i: number) {
  const value: Record<string, unknown> = {};
  const put = (name: string, plain: () => unknown, odd: unknown[]) => {
    const v = chance(0.75) ? plain() : pick([undefined, null, ...odd]);
    if (v !== undefined) value[name] = v;
  };
  put("type", () => pick(["note", "project"]), [5, true, ...LONE]);
  value["content"] = chance(0.85) ? pick(["alpha beta", "gamma", ...LONE]) : pick([undefined, null, 5, true, ["one", "two"], ""]);
  put("tags", () => pick([[], ["a"], ["a", "b"]]), ["abc", ["a", 1], [1], ["\ud800"]]);
  put("importance", () => pick(["low", "high"]), [5, ...LONE]);
  put("archived", () => chance(0.5), ["yes", "", 0, 1]);
  put("tier", () => "ephemeral", [5, "nowhere", ...LONE]);
  put("accessCount", () => int(4), ["3", true, 1e21, MINUS_ZERO]);
  put("lastAccessedAt", () => NOW - 9, ["yesterday"]);
  put("expiresAt", () => pick([undefined, NOW + 5, NOW - 5]), [0, "", "abc", "12", true, "1e99"]);
  put("hnswIndex", () => i, ["7"]);
  put("version", () => 2, ["2.0", true]);
  put("importanceScore", () => pick([0.25, 0.75]), ["0.9", "x", true, 1e300, [0.6], [], MINUS_ZERO]);
  put("decayedAt", () => NOW - 4, ["never"]);
  put("persistentOrigin", () => true, [1]);
  put("domain", () => undefined, ["unity", 5, "instinct", ...LONE]);
  put("chatId", () => "c", [5, true, "", "default", { a: 1 }, ...LONE]);
  put("embeddingProvenance", () => "embedder-a", [5, true, [5], "histogram", "unknown", "", ...LONE]);
  put("userId", () => undefined, [5, "ann", "", ...LONE]);
  put("projectId", () => undefined, [5, "p", "", ...LONE]);
  put("shared", () => undefined, [true, "yes", 1]);
  if (i > 0 && chance(0.6)) for (const name of OWNED) {
    if (name in previous) value[name] = previous[name];
    else delete value[name];
  }
  previous = value;
  return {
    id: `o${i}`,
    value: JSON.stringify(value).replaceAll(`"${MINUS_ZERO}"`, "-0"),
    metadata: chance(0.6) ? "{}" : pick(["null", "[3]", "\"s\"", "7", ...LONE.map((u) => JSON.stringify({ userId: u, projectId: "p" })),
      JSON.stringify({ shared: true, userId: 5 }), JSON.stringify({ consolidation: { depth: "2" } }), JSON.stringify({ consolidation: { depth: [9] } }), JSON.stringify({ consolidation: "x" })]),
    embedding: chance(0.8) ? pick([[1, -1, 0.5, 2], [0.5, 0.5, 0.5, 0.5]]) : pick([null, [], "text", "", 7, 0]),
    age: 100 + i,
  };
}

const text = () => pick(["c", "default", "5", "ann", "p", "unity", "\ufffd", "a\ufffd"]);
const maybe = <T>(p: number, v: () => T) => (chance(p) ? v() : undefined);
const oddFilter = () => ({
  chatId: maybe(0.2, text), type: maybe(0.15, () => pick(["note", "project", "\ufffd"])), types: maybe(0.3, () => pick([["note", "project"], ["note", "\ufffd"]])),
  tier: maybe(0.2, () => pick(["ephemeral", "\ufffd"])), domain: maybe(0.15, text), minImportance: maybe(0.3, () => pick([0.5, 0.8])), includeExpired: maybe(0.5, () => true),
  tags: maybe(0.2, () => pick([["a"], ["ab"], ["1"]])), importance: maybe(0.2, () => pick([["low", "medium"], ["\ufffd", "high"]])), includeArchived: maybe(0.4, () => false),
  scope: maybe(0.5, () => ({ chatId: maybe(0.6, text), userId: maybe(0.4, text), projectId: maybe(0.3, text) })),
});
const SOURCES = ["null", "7", "\"o1\"", "[\"o1\",5,null]", "[true]", "[\"o0\",\"o1\"]", "{{", "{\"a\":1}"];
const oddWorld = () => ({
  rows: Array.from({ length: 2 + int(7) }, (_, i) => oddRow(i)),
  filters: Array.from({ length: 12 }, oddFilter),
  sources: chance(0.5) ? null : pick(SOURCES),
});

// --- lists of the task store ------------------------------------------------------------------------
function tasks(world: any): unknown {
  const store = new TaskExecutionStore(new Database(":memory:"));
  store.updateSessionSummary("s", world.items.join(" "), world.items, world.items.slice(1));
  return mask(store.updateExecutionSnapshot("s", { learnedInsights: world.items }));
}

// --- microtasks --------------------------------------------------------------------------------------
async function ticks(make: () => Promise<unknown>): Promise<number> {
  let done = false;
  const settle = () => void (done = true);
  make().then(settle, settle);
  let n = 0;
  while (!done) {
    await undefined;
    n++;
  }
  return n;
}

const STEPS: Record<string, (world: any) => Promise<number>> = {
  async profile({ prefs, call, defaults }) {
    const store = new UserProfileStore(new Database(":memory:"));
    if (prefs) store.upsertProfile("c", { preferences: prefs });
    return ticks(() => call === "set" ? store.setAutonomousMode("c", true) : call === "is" ? store.isAutonomousMode("c") : resolveAutonomousModeWithDefault(store, "c", defaults));
  },
  async load() {
    return ticks(() => sqlite.loadEntriesWithoutHnsw(openRows([])));
  },
  async embed({ provider }) {
    const f = provider === "ok" ? async () => [1] : provider === "fail" ? async () => { throw new Error("no"); } : undefined;
    return ticks(() => vector.embedWithProvenance({ dimensions: 2, embeddingProvider: f } as any, "x"));
  },
  async rebuild({ rows, fromDisk, provider }) {
    const ctx = vectorContext(rows, provider, undefined);
    if (!fromDisk) await sqlite.loadEntriesWithoutHnsw(ctx);
    return ticks(() => vector.rebuildHnswIndex(ctx));
  },
  async reembed({ rows, provider, batch }) {
    const ctx = vectorContext(rows, provider, batch);
    await sqlite.loadEntriesWithoutHnsw(ctx);
    return ticks(() => vector.reEmbedHashEntries(ctx, async () => false, async () => {}));
  },
  async store({ call }) {
    const store = await createHNSWVectorStore(join(mkdtempSync(join(tmpdir(), "sb-mem-store-")), "hnsw"), { dimensions: 4 } as any);
    return ticks(() => call === "search" ? store.search([1, 0, 0, 0], 3) : call === "remove" ? store.remove(["none"]) : store.upsert([]));
  },
  async engine({ rows, call, mutex, fail }) {
    const ctx = openRows(rows);
    await sqlite.loadEntriesWithoutHnsw(ctx);
    const engine = new MemoryConsolidationEngine({
      sqliteDb: ctx.sqliteDb, entries: ctx.entries, textIndex: { addDocument() {}, removeDocument() {} },
      hnswStore: {
        search: async () => [...ctx.entries.keys()].map((id) => ({ id, score: 0.9 })),
        remove: async () => { if (fail) throw new Error("no"); },
        upsert: async () => {},
      },
      hnswWriteMutex: mutex ? new HnswWriteMutex() : undefined,
      config: { threshold: 0.7, batchSize: 10, minClusterSize: 2, maxDepth: 3, minAgeMs: 0 },
      generateEmbedding: async () => [1, 2, 3, 4], summarizeWithLLM: async () => ({ summary: "s", cost: 0, model: "m" }),
      eventEmitter: { emit() {} }, logger: { debug() {}, info() {}, warn() {}, error() {} },
    } as any);
    if (call === "find") return ticks(() => engine.findClusters("ephemeral" as any));
    if (call === "preview") return ticks(() => engine.preview());
    if (call === "run") return ticks(() => engine.runCycle(new AbortController().signal));
    const [cluster] = await engine.findClusters("ephemeral" as any);
    const n = await ticks(() => engine.processCluster(cluster!));
    if (call === "process") return n;
    const { id } = ctx.sqliteDb.prepare("SELECT id FROM consolidation_log").get();
    return ticks(() => engine.undo(id));
  },
};

function vectorContext(rows: any[], provider: string, batch: string | undefined): any {
  const ctx = openRows(rows);
  ctx.config = {
    dimensions: 4, embeddingProviderId: "embedder-a",
    embeddingProvider: async () => { if (provider === "fail") throw new Error("no"); return [1, -1, 1, -1]; },
    embeddingProviderBatch: batch ? async (t: string[]) => { if (batch === "fail") throw new Error("no"); return t.map(() => [1, -1, 1, -1]); } : undefined,
  };
  ctx.hnswStore = { has: () => false, resetDimensions() {}, upsert: async () => {} };
  ctx.writeMutex = new HnswWriteMutex();
  ctx.rebuildInProgress = false;
  ctx.tieringTimer = null;
  ctx.tieringParams = null;
  ctx.stopAutoTiering = () => {};
  return ctx;
}

const plainRows = (count: number, prov: string) =>
  Array.from({ length: count }, (_, i) => ({
    id: `p${i}`, value: JSON.stringify({ type: "note", content: `n${i}`, chatId: "c", tier: "ephemeral", embeddingProvenance: prov }),
    metadata: "{}", embedding: [1, -1, 0.5, 2], age: 10 + i,
  }));

// --- calls that overlap ----------------------------------------------------------------------------
const after = async (n: number) => { for (let i = 0; i < n; i++) await undefined; };

/** Two calls started at once, and a change of what they work on after `at` microtasks. */
async function overlap(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const ctx = vectorContext(world.rows, "ok", world.batch);
  await sqlite.loadEntriesWithoutHnsw(ctx);
  const db = ctx.sqliteDb;
  const said = (name: string, value: unknown) => void trace.push([name, value]);
  ctx.hnswStore = {
    has: () => false,
    resetDimensions() {},
    search: async () => [...ctx.entries.keys()].map((id) => ({ id, score: 0.9 })),
    remove: async (ids: string[]) => {
      said("remove", [...ids]);
      if (world.fail === "remove") throw new Error("no");
    },
    upsert: async (list: any[]) => {
      said("upsert", list.map((v) => [v.id, v.vector, v.chunk.content, v.addedAt]));
      if (world.fail === "upsert") throw new Error("no");
    },
  };
  const terms = (name: string) => (list: string[]) => said(name, [...list]);
  const engine = new MemoryConsolidationEngine({
    sqliteDb: db, entries: ctx.entries, hnswStore: ctx.hnswStore, hnswWriteMutex: ctx.writeMutex,
    textIndex: { addDocument: terms("add"), removeDocument: terms("drop") },
    config: { threshold: 0.7, batchSize: 10, minClusterSize: 2, maxDepth: 3, minAgeMs: 0 },
    generateEmbedding: async () => { said("embed", null); await after(world.embed); return [1, 2, 3, 4]; },
    summarizeWithLLM: async (c: string[]) => { said("summarize", [...c]); await after(world.summarize); return { summary: `sum ${c.length}`, cost: 1, model: "m" }; },
    eventEmitter: { emit() {} },
    logger: { debug() {}, info() {}, error() {}, warn: (m: string, meta: unknown) => void trace.push(["warn", m, meta ?? {}]) },
  } as any);
  const call = async (name: string) => {
    try {
      if (name === "run") said("ran", await engine.runCycle(new AbortController().signal));
      if (name === "preview") said("previewed", await engine.preview());
      if (name === "undo") {
        await engine.undo("log");
        said("undone", null);
      }
      if (name === "rebuild") {
        await vector.rebuildHnswIndex(ctx);
        said("rebuilt", null);
      }
      if (name === "reembed") {
        said("reembedded", await vector.reEmbedHashEntries(ctx, async () => false, async () => {}));
      }
    } catch (e) {
      said(`${name} failed`, thrown(e));
    }
  };
  const change = async () => {
    await after(world.at);
    said("change", null);
    const entry = ctx.entries.get("p1");
    if (world.change === "delete") ctx.entries.delete("p1");
    if (world.change === "replace" && entry) {
      ctx.entries.delete("p1");
      ctx.entries.set("p1", { ...entry });
    }
    if (world.change === "version" && entry) entry.version = 9;
    if (world.change === "content" && entry) entry.content = "other words";
    if (world.change === "refuse") db.exec("CREATE TRIGGER refuse BEFORE INSERT ON memories BEGIN SELECT RAISE(ABORT, 'refused'); END");
    if (world.change === "drop") db.exec("DROP TABLE consolidation_log");
    if (world.change === "finish") db.exec("CREATE TRIGGER finish BEFORE UPDATE ON consolidation_log WHEN NEW.status = 'completed' BEGIN SELECT RAISE(ABORT, 'not finished'); END");
  };
  db.exec("UPDATE memories SET consolidated_into = 'gone', consolidated_at = 1 WHERE id = 'p0'");
  db.exec("INSERT INTO consolidation_log VALUES ('log', 'p2', '[\"p0\",\"none\"]', 0.9, 'm', 0, 1, 1, 'completed', NULL)");
  await Promise.all([...world.calls.map(call), change()]);
  said("map", [...ctx.entries.values()].map((e: any) => [e.id, e.content, e.version ?? null, e.embeddingProvenance ?? null]));
  said("rows", rowsOf(db, "SELECT id, value, consolidated_into FROM memories ORDER BY rowid"));
  if (world.change !== "drop") said("logs", rowsOf(db, "SELECT id, summary_entry_id, source_entry_ids, status FROM consolidation_log ORDER BY rowid"));
  db.close();
  return mask(trace);
}

const CALLS = ["run", "run", "undo", "preview", "rebuild", "reembed"];
const overlapWorld = () => ({
  rows: [...plainRows(3 + int(3), "embedder-a"), ...plainRows(int(3), "histogram").map((r) => ({ ...r, id: `h${r.id}` }))],
  calls: [pick(CALLS), pick(CALLS)], batch: maybe(0.5, () => "ok"), at: int(16), embed: int(4), summarize: int(4),
  fail: maybe(0.3, () => pick(["remove", "upsert"])),
  change: pick(["none", "delete", "replace", "version", "content", "refuse", "drop", "finish"]),
});

// --- record -------------------------------------------------------------------------------------------
const run = async (op: string, name: string, make: any, call: (w: any) => unknown) => {
  const world = JSON.parse(JSON.stringify(make));
  await record.caseAsync(name, op, world, async () => call(structuredClone(world)));
};
for (let i = 0; i < (process.env.SB_SEED ? 400 : 60); i++) await run("odd", `odd ${i}`, oddWorld(), odd);
for (const [i, sources] of [null, null, null, ...SOURCES].entries()) {
  const provenance: any = i < 3 ? [[5], 5, null][i] : "embedder-a";
  const rows = plainRows(3, provenance);
  await run("odd", `odd merge ${i}`, { rows, filters: [], sources }, odd);
}
for (let i = 0; i < (process.env.SB_SEED ? 400 : 60); i++) await run("overlap", `overlap ${i}`, overlapWorld(), overlap);
await run("tasks", "tasks", { items: ["plain", ...LONE, "x\udfff\ud83d"] }, tasks);
const micro = (step: string, world: any) => run("ticks", `ticks ${step} ${JSON.stringify(world).replace(/"rows":\[.*\],?/, `${world.rows?.length} rows `)}`, { step, ...world }, STEPS[step]!);
for (const call of ["set", "is"]) for (const prefs of [undefined, { autonomousMode: true }, { autonomousMode: true, autonomousExpiresAt: NOW - 1 }]) await micro("profile", { call, prefs });
for (const prefs of [undefined, { autonomousMode: false }]) for (const defaults of [undefined, { enabled: true, hours: 2 }]) await micro("profile", { call: "resolve", prefs, defaults });
await micro("load", {});
for (const provider of ["ok", "fail", "none"]) await micro("embed", { provider });
for (const prov of ["embedder-a", "histogram"]) for (const count of [0, 1, 3]) for (const fromDisk of [false, true]) for (const provider of ["ok", "fail"]) await micro("rebuild", { prov, rows: plainRows(count, prov), fromDisk, provider });
for (const count of [0, 1, 3, 65]) for (const provider of ["ok", "fail"]) for (const batch of [undefined, "ok", "fail"]) await micro("reembed", { rows: plainRows(count, "histogram"), provider, batch });
for (const call of ["search", "remove", "upsert"]) await micro("store", { call });
for (const mutex of [false, true]) {
  for (const call of ["find", "preview", "run", "process", "undo"]) await micro("engine", { call, mutex, rows: plainRows(3, "embedder-a") });
  await micro("engine", { call: "process", mutex, fail: true, rows: plainRows(3, "embedder-a") });
  for (const call of ["find", "run"]) await micro("engine", { call, mutex, rows: [] });
}
record.write();
