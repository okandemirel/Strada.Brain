// Records what `AgentDBMemory` does in scripted worlds: one case is one world, its `ok` the trace.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-memory/W5-MEM2/record.ts \
//        rust/fixtures/sb-memory/W5-MEM2/cases.json
//
// SB_SEED draws other inputs (heldout.json is recorded with SB_SEED=5903).
import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import Database from "better-sqlite3";
import { createLogger } from "../../../../src/utils/logger.js";
import { AgentDBMemory } from "../../../../src/memory/unified/agentdb-memory.js";
import { MEMORY_SCHEMA_SQL } from "../../../../src/memory/unified/agentdb-sqlite.js";
import { decaySweep } from "../../../../src/memory/unified/agentdb-tiering.js";
import { HNSWVectorStore, _simulateMissingHnswForTests } from "../../../../src/rag/hnsw/hnsw-vector-store.js";
import { SessionSummarizer } from "../../../../src/memory/unified/session-summarizer.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_500_000_000_000;
const SEED = Number(process.env.SB_SEED ?? 1);
pin({ now: NOW });
// The port has the one exact index, which the original uses when hnswlib-node is missing.
_simulateMissingHnswForTests(true);
let clock = NOW;
Date.now = () => clock;

const logger: any = createLogger("debug", join(mkdtempSync(join(tmpdir(), "sb-mem2-log-")), "record.log"));
let logged: unknown[] = [];
let calls: unknown[] = [];
for (const level of ["debug", "info", "warn", "error"]) {
  // The vector store's own lines are unit W4-RET1's, and differ with the index it runs on.
  logger[level] = (message: string, meta: unknown) => {
    if (!message.startsWith("[HNSWVectorStore]")) logged.push(["logline", level, message, meta ?? {}]);
  };
}

const rand = random(SEED);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const some = <T>(p: number, value: () => T): T | undefined => (chance(p) ? value() : undefined);

const record = recorder("W5-MEM2");

// --- what both sides mask -------------------------------------------------------------------
function mask(value: unknown): unknown {
  const uuids = new Map<string, string>();
  const text = (s: string) =>
    s
      .replace(/[^ "']*\/w\d*-[A-Za-z0-9]{6}/g, "<dir>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => {
        if (!uuids.has(id)) uuids.set(id, `<u${uuids.size + 1}>`);
        return uuids.get(id)!;
      })
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<iso>")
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

// --- the store's calls ------------------------------------------------------------------------
let memory: any;
const serializer = HNSWVectorStore.prototype.setWriteSerializer;
HNSWVectorStore.prototype.setWriteSerializer = function (this: any, mutex: any) {
  serializer.call(this, mutex);
  const real = this;
  const ids = (entries: any[]) => entries.map((e) => e.id);
  const noted: Record<string, (args: any[]) => unknown[]> = {
    upsert: ([entries]) => ["upsert", ids(entries)],
    remove: ([list]) => ["remove", [...list]],
    search: ([, k]) => ["search", k],
    replaceAll: ([entries]) => ["replaceAll", ids(entries)],
    shutdown: () => ["shutdown"],
  };
  // The calls the memory makes, not those the store makes on itself.
  memory.hnswStore = new Proxy(real, {
    get(target, key) {
      const value = Reflect.get(target, key);
      if (typeof value !== "function") return value;
      const note = noted[key as string];
      return (...args: any[]) => {
        if (note) calls.push(note(args));
        return value.apply(target, args);
      };
    },
  });
};

function embed(dimensions: number, text: string): number[] {
  const size = text.includes("wide") ? dimensions + 2 : dimensions;
  const v = new Array<number>(size).fill(0);
  for (let i = 0; i < text.length; i++) v[text.charCodeAt(i) % size]! += 1;
  v[0]! += 1;
  return v;
}

const thrown = (e: any) => `${e?.name}: ${e?.message}`;
const unwrap = (r: any) => {
  if (r && r.kind === "err") throw r.error;
  return r && r.kind === "ok" ? r.value : r;
};
const hits = (found: any[]) => found.map((h) => [h.entry.id, h.score, h.matchReason ?? null]);
const brief = (e: any) => [e.id, e.tier, e.type, e.content, e.accessCount, e.importanceScore, e.importance, e.expiresAt ?? null];

function dump(world: any): unknown {
  const rows = (() => {
    const db = new Database(join(world.dir, "memory.db"), { readonly: true });
    try {
      return db
        .prepare("SELECT id, key, value, metadata, hex(embedding), created_at, updated_at FROM memories ORDER BY rowid")
        .all()
        .map((r: any) => Object.values(r));
    } finally {
      db.close();
    }
  })();
  return rows;
}

function configOf(world: any) {
  const c = world.config;
  return {
    dbPath: world.dir,
    dimensions: c.dimensions,
    maxEntriesPerTier: { working: c.max[0], ephemeral: c.max[1], persistent: c.max[2] },
    enableAutoTiering: c.autoTiering,
    ephemeralTtlMs: c.ttl,
    ...(c.provider
      ? {
          embeddingProviderId: c.providerId,
          embeddingProvider: async (text: string) => {
            calls.push(["embed", text]);
            if (text.includes("boom")) throw new Error("embed boom");
            return embed(c.dimensions, text);
          },
        }
      : {}),
  };
}

async function run(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const ids: string[] = [];
  const open = () => (memory = new AgentDBMemory(configOf(world) as any));
  const at = (i: number) => ids[i % Math.max(ids.length, 1)] ?? "missing";
  clock = NOW;
  open();
  for (const [op, ...args] of world.steps as any[]) {
    logged = [];
    calls = [];
    let outcome: unknown[];
    try {
      let value: any = null;
      switch (op) {
        case "init": unwrap(await memory.initialize()); break;
        case "shutdown": unwrap(await memory.shutdown()); break;
        case "reopen": open(); unwrap(await memory.initialize()); break;
        case "store": {
          const entry = unwrap(await memory.storeEntry(structuredClone(args[0])));
          ids.push(entry.id);
          value = [brief(entry), entry.chatId, entry.userId ?? null, entry.projectId ?? null, entry.shared ?? null, entry.hnswIndex, entry.embeddingProvenance ?? null];
          break;
        }
        case "retrieve": value = hits(await memory.retrieve(args[0], args[1])); break;
        case "semantic": value = hits(await memory.retrieveSemantic(args[0], args[1])); break;
        case "hybrid": value = hits(await memory.retrieveHybrid(args[0], args[1])); break;
        case "tier": value = (await memory.getByTier(args[0], args[1] ?? undefined)).map(brief); break;
        case "promote": value = brief(unwrap(await memory.promoteEntry(at(args[0]), args[1]))); break;
        case "demote": value = brief(unwrap(await memory.demoteEntry(at(args[0]), args[1]))); break;
        case "cleanup": value = await memory.cleanupExpired(); break;
        case "stats": {
          const stats = memory.getStats();
          stats.performance = "<timings>";
          stats.averageQueryTimeMs = "<timing>";
          // The store's own estimate of its memory (unit W4-RET1), and what follows from it.
          stats.hnswStats.memoryUsedBytes = "<bytes>";
          stats.quantizationStats.compressedSizeBytes = "<bytes>";
          stats.quantizationStats.compressionRatio = "<bytes>";
          value = stats;
          break;
        }
        case "health": value = memory.getIndexHealth(); break;
        case "cache":
          unwrap(await memory.cacheAnalysis({ ...args[1], analyzedAt: new Date(args[1].analyzedAt) }, args[0]));
          break;
        case "cached": {
          const found = await memory.getCachedAnalysis(args[0], args[1] ?? undefined);
          value = found === null ? null : found.analyzedAt.getTime();
          break;
        }
        case "rebuild": unwrap(await memory.rebuildIndex()); break;
        case "awaiting": value = memory.countEntriesAwaitingReEmbed(); break;
        case "reembed": value = await memory.reEmbedHashEntries({ batchSize: args[0], pauseMs: 0 }); break;
        case "marker_has": value = await memory.hasMigrationMarker(args[0]); break;
        case "marker_set": await memory.setMigrationMarker(args[0], args[1] ?? undefined); break;
        case "sweep": await memory.autoTieringSweep(args[0], args[1]); break;
        case "decay_config": memory.setDecayConfig(structuredClone(args[0])); break;
        case "decay": decaySweep(memory.getTieringCtx()); break;
        case "decay_stats": value = memory.getDecayStats(); break;
        case "advance": clock += args[0]; break;
        case "dump": value = dump(world); break;
        case "seed":
          mkdirSync(world.dir, { recursive: true });
          copyFileSync(DB, join(world.dir, "memory.db"));
          break;
        case "patterns": {
          const db = new Database(join(world.dir, "memory.db"), { readonly: true });
          try {
            value = db.prepare("SELECT * FROM patterns").all().map((r: any) => Object.values(r));
          } finally {
            db.close();
          }
          break;
        }
        default: throw new Error(`no op ${op}`);
      }
      outcome = [op, "ok", value ?? null];
    } catch (e) {
      outcome = [op, "err", thrown(e)];
    }
    // What the step left running (a rebuild for a new size) finishes before the next one.
    await new Promise((done) => setImmediate(done));
    trace.push(...logged, ...calls, outcome);
  }
  await memory.shutdown();
  return mask(trace);
}

// --- worlds -------------------------------------------------------------------------------------
const WORDS = ["alpha", "bravo", "cargo", "delta", "echo", "fixture", "garnet", "harbor", "index", "juniper", "kettle", "lantern"];
const sentence = () => Array.from({ length: 2 + int(6) }, () => pick(WORDS)).join(" ");
const TIERS = ["working", "ephemeral", "persistent"];
const TYPES = ["note", "conversation", "insight", "analysis", "error", "command", "task", "project", "other"];
const CHATS = ["chat-a", "chat-b"];
const spec = () => ({
  type: pick(TYPES),
  content: chance(0.05) ? `${sentence()} wide` : chance(0.05) ? `${sentence()} boom` : chance(0.1) ? `${sentence()} \ud83d\ude00 \u0130` : sentence(),
  tier: pick(TIERS),
  importance: pick(["low", "medium", "high", "critical"]),
  importanceScore: int(11) / 10,
  tags: chance(0.5) ? [pick(WORDS)] : [],
  archived: chance(0.05),
  metadata: chance(0.3) ? { note: sentence(), ...(chance(0.3) ? { userId: "u-meta", projectId: "p-meta" } : {}), ...(chance(0.2) ? { shared: true } : {}) } : {},
  ...(chance(0.4) ? { chatId: pick(CHATS) } : {}),
  ...(chance(0.15) ? { userId: "u-1" } : {}),
  ...(chance(0.15) ? { domain: "dom-a" } : {}),
  ...(chance(0.1) ? { shared: true } : {}),
});

const queryOptions = () => {
  const out: any = {};
  if (chance(0.6)) out.limit = int(6);
  if (chance(0.2)) out.minScore = pick([0, 0.1, 0.5, 0.9]);
  if (chance(0.15)) out.tags = [pick(WORDS)];
  if (chance(0.1)) out.includeArchived = true;
  return out;
};
const semanticOptions = () => ({
  ...queryOptions(),
  ...(chance(0.25) ? { tier: pick(TIERS) } : {}),
  ...(chance(0.15) ? { domain: "dom-a" } : {}),
  ...(chance(0.2) ? { minImportance: 0.5 } : {}),
  ...(chance(0.2) ? { useMMR: true, mmrLambda: pick([0, 0.3, 0.7, 1]) } : {}),
  ...(chance(0.2) ? { chatId: pick(CHATS) } : {}),
  ...(chance(0.15) ? { includeExpired: true } : {}),
  ...(chance(0.2) ? { mode: pick(["semantic", "fulltext", "hybrid"]) } : {}),
});

const step = (): unknown[] => {
  const roll = int(100);
  if (roll < 30) return ["store", spec()];
  if (roll < 38) return ["retrieve", sentence(), { mode: "text", ...queryOptions() }];
  if (roll < 40) return ["retrieve", sentence(), { mode: "semantic", ...queryOptions() }];
  if (roll < 50) return ["semantic", sentence(), semanticOptions()];
  if (roll < 57) return ["hybrid", sentence(), { ...(chance(0.5) ? { semanticWeight: pick([0, 0.3, 1]) } : {}), ...(chance(0.5) ? { limit: int(5) } : {}), ...(chance(0.3) ? { useMMR: true } : {}), ...(chance(0.2) ? { tier: pick(TIERS) } : {}) }];
  if (roll < 61) return ["tier", pick(TIERS), some(0.5, () => int(4)) ?? null];
  if (roll < 65) return ["promote", int(8), pick(TIERS)];
  if (roll < 69) return ["demote", int(8), pick(TIERS)];
  if (roll < 73) return ["advance", pick([1000, 3_600_000, 86_400_000, 40 * 86_400_000])];
  if (roll < 76) return ["cleanup"];
  if (roll < 79) return ["sweep", pick([0, 1, 3]), pick([0, 1, 7])];
  if (roll < 82) return ["decay"];
  if (roll < 85) return ["stats"];
  if (roll < 87) return ["health"];
  if (roll < 89) return ["rebuild"];
  if (roll < 90) return ["awaiting"];
  if (roll < 91) return ["decay_stats"];
  return ["dump"];
};

const DECAY = { enabled: true, lambdas: { working: 0.2, ephemeral: 0.1, persistent: 0.01 }, exemptDomains: ["dom-a"], timeoutMs: 30000 };

const worlds: [string, any][] = [];
let made = 0;
const world = (name: string, config: any, steps: unknown[]) =>
  worlds.push([name, { config: { dimensions: 8, max: [100, 100, 100], autoTiering: false, ttl: 86_400_000, provider: false, providerId: "fake", ...config }, steps }]);

world("open and close an empty store", {}, [["init"], ["init"], ["stats"], ["health"], ["shutdown"], ["shutdown"], ["store", spec()], ["reopen"], ["stats"]]);
world("markers and analysis", { provider: true }, [["init"], ["marker_has", "m1"], ["marker_set", "m1", { from: "x" }], ["marker_has", "m1"], ["marker_set", "m1"], ["dump"],
  ["cached", "/p", null], ["cache", "/p", { modules: [], systems: [], components: [], services: [], mediators: [], controllers: [], events: [], dependencies: [], asmdefs: [], prefabs: [], scenes: [], csFileCount: 0, analyzedFileCount: 0, skippedFiles: [], analyzedAt: 1_400_000_000_000 }], ["cached", "/p", null], ["cached", "/q", null], ["advance", 90_000_000], ["cached", "/p", null], ["cached", "/p", 1e12], ["stats"], ["dump"]]);
world("size change", { provider: true }, [["init"], ["store", { ...spec(), content: "alpha bravo" }], ["store", { ...spec(), content: "cargo wide" }], ["advance", 1000], ["store", { ...spec(), content: "delta wide" }], ["health"], ["awaiting"], ["semantic", "alpha wide", {}], ["reembed", 1], ["awaiting"], ["semantic", "alpha wide", {}], ["dump"], ["shutdown"], ["reopen"], ["health"], ["dump"]]);
for (let i = 0; i < 36; i++) {
  const provider = i % 3 !== 0;
  const config = { provider, max: i % 4 === 0 ? [2, 3, 3] : [100, 100, 100], ttl: i % 5 === 0 ? 1000 : 86_400_000 };
  const steps: unknown[] = [["init"], ["decay_config", DECAY]];
  for (let k = 0; k < 4; k++) steps.push(["store", spec()]);
  for (let k = 0; k < 14; k++) steps.push(step());
  steps.push(["dump"], ["shutdown"], ["reopen"], ["semantic", sentence(), {}], ["retrieve", sentence(), { mode: "text" }]);
  for (let k = 0; k < 6; k++) steps.push(step());
  steps.push(["stats"], ["dump"]);
  world(`world ${i}`, config, steps);
}

// --- the session summarizer -------------------------------------------------------------------
const REPLIES = [
  '{"summary":"did things","keyDecisions":["a"],"openItems":["b"],"topics":["c"]}',
  '```json\n{"summary":"fenced","openItems":[],"topics":["t"]}\n```',
  '``` \n{"summary":"bare fence"}```',
  "not json", "[1,2]", "null", '{"summary":5,"openItems":"x","topics":[1,[2,null],{"a":1}]}', '{"keyDecisions":["k",null]}', "", "   ",
];

async function summarize(input: any): Promise<unknown> {
  logged = [];
  calls = [];
  const provider: any = {
    name: "fake",
    capabilities: {},
    chat: async (system: string, messages: any[]) => {
      calls.push(["chat", system, messages.map((m) => [m.role, m.content])]);
      if (input.reply === null) throw new Error("provider down");
      return { text: input.reply, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
    },
  };
  const store: any = { updateSessionSummary: (...args: unknown[]) => void calls.push(["update", ...args]) };
  const summarizer = new SessionSummarizer(provider, store);
  const messages = input.messages;
  let outcome: unknown[];
  try {
    if (input.profile) await summarizer.summarizeAndUpdateProfile("chat-a", messages);
    const found = await summarizer.summarize("chat-a", messages);
    outcome = ["ok", found];
  } catch (e) {
    outcome = ["err", thrown(e)];
  }
  return mask([...calls, ...logged.filter((l: any) => l[2].startsWith("[Session")), outcome]);
}

// --- a database Node wrote -------------------------------------------------------------------
// Written once (the seed-1 run) and committed; both sides open a copy. Its times are old on both
// sides, so they pass through unmasked.
const FILE = 1_400_000_000_000;
const DB = join(dirname(fileURLToPath(import.meta.url)), "db", "memory.db");

async function writeDatabase(): Promise<void> {
  const dir = mkdtempSync(join(tmpdir(), "w-db-"));
  clock = FILE;
  memory = new AgentDBMemory(configOf({ dir, config: { dimensions: 8, max: [100, 100, 100], autoTiering: false, ttl: 86_400_000, provider: true, providerId: "fake" } }) as any);
  unwrap(await memory.initialize());
  const made: string[] = [];
  const rows: [string, string, string, number][] = [
    ["note", "alpha bravo cargo", "persistent", 0.8],
    ["conversation", "delta echo fixture", "ephemeral", 0.6],
    ["error", "garnet harbor index", "working", 0.4],
    ["insight", "juniper kettle lantern", "ephemeral", 0.9],
    ["task", "alpha echo index \ud83d\ude00", "working", 0.5],
  ];
  for (const [type, content, tier, importanceScore] of rows) {
    const entry = unwrap(await memory.storeEntry({ type, content, tier, importanceScore, importance: "medium", tags: ["seed"], archived: false, metadata: { from: "seed" }, chatId: "chat-a" }));
    made.push(entry.id);
    clock += 1000;
  }
  // A row promoted to persistent keeps where it came from.
  unwrap(await memory.promoteEntry(made[1], "persistent"));
  // Rows that have decayed once.
  memory.setDecayConfig(structuredClone(DECAY));
  clock += 3 * 86_400_000;
  decaySweep(memory.getTieringCtx());
  unwrap(await memory.shutdown());
  const db = new Database(join(dir, "memory.db"));
  db.exec(MEMORY_SCHEMA_SQL);
  // A row that lost its vector, one written before provenance existed, and the old patterns table.
  db.prepare("UPDATE memories SET embedding = NULL WHERE id = ?").run(made[2]);
  db.prepare("UPDATE memories SET value = json_remove(value, '$.embeddingProvenance') WHERE id = ?").run(made[3]);
  db.prepare("INSERT INTO patterns VALUES (?, ?, ?, ?, ?)").run("p1", "k", "{}", 0.5, FILE);
  db.pragma("journal_mode = DELETE");
  db.close();
  mkdirSync(dirname(DB), { recursive: true });
  rmSync(DB, { force: true });
  copyFileSync(join(dir, "memory.db"), DB);
}

if (SEED === 1) await writeDatabase();
for (const provider of [true, false]) {
  world(`a database written by Node, provider ${provider}`, { provider }, [["seed"], ["init"], ["stats"], ["health"], ["awaiting"],
    ["semantic", "alpha echo", {}], ["retrieve", "harbor index", { mode: "text" }], ["hybrid", "juniper lantern", {}],
    ["tier", "persistent", null], ["decay_stats"], ["decay_config", DECAY], ["decay"], ["decay_stats"], ["dump"],
    ["sweep", 1, 7], ["cleanup"], ["reembed", 2], ["awaiting"], ["dump"], ["shutdown"], ["reopen"], ["stats"],
    ["semantic", "alpha echo", {}], ["dump"], ["patterns"]]);
}

for (const [name, input] of worlds) {
  await record.caseAsync(name, "memory", input, async () => {
    const dir = mkdtempSync(join(tmpdir(), `w${made++}-`));
    return run({ ...input, dir });
  });
}
for (let i = 0; i < 16; i++) {
  const messages = Array.from({ length: int(5) }, () => ({ role: pick(["user", "assistant"]), content: chance(0.2) ? `${sentence()} `.repeat(2500) : sentence() }));
  const input = { messages, reply: i < REPLIES.length ? REPLIES[i]! : chance(0.2) ? null : pick(REPLIES), profile: chance(0.6) };
  await record.caseAsync(`summary ${i}`, "summary", input, () => summarize(input));
}
record.write();
process.exit(0);
