// Records what `FileMemoryManager`, `AgentDBAdapter` and `MemoryMigrator` do in scripted worlds:
// one case is one world, its `ok` the trace. The files a step lists are the bytes the original
// wrote, and later worlds start from such files.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-memory/W5-MEM3/record.ts \
//        rust/fixtures/sb-memory/W5-MEM3/cases.json
//
// Steps under "together" are in flight at once, those under "at" start in a timer; "ticks" counts
// the ticks a call takes.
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

/** The members of an entry a caller can read, but those that say when it was used and its vector. */
const MEMBERS = [
  "type", "chatId", "userId", "projectId", "shared", "tags", "importance", "archived", "metadata", "domain", "tier", "version", "userMessage",
  "assistantMessage", "turnNumber", "projectPath", "category", "analysisVersion", "title", "source", "errorCategory", "errorCode", "location",
  "resolved", "resolution", "command", "workingDirectory", "exitCode", "success", "task", "status", "parentTaskId", "dueDate",
];
const whole = (entry: any) => Object.fromEntries(MEMBERS.filter((name) => entry[name] !== undefined).map((name) => [name, entry[name]]));

/**
 * Starts every step at once, each after its number of ticks, and waits for them all. The outcomes
 * are in the order of the steps; `order`, when given, takes the order they came in.
 */
async function together(steps: any[], run: (step: any[]) => Promise<unknown>, order?: number[]): Promise<unknown[]> {
  return Promise.all(
    steps.map(async ([ticks, step], i) => {
      for (let k = 0; k < ticks; k++) await null;
      let outcome: unknown[];
      try {
        outcome = [step[0], "ok", await run(step)];
      } catch (e) {
        outcome = [step[0], "err", thrown(e)];
      }
      order?.push(i);
      return outcome;
    }),
  );
}

/** How many ticks a step takes; one that waits for the system has no such number. */
async function ticksOf(step: any[], run: (step: any[]) => Promise<unknown>): Promise<unknown> {
  let done = false;
  const running = run(step).then(() => (done = true), () => (done = true));
  let ticks = 0;
  while (!done && ticks < 1000) {
    await null;
    ticks++;
  }
  await running;
  return done && ticks < 1000 ? ticks : "waits";
}

// --- the file backend -------------------------------------------------------------------------
const hit = (r: any) => [r.entry.id, r.entry.type ?? null, r.entry.content, r.score, whole(r.entry)];

async function fileWorld(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const dir = mkdtempSync(join(tmpdir(), "w-"));
  clock = NOW;
  timers = [];
  plant(dir, world.files);
  let memory = new FileMemoryManager(dir, world.max ?? undefined);
  managers = [memory];
  let late: unknown[] = [];
  const run = async ([op, ...args]: any[]): Promise<unknown> => {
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
      // How long a disk takes is not recorded, so neither is which step came back first.
      case "together": value = await together(args[0], run); break;
      // The steps start together in a timer of their own, among those of the manager.
      case "at":
        timers.push({ at: clock + args[0], seq: ++armed, run: () => void together(args[1], run).then((found) => late.push(["late", found])) });
        break;
      default: throw new Error(`no op ${op}`);
    }
    return value;
  };
  for (const step of world.steps as any[]) {
    logged = [];
    late = [];
    let outcome: unknown[];
    try {
      outcome = [step[0], "ok", await run(step)];
    } catch (e) {
      outcome = [step[0], "err", thrown(e)];
    }
    await settle();
    // A save counts the entries once the disk is done, by when a step in flight may have stored
    // another one or not.
    if (world.inFlight) logged = (logged as any[]).map((line) => (line[2] === "Memory flushed to disk" ? line.slice(0, 3) : line));
    trace.push(...logged, outcome, ...late);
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
const brief = (r: any) => r.entry === undefined ? ["<unknown>", r.score] : [r.entry.id, r.entry.type ?? null, r.entry.content, r.entry.chatId ?? null, r.entry.importance ?? null, r.entry.createdAt, r.score, whole(r.entry)];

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

/** Lays members over stored rows: `[row, members of the value, members of the metadata]`. */
function edit(dir: string, edits: any[]): void {
  const db = new Database(join(dir, "memory.db"));
  const rows: any[] = db.prepare("SELECT id, value, metadata FROM memories ORDER BY rowid").all();
  for (const [at, value, metadata] of edits) {
    const row = rows[at];
    if (!row) continue;
    db.prepare("UPDATE memories SET value = ?, metadata = ? WHERE id = ?")
      .run(JSON.stringify({ ...JSON.parse(row.value), ...value }), JSON.stringify({ ...JSON.parse(row.metadata), ...metadata }), row.id);
  }
  db.close();
}

async function adapterWorld(world: any): Promise<unknown> {
  const trace: unknown[] = [];
  const dir = mkdtempSync(join(tmpdir(), "w-"));
  clock = NOW;
  const open = () => new AgentDBAdapter(new AgentDBMemory(configOf(dir, world) as any));
  let adapter = open();
  const run = async ([op, ...args]: any[]): Promise<unknown> => {
    let value: any = null;
    switch (op) {
      case "init": unwrap(await adapter.initialize()); break;
      case "shutdown": unwrap(await adapter.shutdown()); break;
      case "reopen": unwrap(await adapter.shutdown()); edit(dir, args[0]); adapter = open(); unwrap(await adapter.initialize()); break;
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
      case "ticks": return ticksOf(args[0], run);
      case "together": {
        const order: number[] = [];
        const outcomes = await together(args[0], run, order);
        value = [outcomes, order];
        break;
      }
      default: throw new Error(`no op ${op}`);
    }
    return value;
  };
  for (const step of world.steps as any[]) {
    let outcome: unknown[];
    try {
      outcome = [step[0], "ok", await run(step)];
    } catch (e) {
      outcome = [step[0], "err", thrown(e)];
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
  const status = (s: any) => ({ ...s, errors: [...s.errors], startedAt: s.startedAt ?? null, completedAt: s.completedAt ?? null });
  const run = async ([op, ...args]: any[]): Promise<unknown> => {
    switch (op) {
      case "needed": return MemoryMigrator.isMigrationNeeded(source);
      case "preview": return MemoryMigrator.getMigrationPreview(source);
      case "new": migrator = new MemoryMigrator(config as any); return null;
      case "migrate": return status(await migrator.migrate());
      case "status": return status(migrator.getStatus());
      case "auto": {
        const done = await runAutomaticMigration(source, target);
        return done && status(done);
      }
      case "files": return files(source);
      case "rows": return rows(store);
      case "plant": plant(source, args[0]); return null;
      case "advance": clock += args[0]; return null;
      case "ticks": return ticksOf(args[0], run);
      case "together": {
        const order: number[] = [];
        return [await together(args[0], run, order), order];
      }
      default: throw new Error(`no op ${op}`);
    }
  };
  for (const step of world.steps as any[]) {
    logged = [];
    calls = [];
    let outcome: unknown[];
    try {
      outcome = [step[0], "ok", await run(step)];
    } catch (e) {
      outcome = [step[0], "err", thrown(e)];
    }
    await new Promise((done) => setImmediate(done));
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
  if (chance(0.1)) out.importance = [pick(IMPORTANCE)];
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
  // Steps in flight at once.
  const ticks = () => pick([0, 0, 0, 1, 2, 3, 5]);
  for (let i = 0; i < 20; i++) {
    const inFlight = (): unknown[] => {
      const roll = int(100);
      const step = roll < 45 ? ["store", pick(CHATS), text(), conversationOptions()]
        : roll < 65 ? ["retrieve", retrieveOptions()]
        : roll < 85 ? ["shutdown"]
        : roll < 95 ? ["cached", "/p/one", null]
        : ["stats"];
      return [ticks(), step];
    };
    const group = () => {
      const steps = Array.from({ length: 2 + int(4) }, inFlight);
      return chance(0.2) ? [...steps, [0, ["cache", "/p/one", analysis(), 0]]] : steps;
    };
    const round = (): unknown[][] =>
      chance(0.6) ? [["together", group()], ["files"]] : [["at", pick([1, 4993, 5000, 5007, 29_989, 30_000, 30_011]), group()], ["store", "chat-a", sentence(), null], ["sleep", pick([5000, 31_000])], ["files"]];
    await file(`in flight ${i}`, {
      inFlight: true,
      max: chance(0.4) ? pick([1, 3, 5]) : null,
      files: chance(0.5) ? { "memory.json": memoryFile(int(6), 0) } : {},
      steps: watched([["init"], ...Array.from({ length: 5 }, round).flat(), ["sleep", 40_000], ["files"]]),
    });
  }
  const seed = (type: string, metadata: any = {}) => ({
    type,
    content: chance(0.05) ? `${sentence()} boom` : sentence(),
    tier: pick(["working", "ephemeral", "persistent"]),
    importance: pick(IMPORTANCE),
    importanceScore: int(11) / 10,
    tags: chance(0.5) ? [pick(WORDS)] : [],
    archived: chance(0.1),
    metadata,
    ...(chance(0.6) ? { chatId: pick(CHATS) } : {}),
    ...(chance(0.2) ? { domain: "a-domain" } : {}),
  });
  for (let i = 0; i < 20; i++) {
    const inFlight = (): unknown[] => {
      const roll = int(100);
      const step = roll < 35 ? ["store", pick(CHATS), text(), conversationOptions()]
        : roll < 45 ? ["seed", seed(pick(TYPES.filter((t) => t !== "other")))]
        : roll < 70 ? ["retrieve", retrieveOptions()]
        : roll < 82 ? ["from_chat", pick(CHATS), chance(0.4) ? null : { query: sentence() }]
        : roll < 88 ? ["cache", pick(PATHS), analysis(), 4_100_000_000_000]
        : roll < 94 ? ["cached", pick(PATHS), null]
        : ["stats"];
      return [ticks(), step];
    };
    const round = () => ["together", Array.from({ length: 2 + int(5) }, inFlight)];
    await adapter(`in flight ${i}`, { provider: chance(0.7), steps: [["init"], ...Array.from({ length: 6 }, round), ["together", [...Array.from({ length: 2 }, inFlight), [0, ["shutdown"]], inFlight()]], ["from_chat", "chat-a", null]] });
  }

  for (const provider of [true, false]) {
    const steps: unknown[][] = [
      ["store", "chat-a", "harbor lantern", null],
      ["seed", { type: "note", content: "harbor kettle", tier: "persistent", importance: "high", importanceScore: 0.5, tags: [], archived: false, metadata: {} }],
      ...["text", "semantic", "hybrid", "type"].map((mode) => ["retrieve", { mode, query: "harbor" }]),
      ["retrieve", { mode: "text", query: "" }],
      ["retrieve", { mode: "chat", chatId: "chat-a", query: "harbor" }],
      ["retrieve", { mode: "chat", chatId: "chat-a" }],
      ["from_chat", "chat-a", { query: "harbor" }],
      ["from_chat", "chat-a", null],
      ["store", "chat-a", "boom", null],
      ["retrieve", { mode: "semantic", query: "boom" }],
      ["cache", "/p/one", analysis(), 4_100_000_000_000],
      ["cached", "/p/one", null],
    ];
    await adapter(`ticks ${provider}`, { provider, steps: [["init"], ...[...steps, ...steps].map((step) => ["ticks", step]), ["shutdown"]] });
  }

  // Entries read back from the database, whose fields the adapter fills in from the metadata.
  const FIELDS: Record<string, unknown[]> = {
    userMessage: ["said"], assistantMessage: ["answered"], turnNumber: [4], projectPath: ["/p/one"], category: ["quality", "other"], analysisVersion: ["2.0"],
    title: ["A title"], source: ["a-tool", ""], errorCategory: ["build"], errorCode: ["E1"], location: ["a.cs:3"], resolved: [true, false], resolution: ["fixed"],
    command: ["make"], workingDirectory: ["/w"], exitCode: [2], success: [false], task: ["a task"], status: ["completed", "odd"], parentTaskId: ["id-1", ""],
    dueDate: [77], projectId: ["p-1", ""], userId: ["u-1"], shared: [true],
  };
  const ODD: unknown[] = [null, 5, true, "text", [], {}];
  const fields = (p: number, odd: number) => Object.fromEntries(Object.entries(FIELDS).filter(() => chance(p)).map(([name, values]) => [name, chance(odd) ? structuredClone(pick(ODD)) : pick(values)]));
  const members = () => {
    const out: any = {};
    if (chance(0.2)) out.chatId = pick(["", null, 5, "chat-b"]);
    if (chance(0.2)) out.projectId = pick([null, 5, "p-2"]);
    if (chance(0.2)) out.domain = pick([null, "", "a-domain"]);
    if (chance(0.15)) out.tags = pick([null, [], ["alpha", "bravo"], "alpha"]);
    if (chance(0.15)) out.importance = pick([null, "urgent", "low"]);
    if (chance(0.15)) out.archived = pick([null, 1, true]);
    if (chance(0.1)) out.version = pick([null, 0, 7]);
    return out;
  };
  for (let i = 0; i < 24; i++) {
    const odd = i < 12 ? 0 : 0.3;
    await adapter(`read back ${i}`, {
      provider: chance(0.6),
      steps: [
        ["init"],
        ...TYPES.slice(0, 8).map((type) => ["seed", seed(type, fields(0.4, odd))]),
        ["store", "chat-a", sentence(), { userMessage: "said", assistantMessage: "answered", turnNumber: 2 }],
        ["retrieve", { mode: "type" }],
        ["reopen", odd ? Array.from({ length: 9 }, (_, at) => [at, members(), fields(0.2, odd)]) : []],
        ["retrieve", { mode: "type" }],
        ["from_chat", "chat-a", null],
        ["from_chat", "default", null],
        ...Array.from({ length: 6 }, () => ["retrieve", { ...retrieveOptions(), ...(chance(0.6) ? { sortBy: pick(["newest", "oldest", "most_accessed", "relevance"]) } : {}) }]),
        ["stats"],
        ["health"],
        ["shutdown"],
      ],
    });
  }

  // Two migrations of one directory at once, and one with its files changing meanwhile.
  for (let i = 0; i < 8; i++) {
    const planted = { "memory.json": memoryFile(2 + int(5), 0), ...(chance(0.5) ? { "analysis.json": analysisFile("2017-07-14T02:00:00.000Z") } : {}) };
    const one = () => pick([["auto"], ["migrate"], ["plant", { "memory.json": memoryFile(3, 0) }], ["status"], ["needed"]]);
    await migration(`in flight ${i}`, {
      provider: chance(0.5),
      tier: "age",
      files: planted,
      steps: [["together", [[0, ["auto"]], ...Array.from({ length: 1 + int(3) }, () => [int(12), one()])]], ["rows"], ["files"], ["auto"], ["files"]],
    });
  }
  // Files where one is not expected, and members no writer of these files gives.
  const five = memoryFile(5, 0);
  const oddities: [string, Record<string, string | null>][] = [
    ["progress is a directory", { "memory.json": five, "migration-progress.json": null }],
    ["marker is a directory", { "memory.json": five, "migration-complete.json": null }],
    ["marker's temporary file is a directory", { "memory.json": five, "migration-complete.json.tmp": null }],
    ["backup is a file", { "memory.json": five, backup: "in the way" }],
    ["analysis is a directory", { "memory.json": five, "analysis.json": null }],
    ["memory is a directory", { "memory.json": null }],
    ["a byte order mark", { "memory.json": `\ufeff${five}` }],
    ["entries with a length", { "memory.json": '{"version":1,"entries":{"length":20000},"index":{"df":{},"docCount":0}}' }],
    ["entries with a text length", { "memory.json": '{"version":1,"entries":{"length":"20000"},"index":{"df":{},"docCount":0}}' }],
    ["entries a text", { "memory.json": '{"version":1,"entries":"abc","index":{"df":{},"docCount":0}}' }],
    ["entries a long text", { "memory.json": JSON.stringify({ version: 1, entries: "a".repeat(11_101), index: { df: {}, docCount: 0 } }) }],
    ["odd times", { "memory.json": JSON.stringify({ version: 1, entries: [1_400_000_000_000, "1400000000000", null, true, ["2014-07-14"], {}, "2014-07-14", "14 July 2014"].map((createdAt, i) => ({ id: `id-${i}`, type: "note", content: `alpha 12 7 ${i}`, createdAt, tags: [] })), index: { df: { alpha: "2", 7: 3, 12: null }, docCount: "4" } }) }],
    ["odd ids", { "memory.json": JSON.stringify({ version: 1, entries: [1, null, {}, [1, 2], true, 1, "1", undefined].map((id) => ({ id, type: "note", content: "alpha errme", createdAt: "2017-07-14", tags: [] })), index: { df: [2, 3], docCount: 2 } }) }],
    ["no index", { "memory.json": JSON.stringify({ version: 1, entries: [] }) }],
    ["a version of its own", { "memory.json": '{"version":{"a":1},"entries":[]}' }],
  ];
  for (const [name, planted] of oddities) {
    await migration(`odd: ${name}`, { provider: true, tier: "age", files: planted, steps: [["needed"], ["preview"], ["auto"], ["rows"], ["files"], ["migrate"], ["files"]] });
    await file(`odd: ${name}`, {
      max: null,
      files: planted,
      steps: watched([["init"], ["retrieve", { mode: "text", query: "alpha 12 7", minScore: 0 }], ["store", "chat-a", "alpha 7 12", null], ["cache", "/p/one", analysis(), 0], ["shutdown"], ["files"], ["reopen"], ["retrieve", { mode: "text", query: "7 alpha 12", minScore: 0 }]]),
    });
  }
  record.write();
  process.exit(0);
}

await main();
