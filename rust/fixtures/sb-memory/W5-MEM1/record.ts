// Records what the original does in scripted worlds: one case is one world, its `ok` the trace.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-memory/W5-MEM1/record.ts \
//        rust/fixtures/sb-memory/W5-MEM1/cases.json
//
// SB_SEED draws other inputs (heldout.json is recorded with SB_SEED=7041).
import { copyFileSync, existsSync, mkdirSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import { createLogger } from "../../../../src/utils/logger.js";
import * as sqlite from "../../../../src/memory/unified/agentdb-sqlite.js";
import * as vector from "../../../../src/memory/unified/agentdb-vector.js";
import { MemoryConsolidationEngine, ownershipKey, summaryOwnership } from "../../../../src/memory/unified/consolidation-engine.js";
import { UserProfileStore, resolveAutonomousModeWithDefault } from "../../../../src/memory/unified/user-profile-store.js";
import { TaskExecutionStore } from "../../../../src/memory/unified/task-execution-store.js";
import { TextIndex, computeTF, cosineSimilarity, extractTerms } from "../../../../src/memory/text-index.js";
import { hasActiveFilters, matchesRetrievalFilters, matchesScope, toRetrievalFilters } from "../../../../src/memory/retrieval-filters.js";
import { HnswWriteMutex } from "../../../../src/memory/unified/hnsw-write-mutex.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

// Far from any real clock, so that the replay can tell the pinned clock's numbers from the ones a
// database file holds.
const NOW = 1_500_000_000_000;
const FILE = 1_400_000_000_000;
const SEED = Number(process.env.SB_SEED ?? 1);
pin({ now: NOW });
// The modules' lines are taken at the call: the transports behind the logger are streams and lag.
const logger: any = createLogger("debug", join(mkdtempSync(join(tmpdir(), "sb-mem-log-")), "record.log"));
let logged: unknown[] = [];
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta: unknown) => void logged.push(["logline", level, message, meta ?? {}]);
}

const rand = random(SEED);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const some = <T>(p: number, value: () => T): T | undefined => (chance(p) ? value() : undefined);

const record = recorder("W5-MEM1");

// --- what both sides mask -------------------------------------------------------------------
const time = (n: number) =>
  Math.abs(n - NOW) < 1e10 ? `T${n - NOW}` : Math.abs(n - FILE) < 1e10 ? `F${n - FILE}` : undefined;
function mask(value: unknown): unknown {
  const uuids = new Map<string, string>();
  const text = (s: string) =>
    s
      .replace(/[^ "']*\/memory\.db/g, "<db>/memory.db")
      .replace(/idlink_\d{13}_[0-9a-f]{8}/g, "idlink_<id>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => {
        if (!uuids.has(id)) uuids.set(id, `<u${uuids.size + 1}>`);
        return uuids.get(id)!;
      })
      .replace(/\d{13}/g, (n) => time(Number(n)) ?? n);
  const walk = (v: unknown): unknown => {
    if (typeof v === "number") return time(v) ?? v;
    if (typeof v === "string") return text(v);
    if (Array.isArray(v)) return v.map(walk);
    if (v && typeof v === "object") {
      return Object.fromEntries(Object.entries(v).filter(([, x]) => x !== undefined).map(([k, x]) => [text(k), walk(x)]));
    }
    return v;
  };
  return walk(value);
}

const thrown = (e: any) => `${e?.name}: ${e?.message}`;

/** Runs one step and appends what the modules logged during it. */
async function step(trace: unknown[], name: string, call: () => unknown): Promise<void> {
  logged = [];
  let outcome: unknown;
  try {
    outcome = ["ok", (await call()) ?? null];
  } catch (e) {
    outcome = ["err", thrown(e)];
  }
  trace.push(...logged, [name, ...(outcome as unknown[])]);
}

// --- entries ----------------------------------------------------------------------------------
type Spec = Record<string, any>;

function entryOf(spec: Spec): any {
  const out: any = {
    id: spec.id,
    type: spec.type ?? "note",
    content: spec.content,
    tier: spec.tier ?? "ephemeral",
    importance: spec.importance ?? "medium",
    importanceScore: spec.score ?? 0.5,
    createdAt: NOW - (spec.age ?? 100000),
    lastAccessedAt: NOW - 5,
    accessCount: spec.accessCount ?? 0,
    tags: spec.tags ?? [],
    archived: false,
    metadata: structuredClone(spec.metadata ?? {}),
    chatId: spec.chatId,
    version: spec.version ?? 1,
  };
  if (spec.embedding !== undefined) out.embedding = [...spec.embedding];
  else out.embedding = [];
  for (const k of ["domain", "userId", "projectId", "shared"]) if (spec[k] !== undefined) out[k] = spec[k];
  if (spec.prov !== undefined) out.embeddingProvenance = spec.prov;
  return out;
}

const FIELDS = ["id", "content", "type", "tier", "domain", "importance", "importanceScore", "embedding",
  "embeddingProvenance", "createdAt", "lastAccessedAt", "accessCount", "tags", "archived", "metadata",
  "chatId", "userId", "projectId", "shared", "version", "hnswIndex", "expiresAt", "decayedAt"];

const dumpEntries = (entries: Map<string, any>) =>
  [...entries.values()].map((e) => FIELDS.map((f) => e[f] ?? null));

const rowsOf = (db: any, sql: string) =>
  db.prepare(sql).all().map((r: any) => Object.values(r));

const dumpMemories = (db: any) =>
  rowsOf(db, "SELECT id, key, value, metadata, hex(embedding), created_at, updated_at, consolidated_into, consolidated_at FROM memories ORDER BY rowid");

function open(specs: Spec[]) {
  const db = new Database(":memory:");
  db.exec(sqlite.MEMORY_SCHEMA_SQL);
  sqlite.ensureConsolidationColumns(db);
  const ctx: any = {
    dbPath: "/nonexistent-sb-memory",
    sqliteDb: db,
    sqliteInitFailed: false,
    sqliteStatements: new Map(),
    entries: new Map(),
  };
  sqlite.prepareSqliteStatements(ctx);
  for (const spec of specs) {
    const entry = entryOf(spec);
    ctx.entries.set(entry.id, entry);
    sqlite.persistEntry(ctx, entry);
  }
  return ctx;
}

// --- consolidation worlds ----------------------------------------------------------------------
async function consolidate(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const ctx = open(world.entries);
  const db = ctx.sqliteDb;
  const index = new TextIndex();
  for (const e of ctx.entries.values()) index.addDocument(extractTerms(e.content));
  const llm = [...world.llm];
  const embed = [...world.embed];
  let removes = 0;
  let upserts = 0;
  let controller = new AbortController();
  const logger: any = {};
  for (const level of ["debug", "info", "warn", "error"]) {
    logger[level] = (message: string, meta: unknown) => trace.push(["log", level, message, meta ?? {}]);
  }
  const options: any = {
    sqliteDb: db,
    entries: ctx.entries,
    hnswStore: {
      async search(query: number[], topK: number) {
        const found = world.neighbors.find((n: any) => JSON.stringify(n[0]) === JSON.stringify(query));
        trace.push(["search", [...query], topK]);
        return (found?.[1] ?? []).map(([id, score]: [string, number]) => ({ id, score }));
      },
      async remove(ids: string[]) {
        trace.push(["remove", [...ids]]);
        if (world.failRemove.includes(removes++)) throw new Error("remove failed");
      },
      async upsert(entries: any[]) {
        trace.push(["upsert", entries.map((v) => [v.id, v.vector, v.chunk.id, v.chunk.content, v.chunk.filePath, v.chunk.kind, v.chunk.language, v.chunk.indexedAt, v.addedAt, v.accessCount])]);
        if (world.failUpsert.includes(upserts++)) throw new Error("upsert failed");
      },
    },
    hnswWriteMutex: world.mutex ? new HnswWriteMutex() : undefined,
    textIndex: world.index ? index : undefined,
    config: { enabled: true, idleMinutes: 5, modelTier: "fast", ...world.config },
    async generateEmbedding(text: string) {
      trace.push(["embed", text]);
      const next = embed.shift() ?? { vector: [0.5, 0.25, 0.125, 0.0625] };
      if (next.error) throw new Error(next.error);
      return [...next.vector];
    },
    async summarizeWithLLM(contents: string[]) {
      trace.push(["llm", [...contents]]);
      const next = llm.shift() ?? { summary: `summary of ${contents.length}`, cost: 0.001 };
      if (next.delete) ctx.entries.delete(next.delete);
      if (next.rewrite && ctx.entries.has(next.rewrite)) ctx.entries.get(next.rewrite).content += " rewritten";
      if (next.bump && ctx.entries.has(next.bump)) ctx.entries.get(next.bump).version += 1;
      if (next.abort) controller.abort();
      if (next.error) throw new Error(next.error);
      return { summary: next.summary, cost: next.cost, model: "model-a" };
    },
    eventEmitter: { emit: (event: string, payload: unknown) => trace.push(["event", event, payload]) },
    logger,
    exemptDomains: world.exempt,
  };
  let engine: any;
  await step(trace, "new", () => void (engine = new MemoryConsolidationEngine(options)));
  // A part of the state is written down when it is not what it was.
  const last = new Map<string, string>();
  const state = (name: string, ...parts: unknown[]) => {
    const text = JSON.stringify(parts);
    if (last.get(name) === text) return;
    last.set(name, text);
    trace.push([name, ...parts]);
  };
  for (const [action, arg] of world.actions) {
    await step(trace, action, async () => {
      switch (action) {
        case "find":
          return engine.findClusters(arg);
        case "preview":
          return engine.preview();
        case "run":
          controller = new AbortController();
          if (arg === "aborted") controller.abort();
          return engine.runCycle(controller.signal);
        case "process":
          return engine.processCluster({ seedId: arg[0], memberIds: arg, avgSimilarity: 0.875, tier: "ephemeral" });
        case "undo": {
          const rows = db.prepare("SELECT id FROM consolidation_log ORDER BY rowid").all();
          return engine.undo(rows[arg]?.id ?? "no-such-log");
        }
        case "histogram":
          return engine.findHistogramMerges();
        case "stats":
          return engine.getStats();
        case "stale":
          db.prepare("INSERT INTO consolidation_log (id, summary_entry_id, source_entry_ids, similarity_score, model_used, timestamp, status) VALUES (?, 's', '[]', 0, 'm', ?, 'pending')").run(`stale-${arg}`, NOW - arg);
          return null;
        case "reopen":
          engine = new MemoryConsolidationEngine(options);
          return null;
        default:
          throw new Error(action);
      }
    });
    state("map", dumpEntries(ctx.entries));
    state("memories", dumpMemories(db));
    state("journal", rowsOf(db, "SELECT * FROM consolidation_log ORDER BY rowid"));
    const { df, docCount } = index.serialize();
    state("terms", df, docCount);
  }
  db.close();
  return mask(trace);
}

const WORDS = ["alpha", "Beta", "gamma", "delta", "unity", "shader", "the", "constructor", "42", "İstanbul", "K", "naïve", "😀", "x", "toString"];
const sentence = () => Array.from({ length: 1 + int(8) }, () => pick(WORDS)).join(pick([" ", " ", "_", ", "]));
const TIERS = ["working", "ephemeral", "persistent"];

function consolidationWorld() {
  const count = 2 + int(9);
  const oneTier = chance(0.7);
  const oneOwner = chance(0.5);
  const owner = () => ({
    chatId: pick(oneOwner ? ["chat-a"] : ["chat-a", "chat-b", "default", "", "*shared*", undefined]),
    userId: oneOwner ? undefined : some(0.3, () => pick(["ann", "bo", ""])),
    projectId: oneOwner ? undefined : some(0.2, () => pick(["p1", "p2"])),
    shared: some(oneOwner ? 0.1 : 0.25, () => true),
  });
  const entries: Spec[] = Array.from({ length: count }, (_, i) => ({
    id: `e${i}`,
    content: sentence(),
    tier: oneTier ? "ephemeral" : pick(TIERS),
    domain: some(0.12, () => pick(["instinct", "custom", "unity"])),
    score: pick([0.1, 0.5, 0.75, 0.9]),
    embedding: chance(0.05) ? [] : [i + 1, 0.5, -0.25, 0.125],
    prov: chance(0.8) ? "embedder-a" : pick(["embedder-b", "histogram", "unknown", "tfidf", undefined]),
    age: pick([100000, 100000, 60000, 10]),
    metadata: chance(0.15) ? { consolidation: { depth: pick([1, 2, 3, "2", null]) } } : some(0.1, () => ({ userId: "ann", shared: pick([true, "yes"]) })),
    accessCount: int(4),
    ...owner(),
  }));
  const ids = entries.map((e) => e.id);
  const neighbors = entries.map((e) => [
    e.embedding,
    [...ids, "ghost"].filter(() => chance(0.5)).map((id) => [id, pick([0.99, 0.9, 0.8, 0.75, 0.7, 0.69, 0.2])]),
  ]);
  const llm = Array.from({ length: 6 }, () =>
    chance(0.6)
      ? { summary: sentence(), cost: pick([0.001, 0.25, 0]) }
      : pick<any>([
          { error: "LLM failure" },
          { summary: sentence(), cost: 0.002, delete: pick(ids) },
          { summary: sentence(), cost: 0.002, rewrite: pick(ids) },
          { summary: sentence(), cost: 0.002, bump: pick(ids) },
          { summary: sentence(), cost: 0.004, abort: true },
        ]));
  const actions: any[] = [
    pick([["preview"], ["find", pick(TIERS)], ["stats"]]),
    ["run", chance(0.1) ? "aborted" : "go"],
  ];
  for (let i = int(5); i > 0; i--) {
    actions.push(pick([["undo", 0], ["undo", 1], ["undo", 9], ["histogram"], ["stats"], ["run", "go"],
      ["process", [pick(ids), pick(ids), pick([...ids, "ghost"])]], ["stale", pick([10, 3_600_001, 7_200_000])], ["reopen"]]));
  }
  return {
    entries,
    neighbors,
    llm,
    embed: Array.from({ length: 6 }, () => (chance(0.9) ? { vector: [int(8) / 8, 0.5, 0.25, 0.125] } : { error: "embedder down" })),
    failRemove: chance(0.12) ? [int(3)] : [],
    failUpsert: chance(0.12) ? [int(3)] : [],
    mutex: chance(0.5),
    index: chance(0.9),
    exempt: chance(0.3) ? ["custom"] : [],
    config: {
      threshold: 0.7,
      batchSize: 10,
      minClusterSize: pick([1, 2, 2, 2, 3]),
      maxDepth: pick([1, 2, 3, 3]),
      minAgeMs: pick([0, 0, 0, 50000]),
    },
    actions,
  };
}

/** Histogram merges from before provenance, undone one after another. */
function histogramWorld(labelled: boolean) {
  const flat = (i: number) => [0.35 + i / 1000, 0.36, 0.35, 0.36];
  const entries = [0, 1, 2].map((i) => ({ id: `h${i}`, content: `note ${i}`, embedding: flat(i), prov: "embedder-a", chatId: "c" }));
  return {
    entries,
    neighbors: [],
    llm: [],
    embed: [{ vector: labelled ? [1, -1, 0.5, -0.5] : flat(7) }],
    failRemove: [],
    failUpsert: [],
    mutex: true,
    index: true,
    exempt: [],
    config: { threshold: 0.7, batchSize: 10, minClusterSize: 2, maxDepth: 3, minAgeMs: 0 },
    actions: [["process", ["h0", "h1"]], ["histogram"], ["process", ["h2", "h0"]], ["histogram"], ["undo", 0], ["histogram"], ["stats"]],
  };
}

// --- re-embedding worlds --------------------------------------------------------------------
const HASHY = [0.35, 0.36, 0.35, 0.36, 0.35, 0.36, 0.35, 0.36];
const REAL = [0.5, -0.5, 0.25, -0.25, 0.125, -0.125, 0.75, -0.75];

async function reembed(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const ctx = open(world.entries);
  const db = ctx.sqliteDb;
  if (world.trigger) db.exec(`CREATE TRIGGER refuse BEFORE UPDATE ON memories WHEN NEW.id = '${world.trigger}' BEGIN SELECT RAISE(ABORT, 'row refused'); END`);
  if (world.noStatement) ctx.sqliteStatements.delete("upsertMemory");
  const vectorFor = (text: string) => REAL.map((v) => v * (1 + (text.length % 4)));
  const act = (text: string) => {
    if (world.deleteOn && text === world.deleteOn[0]) ctx.entries.delete(world.deleteOn[1]);
    if (world.rewriteOn && text === world.rewriteOn[0] && ctx.entries.has(world.rewriteOn[1])) ctx.entries.get(world.rewriteOn[1]).version += 1;
  };
  let calls = 0;
  ctx.config = {
    dimensions: 8,
    embeddingProviderId: world.providerId ?? undefined,
    embeddingProvider: world.provider
      ? async (text: string) => {
          trace.push(["single", text]);
          calls++;
          act(text);
          if (text.includes("boom")) throw new Error("provider refused");
          return vectorFor(text);
        }
      : undefined,
    embeddingProviderBatch: world.batch
      ? async (texts: string[]) => {
          trace.push(["batch", [...texts]]);
          calls++;
          texts.forEach(act);
          if (world.batch === "fail") throw new Error("batch refused");
          const out = texts.map(vectorFor);
          return world.batch === "short" ? out.slice(1) : out;
        }
      : undefined,
  };
  ctx.hnswStore = world.store
    ? {
        async upsert(entries: any[]) {
          trace.push(["upsert", entries.map((v) => [v.id, v.vector])]);
          if (world.store === "fail") throw new Error("index refused");
        },
      }
    : undefined;
  ctx.writeMutex = new HnswWriteMutex();
  await step(trace, "count", () => vector.countEntriesNeedingReEmbedding(ctx));
  await step(trace, "pass", () =>
    vector.reEmbedHashEntries(
      ctx,
      async (key: string) => {
        trace.push(["has", key]);
        return world.marker;
      },
      async (key: string, meta: unknown) => void trace.push(["set", key, meta]),
      {
        batchSize: world.batchSize ?? undefined,
        pauseMs: world.pauseMs,
        shouldStop: world.stopAfter === null ? undefined : () => calls >= world.stopAfter,
        quiet: world.quiet,
      },
    ));
  trace.push(["map", dumpEntries(ctx.entries)]);
  trace.push(["memories", dumpMemories(db)]);
  db.close();
  return mask(trace);
}

function reembedWorld() {
  const count = int(8);
  const entries: Spec[] = Array.from({ length: count }, (_, i) => ({
    id: `r${i}`,
    content: `row ${i} ${chance(0.15) ? "boom" : sentence()}`,
    embedding: pick([HASHY, REAL, HASHY, REAL, [], [0.5, -0.5]]),
    prov: pick([undefined, "histogram", "unknown", "model-a", "model-b", "provider"]),
    chatId: pick(["c", "default", undefined]),
  }));
  const contents = entries.map((e) => e.content);
  const ids = entries.map((e) => e.id);
  const at = () => (count ? [pick(contents), pick(ids)] : undefined);
  return {
    entries,
    provider: chance(0.93),
    providerId: pick(["model-a", "model-a", null]),
    batch: pick([null, null, "ok", "short", "fail"]),
    store: pick(["ok", "ok", "fail", null]),
    marker: chance(0.5),
    batchSize: pick([null, 1, 2, 3, 0]),
    // A pause would move the replay's clock and not the recording's pinned one.
    pauseMs: 0,
    stopAfter: chance(0.2) ? int(4) : null,
    quiet: chance(0.3),
    deleteOn: some(0.2, at) ?? null,
    rewriteOn: some(0.15, at) ?? null,
    trigger: chance(0.1) && count ? pick(ids) : null,
    noStatement: chance(0.05),
  };
}

// --- rebuild worlds -------------------------------------------------------------------------
async function rebuild(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const ctx = open(world.entries);
  const db = ctx.sqliteDb;
  const ids = world.entries.map((s: Spec) => s.id);
  if (world.fromDisk) ctx.entries.clear();
  ctx.dbPath = mkdtempSync(join(tmpdir(), "sb-mem-hnsw-"));
  ctx.config = {
    dimensions: 8,
    maxEntriesPerTier: { working: 100, ephemeral: 1000, persistent: 1000 },
    hnswParams: { M: 16, efConstruction: 200, efSearch: 128 },
    quantizationType: "none",
    embeddingProviderId: "model-a",
    async embeddingProvider(text: string) {
      trace.push(["single", text]);
      if (world.deleteOn && text === world.deleteOn[0]) ctx.entries.delete(world.deleteOn[1]);
      if (text.includes("boom")) throw new Error("provider refused");
      return REAL.map((v) => v * (1 + (text.length % 4)));
    },
  };
  const held = new Set<string>(world.indexed);
  let upserts = 0;
  const fake = {
    has: (id: string) => held.has(id),
    async resetDimensions(dimensions: number) {
      trace.push(["reset", dimensions]);
      held.clear();
    },
    async upsert(entries: any[]) {
      trace.push(["upsert", entries.map((v) => [v.id, v.vector, v.chunk.content, v.chunk.filePath, v.chunk.indexedAt, v.addedAt, v.accessCount])]);
      if (world.failUpsert.includes(upserts++)) throw new Error("upsert failed");
      for (const v of entries) held.add(v.id);
    },
  };
  ctx.hnswStore = world.live ? fake : undefined;
  ctx.writeMutex = new HnswWriteMutex();
  ctx.rebuildInProgress = world.busy;
  ctx.tieringTimer = world.tiering ? {} : null;
  ctx.tieringParams = world.params ? { intervalMs: 5, promotionThreshold: 4, demotionTimeoutDays: 3 } : null;
  ctx.stopAutoTiering = () => void trace.push(["stopTiering"]);
  ctx.startAutoTiering = (...args: number[]) => void trace.push(["startTiering", ...args]);
  await step(trace, "rebuild", () => vector.rebuildHnswIndex(ctx));
  trace.push(["has", ids.filter((id: string) => ctx.hnswStore?.has(id) ?? false), ctx.rebuildInProgress]);
  trace.push(["map", dumpEntries(ctx.entries)]);
  trace.push(["memories", dumpMemories(db)]);
  db.close();
  return mask(trace);
}

function rebuildWorld() {
  const count = chance(0.1) ? 0 : 1 + int(6);
  const entries: Spec[] = Array.from({ length: count }, (_, i) => ({
    id: `b${i}`,
    content: `row ${i} ${chance(0.2) ? "boom" : sentence()}`,
    embedding: pick([HASHY, REAL, REAL, [], [0.5, -0.5]]),
    prov: pick([undefined, "histogram", "model-a", "model-a", "model-b"]),
    chatId: pick(["c", "default", undefined]),
    age: (6 - i) * 1000,
  }));
  return {
    entries,
    live: chance(0.7),
    fromDisk: chance(0.3),
    indexed: entries.map((e) => e.id).filter(() => chance(0.25)),
    failUpsert: chance(0.2) ? [int(3)] : [],
    busy: chance(0.08),
    tiering: chance(0.5),
    params: chance(0.7),
    deleteOn: count && chance(0.15) ? [pick(entries.map((e) => e.content)), pick(entries.map((e) => e.id))] : null,
  };
}

// --- stores -----------------------------------------------------------------------------------
async function stores(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const db = new Database(":memory:");
  let profiles!: UserProfileStore;
  let tasks!: TaskExecutionStore;
  await step(trace, "new", () => {
    profiles = new UserProfileStore(db);
    tasks = new TaskExecutionStore(db);
  });
  for (const [op, ...args] of world.ops) {
    await step(trace, op, () => {
      const p = profiles as any;
      const t = tasks as any;
      if (op === "resolve") return resolveAutonomousModeWithDefault(profiles, args[0], args[1] ?? undefined);
      if (op === "confirm") return p.confirmIdentityLink(p.getLinkedIdentities(args[0])[0]?.id ?? "none");
      if (op === "raw") return void db.prepare("UPDATE user_profiles SET preferences = ? WHERE chat_id = ?").run(args[1], args[0]);
      if (op === "getMemory" || op === "updateSessionSummary" || op === "updateExecutionSnapshot") return t[op](...args);
      return p[op](...args.map((a: unknown) => (a === null ? undefined : a)));
    });
  }
  trace.push(["profiles", rowsOf(db, "SELECT * FROM user_profiles ORDER BY chat_id")]);
  trace.push(["links", rowsOf(db, "SELECT unified_user_id, channel_type, channel_user_id, display_name, confirmed, created_at FROM identity_links ORDER BY rowid")]);
  trace.push(["tasks", rowsOf(db, "SELECT * FROM task_execution_memory ORDER BY scope_key")]);
  db.close();
  return mask(trace);
}

function storeWorld() {
  const chat = () => pick(["c1", "c2", ""]);
  const text = () => pick(["", "Alice", "tr", sentence(), "key sk-" + "abcdefghijklmnopqrstuvwxyz0123456789ABCD here"]);
  const prefs = () => pick<any>([{}, { theme: "dark", 2: "b", 1: "a" }, { autonomousMode: true }, { autonomousMode: false, other: [1, null] },
    { autonomousMode: true, autonomousExpiresAt: NOW - 1 }, { autonomousMode: true, autonomousExpiresAt: NOW + 5000 }, { autonomousMode: "yes" }]);
  const maybe = <T>(v: () => T) => some(0.4, v);
  const op = (): any[] =>
    pick<() => any[]>([
      () => ["getProfile", chat()],
      () => ["upsertProfile", chat(), { displayName: maybe(text), language: maybe(text), timezone: maybe(text), activePersona: maybe(text), preferences: maybe(prefs), contextSummary: maybe(text), lastTopics: maybe(() => [text()]) }],
      () => ["setActivePersona", chat(), text()],
      () => ["updateContextSummary", chat(), text(), [text(), text()]],
      () => ["touchLastSeen", chat()],
      () => ["setAutonomousMode", chat(), chance(0.5), pick([null, NOW + 1000, NOW - 1000, 0])],
      () => ["isAutonomousMode", chat()],
      () => ["resolve", chat(), pick([null, { enabled: false, hours: 3 }, { enabled: true, hours: pick([0, 1.9, 500, -4]), now: pick([NOW + 7, undefined]) }])],
      () => ["linkIdentity", pick(["u1", "u2"]), pick(["web", "slack"]), pick(["a", "b"]), pick([null, "Name"])],
      () => ["resolveLinkedIdentity", pick(["web", "slack"]), pick(["a", "b"])],
      () => ["getLinkedIdentities", pick(["u1", "u2"])],
      () => ["confirm", pick(["u1", "u2"])],
      () => ["raw", chat(), pick(["null", "[1]", "\"s\"", "{bad", "{\"autonomousMode\":true}"])],
      () => ["getMemory", chat()],
      () => ["updateSessionSummary", chat(), text(), [text()], chance(0.5) ? [] : [text()]],
      () => ["updateExecutionSnapshot", chat(), { branchSummary: maybe(text), verifierSummary: maybe(text), learnedInsights: maybe(() => (chance(0.3) ? [] : [text()])) }],
    ])();
  return { ops: Array.from({ length: 4 + int(14) }, op) };
}

// --- memory.db files written by Node ----------------------------------------------------------
const DB_DIR = join(dirname(process.argv[1]!), "db");

function writeDatabases() {
  mkdirSync(DB_DIR, { recursive: true });
  const fresh = (name: string, build: (db: any) => void) => {
    const path = join(DB_DIR, name);
    if (existsSync(path)) return;
    const db = new Database(path);
    build(db);
    db.close();
  };
  // Written by the original as it is now.
  fresh("current.db", (db) => {
    db.exec(sqlite.MEMORY_SCHEMA_SQL);
    sqlite.ensureConsolidationColumns(db);
    const ctx: any = { sqliteDb: db, sqliteStatements: new Map(), entries: new Map() };
    sqlite.prepareSqliteStatements(ctx);
    const specs: Spec[] = [
      { id: "n1", content: "plain note", embedding: REAL, prov: "model-a", chatId: "c", age: 10 },
      { id: "n2", content: "surrogates 😀 \ud800 end", type: "conversation", embedding: HASHY, userId: "ann", projectId: "p", shared: true, age: 20 },
      { id: "n3", content: "", tier: "persistent", domain: "unity", metadata: { b: 1, 3: "x", nested: { a: [1, null] } }, tags: ["t", "u"], age: 30 },
    ];
    for (const s of specs) {
      const entry = entryOf(s);
      entry.createdAt += FILE - NOW;
      entry.lastAccessedAt += FILE - NOW;
      // The row's `updated_at` is the clock's.
      sqlite.persistEntry(ctx, entry);
    }
    db.prepare("UPDATE memories SET updated_at = ?").run(FILE);
    db.prepare("INSERT INTO memory_decay (id, importance_score, decayed_at) VALUES ('n3', 0.125, ?)").run(FILE - 1);
  });
  // Before consolidation columns and the decay table, with the patterns table.
  fresh("old.db", (db) => {
    db.exec(`
      CREATE TABLE memories (id TEXT PRIMARY KEY, key TEXT, value TEXT NOT NULL, metadata TEXT, embedding BLOB, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
      CREATE INDEX idx_memories_key ON memories(key);
      CREATE TABLE patterns (id TEXT PRIMARY KEY, pattern_key TEXT NOT NULL UNIQUE, data TEXT NOT NULL, confidence REAL NOT NULL DEFAULT 0.0, created_at INTEGER NOT NULL);
      CREATE INDEX idx_patterns_key ON patterns(pattern_key);
      CREATE TABLE migration_markers (key TEXT PRIMARY KEY, completed_at INTEGER NOT NULL, metadata TEXT);
      INSERT INTO patterns VALUES ('p1', 'k', '{}', 0.5, 1);
    `);
    const put = db.prepare("INSERT INTO memories VALUES (?, ?, ?, ?, ?, ?, ?)");
    const blob = Buffer.from(new Float32Array(HASHY).buffer);
    const rows: [string, string | null, string, string | null, Buffer | null][] = [
      ["bare", "note", "{}", null, null],
      ["strings", "note", JSON.stringify({ type: "analysis", content: "a", version: "2.0", accessCount: "3", importance: "odd", tier: "nowhere", tags: "t", extra: 1 }), "{}", blob],
      ["nulls", null, JSON.stringify({ type: null, content: null, tier: null, chatId: null, hnswIndex: null, version: null, importanceScore: null, lastAccessedAt: null }), "null", null],
      ["odd-blob", "note", JSON.stringify({ type: "note", content: "b" }), "{\"userId\":\"bo\"}", Buffer.from([0, 0, 128, 63, 1])],
      ["empty-blob", "note", JSON.stringify({ type: "note", content: "c" }), "", Buffer.alloc(0)],
      ["not-json", "note", "{{", "{}", null],
      ["bad-meta", "note", JSON.stringify({ type: "note", content: "d" }), "{{", null],
      ["array-value", "note", "[1,2]", "[3]", null],
      ["null-value", "note", "null", "{}", null],
      ["provenance", "note", JSON.stringify({ type: "note", content: "e", embeddingProvenance: "model-z", expiresAt: FILE + 9, persistentOrigin: "promoted", shared: "yes", userId: 7 }), "{}", blob],
    ];
    rows.forEach(([id, key, value, metadata, embedding], i) => put.run(id, key, value, metadata, embedding, FILE - 1000 - i, FILE - 500));
  });
}

async function database(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const dir = mkdtempSync(join(tmpdir(), "sb-mem-db-"));
  if (world.file) copyFileSync(join(DB_DIR, world.file), join(dir, "memory.db"));
  const ctx: any = { dbPath: dir, sqliteDb: null, sqliteInitFailed: false, sqliteStatements: new Map(), entries: new Map() };
  await step(trace, "init", () => sqlite.initSqlite(ctx));
  trace.push(["flags", ctx.sqliteInitFailed, ctx.sqliteIntegrityFailed ?? null]);
  await step(trace, "load", () => sqlite.loadEntriesWithoutHnsw(ctx));
  trace.push(["map", dumpEntries(ctx.entries)]);
  await step(trace, "save", () => sqlite.saveAllEntries(ctx));
  for (const e of ctx.entries.values()) e.decayedAt ??= FILE - 3;
  await step(trace, "decay", () => sqlite.persistDecayedEntries(ctx, [...ctx.entries.keys(), "ghost"]));
  await step(trace, "remove", () => sqlite.removePersistedEntry(ctx, [...ctx.entries.keys()][0] ?? "ghost"));
  trace.push(["memories", dumpMemories(ctx.sqliteDb)]);
  trace.push(["decayed", rowsOf(ctx.sqliteDb, "SELECT * FROM memory_decay ORDER BY id")]);
  // The patterns table is not made any more; an old one stays untouched and is not listed.
  trace.push(["schema", rowsOf(ctx.sqliteDb, "SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE '%patterns%' ORDER BY type, name")]);
  await step(trace, "close", () => sqlite.closeSqlite(ctx));
  await step(trace, "after", () => sqlite.persistEntry(ctx, entryOf({ id: "z", content: "z" })));
  return mask(trace);
}

// --- pure functions -----------------------------------------------------------------------------
function pure(world: any): unknown {
  const docs = world.docs.map((d: string) => extractTerms(d));
  const index = new TextIndex();
  const tfidf = [];
  for (const d of docs) index.addDocument(d);
  for (const d of docs) tfidf.push(index.computeTFIDF(d));
  const sims = tfidf.map((a: any) => tfidf.map((b: any) => cosineSimilarity(a, b)));
  if (docs.length) index.removeDocument(docs[0]);
  const data = index.serialize();
  const again = TextIndex.deserialize(JSON.parse(JSON.stringify(data))).computeTFIDF(world.query);
  const entry = entryOf(world.entry);
  const filters = world.filters;
  const hist = world.docs.map((d: string) => {
    const flat = vector.needsReEmbedding({ dimensions: 8, embeddingProvider: () => [], embeddingProviderId: "model-a" } as any, { content: d, embedding: world.entry.embedding, embeddingProvenance: world.entry.prov } as any);
    return flat;
  });
  return mask({
    terms: docs,
    tf: docs.map((d: string[]) => computeTF(d)),
    tfidf,
    sims,
    data: [data.df, data.docCount],
    again,
    scope: matchesScope(entry, filters.scope),
    matches: matchesRetrievalFilters(entry, filters, NOW),
    active: hasActiveFilters(toRetrievalFilters(filters)),
    reembed: hist,
    inferred: vector.inferProvenance({} as any, world.entry.embedding) ?? null,
    hashBased: vector.isHashBasedEmbedding("", world.entry.embedding ?? []),
    owner: summaryOwnership(world.owners),
    keys: world.owners.map((o: any) => ownershipKey(o)),
  });
}

async function histogram(world: any): Promise<unknown> {
  const out = [];
  for (const [dimensions, text] of world.inputs) {
    try {
      const r = await vector.embedWithProvenance({ dimensions } as any, text);
      out.push(["ok", r.embedding, r.provenance]);
    } catch (e) {
      out.push(["err", thrown(e)]);
    }
  }
  return out;
}

function pureWorld() {
  const text = () => (chance(0.1) ? "" : sentence());
  const id = () => pick(["a", "b", "default", "*shared*", ""]);
  const meta = () => pick<any>([{}, { userId: "ann" }, { projectId: "p1", shared: true }, { userId: 3, shared: "true" }]);
  const owner = () => ({ chatId: some(0.8, id), userId: some(0.3, id), projectId: some(0.2, id), shared: some(0.3, () => chance(0.7)), metadata: some(0.3, meta) });
  const vectorOf = () => pick([HASHY, REAL, [], [0.5, 0.5], [1, 0, 0, 0, 0, 0, 0, 0], Array.from({ length: 1 + int(8) }, () => rand())]);
  return {
    docs: Array.from({ length: 1 + int(4) }, text),
    query: extractTerms(sentence()),
    entry: {
      id: "x", content: "c", type: pick(["note", "project", "task"]), tier: pick(TIERS), domain: some(0.5, () => pick(["unity", "web"])),
      score: rand(), age: int(1000), tags: pick([[], ["a"], ["a", "b"]]), embedding: vectorOf(), prov: pick([undefined, "histogram", "unknown", "model-a", "model-b"]),
      chatId: some(0.8, id), userId: some(0.3, id), projectId: some(0.3, id), shared: some(0.2, () => true), metadata: meta(), importance: pick(["low", "medium", "high"]),
    },
    filters: {
      chatId: some(0.2, id), type: some(0.2, () => pick(["note", "project"])), types: some(0.2, () => pick([["note"], ["project", "task"], []])),
      tier: some(0.2, () => pick(TIERS)), domain: some(0.15, () => "unity"), minImportance: some(0.2, rand), includeExpired: some(0.2, () => chance(0.5)),
      tags: some(0.2, () => pick([["a"], ["a", "z"], []])), importance: some(0.2, () => ["high", "low"]), includeArchived: some(0.2, () => chance(0.5)),
      after: some(0.15, () => NOW - int(1000)), before: some(0.15, () => NOW - int(1000)),
      scope: some(0.6, () => ({ chatId: some(0.6, id), userId: some(0.5, id), projectId: some(0.4, id) })),
    },
    owners: Array.from({ length: int(4) }, owner),
  };
}

// --- record ---------------------------------------------------------------------------------------
writeDatabases();
const run = async (op: string, count: number, make: (i: number) => any, call: (w: any) => unknown) => {
  for (let i = 0; i < count; i++) {
    // What JSON does not hold is not in the world the replay sees either.
    const world = JSON.parse(JSON.stringify(make(i)));
    await record.caseAsync(`${op} ${i}`, op, world, async () => call(structuredClone(world)));
  }
};
await run("consolidate", 90, consolidationWorld, consolidate);
await run("histogram-merges", 2, (i) => histogramWorld(i === 0), consolidate);
await run("reembed", 60, reembedWorld, reembed);
await run("rebuild", 40, rebuildWorld, rebuild);
await run("stores", 40, storeWorld, stores);
await run("database", 3, (i) => ({ file: [null, "current.db", "old.db"][i] }), database);
await run("pure", 150, pureWorld, pure);
await run("histogram", 1, () => ({ inputs: [[8, ""], [8, sentence()], [0, "abc"], [3, "😀 \ud800 x"], [2.5, "a"], [-1, "a"], ...Array.from({ length: 30 }, () => [1 + int(40), sentence()])] }), histogram);
record.write();
