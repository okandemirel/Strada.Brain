// Records what `FileMemoryManager`, `AgentDBAdapter` and `MemoryMigrator` do in scripted worlds:
// one case is one world, its `ok` the trace. The files a step lists are the bytes the original
// wrote, and later worlds start from such files.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-memory/W5-MEM3/record.ts \
//        rust/fixtures/sb-memory/W5-MEM3/cases.json
//
// SB_SEED draws other inputs (heldout.json is recorded with SB_SEED=7321).
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { createLogger } from "../../../../src/utils/logger.js";
import { FileMemoryManager } from "../../../../src/memory/file-memory-manager.js";
import { AgentDBAdapter } from "../../../../src/memory/unified/agentdb-adapter.js";
import { AgentDBMemory } from "../../../../src/memory/unified/agentdb-memory.js";
import { MemoryMigrator, runAutomaticMigration } from "../../../../src/memory/unified/migration.js";
import { _simulateMissingHnswForTests } from "../../../../src/rag/hnsw/hnsw-vector-store.js";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const NOW = 1_500_000_000_000;
const SEED = Number(process.env.SB_SEED ?? 1);
pin({ now: NOW });
_simulateMissingHnswForTests(true);
let clock = NOW;
Date.now = () => clock;

// --- timers that only a step moves -------------------------------------------------------------
const realTimeout = globalThis.setTimeout;
let timers: { at: number; seq: number; run: () => void }[] = [];
let armed = 0;
(globalThis as any).setTimeout = (run: any, ms: number, ...args: any[]) => {
  // Only the file manager's two delays are the pinned clock's; the rest is the engine's own.
  if (ms !== 5000 && ms !== 30000) return realTimeout(run, ms, ...args);
  const timer = { at: clock + ms, seq: ++armed, run };
  timers.push(timer);
  return timer;
};
const realClear = globalThis.clearTimeout;
(globalThis as any).clearTimeout = (timer: any) => {
  if (timer && typeof timer.seq === "number") timers = timers.filter((t) => t !== timer);
  else realClear(timer);
};
// Saves under way are waited for by their own promises: how long a disk takes is not recorded.
let managers: any[] = [];
const settle = async () => {
  await new Promise((done) => setImmediate(done));
  await Promise.all(managers.map((m) => m.flushChain));
  await new Promise((done) => realTimeout(done, 5));
};
async function sleep(ms: number): Promise<void> {
  const end = clock + ms;
  for (;;) {
    const next = timers.filter((t) => t.at <= end).sort((a, b) => a.at - b.at || a.seq - b.seq)[0];
    if (!next) break;
    timers = timers.filter((t) => t !== next);
    clock = next.at;
    next.run();
    await settle();
  }
  clock = end;
}

const logger: any = createLogger("debug", join(mkdtempSync(join(tmpdir(), "sb-mem3-log-")), "record.log"));
let logged: unknown[] = [];
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta: unknown) => {
    // The stores underneath are other units'.
    if (/^\[(FileMemoryManager|MemoryMigrator)\]|^Memory (manager initialized|flushed)/.test(message)) {
      logged.push(["logline", level, message, meta ?? {}]);
    }
  };
}

const rand = random(SEED);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const some = <T>(p: number, value: () => T): T | undefined => (chance(p) ? value() : undefined);

const record = recorder("W5-MEM3");

// --- what both sides mask -------------------------------------------------------------------
function mask(value: unknown): unknown {
  const uuids = new Map<string, string>();
  const text = (s: string) =>
    s
      .replace(/[^ "'\\]*\/w\d*-[A-Za-z0-9]{6}/g, "<dir>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (id) => {
        if (!uuids.has(id)) uuids.set(id, `<u${uuids.size + 1}>`);
        return uuids.get(id)!;
      })
      .replace(/\.\d+\.\d+\.[0-9a-f]{8}\.tmp/g, ".<tmp>")
      .replace(/corrupt-[0-9TZ.\-]+/g, "corrupt-<at>")
      .replace(/backup\/\d{13}/g, "backup/<at>")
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

const thrown = (e: any) => `${e?.name}: ${e?.message}`;
const unwrap = (r: any) => {
  if (r && r.kind === "err") throw r.error;
  return r && r.kind === "ok" ? r.value : r;
};

/** `<iso:-5>` in a file is the time of the recording's clock. */
const timed = (content: string) => content.replace(/<iso:(-?\d+)>/g, (_, ms) => new Date(clock + Number(ms)).toISOString());

function plant(dir: string, files: Record<string, string | null>): void {
  for (const [name, content] of Object.entries(files)) {
    // `null` makes a directory of the name.
    if (content === null) mkdirSync(join(dir, name), { recursive: true });
    else {
      mkdirSync(join(dir, name, ".."), { recursive: true });
      writeFileSync(join(dir, name), timed(content));
    }
  }
}

function files(dir: string, under = ""): unknown[] {
  if (!existsSync(join(dir, under))) return [];
  return readdirSync(join(dir, under))
    .sort()
    .filter((name) => !name.startsWith("memory.db") && !name.startsWith("hnsw"))
    .flatMap((name) => {
      const path = under ? `${under}/${name}` : name;
      return statSync(join(dir, path)).isDirectory()
        ? [[`${path}/`, null], ...files(dir, path)]
        : [[path, readFileSync(join(dir, path), "utf-8")]];
    });
}

// --- the file backend -------------------------------------------------------------------------
const hit = (r: any) => [r.entry.id, r.entry.type ?? null, r.entry.content, r.score];

async function fileWorld(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const dir = mkdtempSync(join(tmpdir(), "w-"));
  clock = NOW;
  timers = [];
  plant(dir, world.files);
  let memory = new FileMemoryManager(dir, world.max ?? undefined);
  managers = [memory];
  for (const [op, ...args] of world.steps as any[]) {
    logged = [];
    let outcome: unknown[];
    try {
      let value: any = null;
      switch (op) {
        case "init": unwrap(await memory.initialize()); break;
        case "shutdown": unwrap(await memory.shutdown()); break;
        case "reopen": managers.push((memory = new FileMemoryManager(dir, world.max ?? undefined))); unwrap(await memory.initialize()); break;
        case "store": unwrap(await memory.storeConversation(args[0] as any, args[1], structuredClone(args[2]) ?? undefined)); break;
        case "retrieve": value = unwrap(await memory.retrieve(structuredClone(args[0]))).map(hit); break;
        case "cache": unwrap(await memory.cacheAnalysis({ ...args[1], analyzedAt: new Date(clock + args[2]) }, args[0])); break;
        case "cached": {
          const found: any = unwrap(await memory.getCachedAnalysis(args[0], args[1] ?? undefined));
          value = found.kind === "some" ? { ...found.value, analyzedAt: found.value.analyzedAt.getTime() } : null;
          break;
        }
        case "stats": value = memory.getStats(); break;
        case "health": value = memory.getHealth(); break;
        case "sleep": await sleep(args[0]); break;
        case "files": value = files(dir); break;
        case "plant": plant(dir, args[0]); break;
        default: throw new Error(`no op ${op}`);
      }
      outcome = [op, "ok", value];
    } catch (e) {
      outcome = [op, "err", thrown(e)];
    }
    await settle();
    trace.push(...logged, outcome);
  }
  await memory.shutdown();
  return mask(trace);
}

// --- the stores over AgentDB ------------------------------------------------------------------
function embed(dimensions: number, text: string): number[] {
  const v = new Array<number>(dimensions).fill(0);
  // Without the digits: an analysis holds its time, and the two sides' clocks differ.
  text = text.replace(/\d/g, "");
  for (let i = 0; i < text.length; i++) v[text.charCodeAt(i) % dimensions]! += 1;
  v[0]! += 1;
  return v;
}

function configOf(dir: string, c: any) {
  return {
    dbPath: dir,
    dimensions: 8,
    maxEntriesPerTier: { working: 50, ephemeral: 50, persistent: 50 },
    enableAutoTiering: false,
    ephemeralTtlMs: 86_400_000,
    ...(c.provider
      ? {
          embeddingProviderId: "fake:8",
          embeddingProvider: async (text: string) => {
            if (text.includes("boom")) throw new Error("embed boom");
            return embed(8, text);
          },
        }
      : {}),
  };
}

// The adapter hands out `undefined` for a stored entry of no type it knows.
const brief = (r: any) => r.entry === undefined ? ["<unknown>", r.score] : [r.entry.id, r.entry.type ?? null, r.entry.content, r.entry.chatId ?? null, r.entry.importance ?? null, r.entry.createdAt, r.score];

function statsOf(stats: any) {
  for (const key of ["performance", "averageQueryTimeMs"]) if (key in stats) stats[key] = "<timings>";
  // The vector store's own estimate of its memory, and what follows from it.
  if (stats.hnswStats) stats.hnswStats.memoryUsedBytes = "<bytes>";
  if (stats.quantizationStats) {
    stats.quantizationStats.compressedSizeBytes = "<bytes>";
    stats.quantizationStats.compressionRatio = "<bytes>";
  }
  return stats;
}

async function adapterWorld(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const dir = mkdtempSync(join(tmpdir(), "w-"));
  clock = NOW;
  const adapter = new AgentDBAdapter(new AgentDBMemory(configOf(dir, world) as any));
  for (const [op, ...args] of world.steps as any[]) {
    let outcome: unknown[];
    try {
      let value: any = null;
      switch (op) {
        case "init": unwrap(await adapter.initialize()); break;
        case "shutdown": unwrap(await adapter.shutdown()); break;
        case "store": unwrap(await adapter.storeConversation(args[0] as any, args[1], structuredClone(args[2]) ?? undefined)); break;
        case "seed": unwrap(await adapter.getAgentDBMemory().storeEntry(structuredClone(args[0]) as any)); break;
        case "retrieve": value = unwrap(await adapter.retrieve(structuredClone(args[0]))).map(brief); break;
        case "from_chat": value = unwrap(await adapter.retrieveFromChat(args[0] as any, structuredClone(args[1]) ?? undefined)).map(brief); break;
        case "cache": unwrap(await adapter.cacheAnalysis({ ...args[1], analyzedAt: new Date(args[2]) }, args[0])); break;
        case "cached": {
          const found: any = unwrap(await adapter.getCachedAnalysis(args[0], args[1] ?? undefined));
          value = found.kind === "some" ? found.value.analyzedAt.getTime() : null;
          break;
        }
        case "stats": value = statsOf(adapter.getStats()); break;
        case "health": value = adapter.getHealth(); break;
        case "advance": clock += args[0]; break;
        default: throw new Error(`no op ${op}`);
      }
      outcome = [op, "ok", value];
    } catch (e) {
      outcome = [op, "err", thrown(e)];
    }
    await new Promise((done) => setImmediate(done));
    trace.push(outcome);
  }
  await adapter.shutdown();
  return mask(trace);
}

function rows(dir: string): unknown {
  const db = new Database(join(dir, "memory.db"), { readonly: true });
  try {
    return db
      .prepare("SELECT id, key, value, metadata, hex(embedding), created_at, updated_at FROM memories ORDER BY rowid")
      .all()
      .map((r: any) => Object.values(r));
  } finally {
    db.close();
  }
}

async function migrationWorld(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const source = mkdtempSync(join(tmpdir(), "w-"));
  const store = mkdtempSync(join(tmpdir(), "w2-"));
  clock = NOW;
  plant(source, world.files);
  const memory = new AgentDBMemory(configOf(store, world) as any);
  unwrap(await memory.initialize());
  let calls: unknown[] = [];
  const target: any = {
    storeEntry: async (entry: any) => {
      calls.push(["storeEntry", entry.type ?? null, entry.content ?? null]);
      if (String(entry.content).includes("rejectme")) throw new Error("store rejected");
      if (String(entry.content).includes("errme")) return { kind: "err", error: new Error("store err") };
      return memory.storeEntry(entry);
    },
  };
  const config = { sourcePath: source, targetMemory: target, tierAssignment: world.tier, ...(world.max === undefined ? {} : { maxEntries: world.max }) };
  let migrator: any = new MemoryMigrator(config as any);
  for (const [op, ...args] of world.steps as any[]) {
    logged = [];
    calls = [];
    let outcome: unknown[];
    try {
      let value: any = null;
      const status = (s: any) => ({ ...s, startedAt: s.startedAt ?? null, completedAt: s.completedAt ?? null });
      switch (op) {
        case "needed": value = MemoryMigrator.isMigrationNeeded(source); break;
        case "preview": value = MemoryMigrator.getMigrationPreview(source); break;
        case "new": migrator = new MemoryMigrator(config as any); break;
        case "migrate": value = status(await migrator.migrate()); break;
        case "status": value = status(migrator.getStatus()); break;
        case "auto": {
          const done = await runAutomaticMigration(source, target);
          value = done && status(done);
          break;
        }
        case "files": value = files(source); break;
        case "rows": value = rows(store); break;
        case "plant": plant(source, args[0]); break;
        case "advance": clock += args[0]; break;
        default: throw new Error(`no op ${op}`);
      }
      outcome = [op, "ok", value];
    } catch (e) {
      outcome = [op, "err", thrown(e)];
    }
    await new Promise((done) => setImmediate(done));
    // `dryRun` is an option nothing sets; the port has none and logs none.
    for (const line of logged as any[]) delete line[3].dryRun;
    trace.push(...calls, ...logged, outcome);
  }
  await memory.shutdown();
  return mask(trace);
}

// --- inputs -----------------------------------------------------------------------------------
const WORDS = ["alpha", "bravo", "cargo", "delta", "echo", "fixture", "garnet", "harbor", "index", "juniper", "kettle", "lantern", "monobehaviour", "system", "the", "and"];
const sentence = () => Array.from({ length: 1 + int(7) }, () => pick(WORDS)).join(" ");
const FAKE_KEY = ["sk", "-", "a1B2c3D4e5F6g7H8i9J0".repeat(2)].join("");
const text = () =>
  chance(0.04) ? `${sentence()} \ud83d\ude00 \u0130 \u212A` : chance(0.04) ? `${sentence()} token ${FAKE_KEY}` : chance(0.02) ? "" : chance(0.02) ? `${sentence()} ${"x".repeat(4200)}` : sentence();
const CHATS = ["chat-a", "chat-b"];
const TYPES = ["conversation", "analysis", "note", "insight", "error", "command", "task", "project", "other"];
const IMPORTANCE = ["low", "medium", "high", "critical"];
const PATHS = ["/p/one", "/p/two"];
const DAY = 86_400_000;

const analysis = () => ({
  modules: chance(0.5) ? [{ name: "Core", className: "CoreModule", filePath: "Core.cs", namespace: "G", systems: ["A"], services: [], dependencies: [], lineNumber: 3 }] : [],
  systems: chance(0.5) ? [{ name: "Move", filePath: "Move.cs", namespace: "G", baseClass: "SystemBase", lineNumber: 9 }] : [],
  components: [{ name: "Pos", filePath: "Pos.cs", namespace: "G", isReadonly: chance(0.5), lineNumber: 1 }],
  services: [],
  mediators: [],
  controllers: [],
  events: chance(0.5) ? [{ eventType: "Moved", action: pick(["publish", "subscribe"]), filePath: "Move.cs", lineNumber: 4, className: "Move" }] : [],
  dependencies: [],
  asmdefs: [],
  prefabs: [],
  scenes: [],
  csFileCount: int(20),
  analyzedFileCount: int(20),
  skippedFiles: [],
});

const conversationOptions = () =>
  chance(0.3)
    ? null
    : {
        ...(chance(0.3) ? { tags: [pick(WORDS)] } : {}),
        ...(chance(0.5) ? { importance: pick(IMPORTANCE) } : {}),
        ...(chance(0.3) ? { turnNumber: int(9) } : {}),
        ...(chance(0.3) ? { userMessage: text() } : {}),
        ...(chance(0.3) ? { assistantMessage: text() } : {}),
        ...(chance(0.3) ? { userId: pick(["u-1", "u-2", ""]) } : {}),
      };

/** A record of `memory.json`, now and then with members of other shapes. */
const stored = (i: number, odd: number) => {
  const out: any = {
    id: `id-${i}`,
    type: pick(TYPES),
    content: chance(0.05) ? `${sentence()} rejectme` : chance(0.05) ? `${sentence()} errme` : sentence(),
    createdAt: `<iso:${-int(40) * pick([1000, 3_600_000, DAY])}>`,
    tags: chance(0.5) ? [pick(WORDS)] : [],
  };
  if (chance(0.7)) out.importance = pick(IMPORTANCE);
  if (chance(0.3)) out.accessCount = int(9);
  if (chance(0.3)) out.lastAccessedAt = `<iso:${-int(DAY)}>`;
  if (chance(0.3)) out.archived = chance(0.4);
  if (chance(0.5)) out.chatId = pick(CHATS);
  if (chance(0.2)) out.userId = "u-1";
  if (chance(0.2)) out.projectId = "p-1";
  if (chance(0.15)) out.shared = chance(0.8);
  if (chance(odd)) out.importance = pick(["urgent", 3, null, "", "constructor", "__proto__"]);
  if (chance(odd)) out.type = pick(["toString", "constructor", "__proto__", 7, null]);
  if (chance(odd)) out.tags = pick([null, "alpha", [1, "alpha"], {}]);
  if (chance(odd)) out.archived = pick(["yes", 0, null]);
  if (chance(odd)) out.chatId = pick([5, "", true]);
  if (chance(odd)) out.accessCount = "4";
  return out;
};
const memoryFile = (count: number, odd: number) =>
  JSON.stringify({ version: 1, entries: Array.from({ length: count }, (_, i) => stored(i, odd)), index: { df: {}, docCount: 0 } });
const analysisFile = (at = `<iso:${-int(3) * DAY}>`) => JSON.stringify({ projectPath: pick(PATHS), analysis: { ...analysis(), analyzedAt: at } });

const BROKEN = [
  "not json",
  "",
  "{",
  "null",
  "[]",
  '{"version":2,"entries":[]}',
  '{"version":"1","entries":[]}',
  '{"version":1,"entries":{}}',
  '{"version":1,"entries":[null]}',
  '{"version":1,"entries":[{"id":1,"content":"a"}]}',
  '{"version":1,"entries":[{"id":"a","content":2}]}',
  '{"version":1,"entries":[{"id":"a","content":"alpha","createdAt":"never"}]}',
  '{"version":1,"entries":[{"id":"a","type":"note","content":"alpha bravo","createdAt":null,"tags":[]}]}',
];

const retrieveOptions = () => {
  const mode = pick(["text", "semantic", "hybrid", "chat", "type"]);
  const out: any = { mode };
  if (mode === "chat") out.chatId = pick(CHATS);
  if (mode === "type") out.types = [pick(TYPES)];
  if (mode !== "type" && (mode !== "chat" || chance(0.7))) out.query = chance(0.05) ? "" : sentence();
  if (chance(0.5)) out.limit = pick([0, 1, 2, 3, 20, -1, 1.5]);
  if (chance(0.3)) out.minScore = pick([0, 0.05, 0.5, 0.9]);
  if (chance(0.15)) out.types = [pick(TYPES)];
  if (chance(0.15)) out.tags = [pick(WORDS)];
  if (chance(0.1)) out.importance = pick(IMPORTANCE);
  if (chance(0.1)) out.includeArchived = true;
  if (chance(0.15)) out.scope = chance(0.5) ? { chatId: pick(CHATS) } : { userId: "u-1", ...(chance(0.5) ? { projectId: "p-1" } : {}) };
  return out;
};

const fileStep = (): unknown[] => {
  const roll = int(100);
  if (roll < 34) return ["store", pick(CHATS), text(), conversationOptions()];
  if (roll < 60) return ["retrieve", retrieveOptions()];
  if (roll < 66) return ["cache", pick(PATHS), analysis(), pick([0, -DAY, -2 * DAY, 5000])];
  if (roll < 74) return ["cached", pick(PATHS), some(0.3, () => pick([0, 1000, 3 * DAY])) ?? null];
  if (roll < 82) return ["sleep", pick([1, 4999, 5000, 6000, 30000, 100_000])];
  if (roll < 85) return ["health"];
  if (roll < 90) return ["files"];
  if (roll < 93) return ["shutdown"];
  if (roll < 96) return ["reopen"];
  return ["stats"];
};
/** Every step is followed by the statistics, which hold the size of the entries as JSON. */
const watched = (steps: unknown[][]) => steps.flatMap((s) => [s, ["stats"]]);

async function main(): Promise<void> {
  const file = async (name: string, world: any) => record.case(`file ${name}`, "file", world, ((found) => () => found)(await fileWorld(world)));
  const adapter = async (name: string, world: any) => record.case(`adapter ${name}`, "adapter", world, ((found) => () => found)(await adapterWorld(world)));
  const migration = async (name: string, world: any) => record.case(`migration ${name}`, "migration", world, ((found) => () => found)(await migrationWorld(world)));

  for (let i = 0; i < 40; i++) {
    const planted: Record<string, string> = {};
    if (chance(0.5)) planted["memory.json"] = memoryFile(int(8), chance(0.4) ? 0.15 : 0);
    if (chance(0.3)) planted["analysis.json"] = analysisFile();
    await file(`${i}`, {
      max: chance(0.5) ? pick([0, 1, 3, 5, 10]) : null,
      files: planted,
      steps: watched([["init"], ...Array.from({ length: 10 + int(30) }, fileStep), ["sleep", 40_000], ["files"], ["reopen"], ["retrieve", { mode: "text", query: sentence(), minScore: 0 }], ["health"]]),
    });
  }
  for (const [i, content] of BROKEN.entries()) {
    await file(`broken ${i}`, {
      max: null,
      files: { "memory.json": content },
      steps: watched([["init"], ["files"], ["store", "chat-a", "alpha bravo", null], ["sleep", 6000], ["files"], ["shutdown"]]),
    });
  }
  for (const [i, content] of ["not json", "null", "{}", '{"analysis":null}', '{"projectPath":"/p/one","analysis":{}}', '{"projectPath":"/p/one","analysis":{"analyzedAt":"never"}}'].entries()) {
    // An analysis with members missing is only asked about under another project: the port's
    // analysis is typed and cannot hand out one without them.
    const path = content.includes("/p/one") ? "/p/two" : "/p/one";
    await file(`analysis ${i}`, { max: null, files: { "analysis.json": content }, steps: watched([["init"], ["cached", path, null]]) });
  }
  await file("a memory.json that is a directory", { max: null, files: { "memory.json": null }, steps: watched([["init"], ["store", "chat-a", "alpha", null], ["shutdown"], ["files"]]) });
  await file("a write that fails", {
    max: null,
    files: {},
    steps: watched([["init"], ["store", "chat-a", "alpha", null], ["plant", { "memory.json": null }], ["sleep", 6000], ["shutdown"], ["files"]]),
  });
  await file("changes that keep coming", {
    max: null,
    files: {},
    steps: watched([["init"], ...Array.from({ length: 12 }, () => [["store", "chat-a", sentence(), null], ["sleep", 4000], ["files"]]).flat()]),
  });

  for (let i = 0; i < 24; i++) {
    const step = (): unknown[] => {
      const roll = int(100);
      if (roll < 25) return ["store", pick(CHATS), text(), conversationOptions()];
      if (roll < 40) {
        return ["seed", {
          type: pick(TYPES.filter((t) => t !== "other")),
          content: chance(0.05) ? `${sentence()} boom` : sentence(),
          tier: pick(["working", "ephemeral", "persistent"]),
          importance: pick(IMPORTANCE),
          importanceScore: int(11) / 10,
          tags: chance(0.5) ? [pick(WORDS)] : [],
          archived: chance(0.1),
          metadata: chance(0.2) ? { userId: "u-1" } : {},
          ...(chance(0.5) ? { chatId: pick(CHATS) } : {}),
        }];
      }
      if (roll < 66) return ["retrieve", retrieveOptions()];
      if (roll < 76) return ["from_chat", pick(CHATS), chance(0.2) ? null : { ...(chance(0.5) ? { query: chance(0.1) ? "" : sentence() } : {}), ...(chance(0.5) ? { limit: pick([0, 1, 2, -1]) } : {}), ...(chance(0.3) ? { minScore: pick([0, 0.5, 0.99]) } : {}) }];
      // The time is a fixed one, long past or far ahead: it is part of the text the entry is
      // ranked by, so both clocks have to write the same.
      if (roll < 82) return ["cache", pick(PATHS), analysis(), pick([1_000_000_000_000, 4_100_000_000_000])];
      if (roll < 88) return ["cached", pick(PATHS), some(0.3, () => pick([0, 1000, 3 * DAY])) ?? null];
      if (roll < 92) return ["stats"];
      if (roll < 95) return ["health"];
      return ["advance", pick([1000, 2 * DAY])];
    };
    await adapter(`${i}`, { provider: chance(0.7), steps: [["init"], ...Array.from({ length: 8 + int(30) }, step), ["stats"], ["health"], ["shutdown"]] });
  }

  // A stored entry of no type the adapter knows, asked for in every way that reads it.
  const asked: unknown[][] = [
    ["retrieve", { mode: "text", query: "cargo delta" }],
    ["retrieve", { mode: "semantic", query: "cargo delta" }],
    ["retrieve", { mode: "hybrid", query: "cargo delta" }],
    ["retrieve", { mode: "text", query: "cargo delta", types: ["note"] }],
    ["retrieve", { mode: "text", query: "cargo delta", tags: ["echo"] }],
    ["retrieve", { mode: "text", query: "cargo delta", includeArchived: false }],
    ["retrieve", { mode: "text", query: "cargo delta", scope: { chatId: "chat-a" } }],
    ["retrieve", { mode: "text", query: "" }],
    ["retrieve", { mode: "type", types: ["conversation"] }],
    ["retrieve", { mode: "chat", chatId: "chat-a", query: "cargo" }],
    ["from_chat", "chat-a", null],
    ["from_chat", "chat-a", { query: "cargo" }],
    ["stats"],
  ];
  for (const [i, type] of ["other", "constructor", ""].entries()) {
    const unknown = { type, content: "cargo delta echo", tier: "working", importance: "low", importanceScore: 0.3, tags: ["echo"], archived: false, metadata: {}, chatId: "chat-a" };
    await adapter(`unknown ${i}`, { provider: true, steps: [["init"], ["store", "chat-a", "cargo cargo delta", null], ["seed", unknown], ...asked, ["shutdown"]] });
  }

  // Directories the original and the port each wrote.
  for (const writer of ["node", "port"]) {
    // The times of the run that wrote them are replaced: they are on neither side's clock.
    const read = (name: string) => readFileSync(new URL(`./dirs/${writer}/${name}`, import.meta.url), "utf-8")
      .replace(/202\d-\d\d-\d\dT[\d:.]+Z/g, "2015-01-01T00:00:00.000Z")
      .replace(/\b1[78]\d{11}\b/g, "1500000000000");
    const own = { "memory.json": read("memory.json"), "analysis.json": read("analysis.json") };
    await file(`directory of ${writer}`, {
      max: null,
      files: own,
      steps: watched([["init"], ["retrieve", { mode: "text", query: "harbor lantern garnet", minScore: 0 }], ["cached", "/p/one", null], ["store", "chat-a", "kettle", null], ["shutdown"], ["files"]]),
    });
    for (const marker of ["migration-progress.json", "migration-complete.json"]) {
      await migration(`directory of ${writer} with ${marker}`, {
        provider: true,
        tier: "all-persistent",
        files: { ...own, [marker]: read(marker) },
        steps: [["needed"], ["preview"], ["auto"], ["rows"], ["files"]],
      });
    }
  }

  for (let i = 0; i < 30; i++) {
    const planted: Record<string, string> = {};
    if (chance(0.95)) planted["memory.json"] = memoryFile(int(10), chance(0.3) ? 0.1 : 0);
    // A fixed time: the migrated entry holds it, and is embedded by its text.
    if (chance(0.5)) planted["analysis.json"] = analysisFile("2017-07-14T02:00:00.000Z");
    if (chance(0.15)) planted["migration-progress.json"] = JSON.stringify({ migratedIds: ["id-0", "id-2"] });
    if (chance(0.1)) planted["migration-complete.json"] = pick([JSON.stringify({ handledIds: ["id-1", 4] }), `{"completedAt":"<iso:${-DAY}>"}`, "{}", "null", "no"]);
    await migration(`${i}`, {
      provider: chance(0.7),
      tier: pick(["age", "all-persistent", "all-ephemeral"]),
      ...(chance(0.3) ? { max: pick([0, 1, 3, 100]) } : {}),
      files: planted,
      steps: [
        ["needed"], ["preview"], [pick(["migrate", "auto"])], ["status"], ["rows"], ["files"], ["needed"], ["new"], ["migrate"],
        ["advance", 1000], ["plant", { "memory.json": memoryFile(int(12), 0) }], ["needed"], ["auto"], ["rows"], ["files"],
      ],
    });
  }
  for (const [i, content] of BROKEN.entries()) {
    await migration(`broken ${i}`, { provider: true, tier: "age", files: { "memory.json": content }, steps: [["needed"], ["preview"], ["migrate"], ["auto"], ["rows"], ["files"]] });
  }
  for (const [i, content] of ["not json", "null", "{}", '{"projectPath":"/p","analysis":null}', '{"analysis":{}}'].entries()) {
    await migration(`analysis ${i}`, { provider: true, tier: "age", files: { "memory.json": memoryFile(2, 0), "analysis.json": content }, steps: [["migrate"], ["rows"], ["files"]] });
  }
  record.write();
  process.exit(0);
}

await main();
