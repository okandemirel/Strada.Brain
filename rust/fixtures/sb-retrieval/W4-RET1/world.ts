// Runs one scenario of steps on the original stores and returns what every step gave: its value
// or error, the lines it logged and, where asked, the files.
import { mkdtempSync, readFileSync, readdirSync, rmSync, statSync, truncateSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLogger, getLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { HNSWVectorStore, _simulateMissingHnswForTests } from "../../../../src/rag/hnsw/hnsw-vector-store.js";
import { FileVectorStore } from "../../../../src/rag/vector-store.js";
import { HnswWriteMutex } from "../../../../src/memory/unified/hnsw-write-mutex.js";

_simulateMissingHnswForTests(true);
createLogger("debug", join(tmpdir(), "w4-ret1.log"));
for (const t of getLogger().transports) if (t.constructor.name !== "RingBufferTransport") t.silent = true;

export type Step = [string, ...unknown[]];

let marks = 0;
const mark = () => {
  const m = `@mark ${++marks}`;
  getLogger().debug(m);
  return m;
};
const clean = (v: unknown): unknown => {
  if (Array.isArray(v)) return v.map(clean);
  if (v && typeof v === "object") {
    return Object.fromEntries(
      Object.entries(v)
        .filter(([k, x]) => x !== undefined && k !== "stack")
        .map(([k, x]) => [k, clean(x)]),
    );
  }
  return v;
};
const since = (m: string) => {
  const all = getLogRingBuffer();
  const at = all.findIndex((e) => e.message === m);
  return all
    .slice(at + 1)
    .filter((e) => !e.message.startsWith("@mark"))
    // The warning of a missing hnswlib: the port's index is its own and is never missing.
    .filter((e) => !e.message.includes("hnswlib-node is not available; using exact"))
    .map((e) => ({ level: e.level, message: e.message, meta: e.meta ? clean(e.meta) : null }));
};

const BINARY = /\.(f64|bin)$/;
function snapshot(dir: string, prefix = ""): [string, string][] {
  let names: string[];
  try {
    names = readdirSync(join(dir, prefix)).sort();
  } catch {
    return [];
  }
  return names.flatMap((name): [string, string][] => {
    const rel = prefix + name;
    if (statSync(join(dir, rel)).isDirectory()) return snapshot(dir, rel + "/");
    const data = readFileSync(join(dir, rel));
    let text = BINARY.test(name) ? data.toString("hex") : data.toString("utf8");
    // The port writes no `quantizedVectors` (the copies are left out).
    if (name === "metadata.json") text = text.replace(/,"quantizedVectors":\[\]\}$/, "}");
    return [[rel, text]];
  });
}

const hits = (list: { id: string; chunk: unknown; score: number; distanceMetric?: string }[]) =>
  list.map((h) => ({ id: h.id, chunk: JSON.stringify(h.chunk), score: h.score, metric: h.distanceMetric ?? null }));

export async function world(steps: Step[]): Promise<unknown> {
  const root = mkdtempSync(join(tmpdir(), "w4ret1-"));
  const dir = join(root, "store");
  let hnsw: HNSWVectorStore | undefined;
  let flat: FileVectorStore | undefined;
  const call = async (step: Step): Promise<unknown> => {
    const [op, ...args] = step as [string, ...any[]];
    const store: any = hnsw ?? flat;
    switch (op) {
      case "new":
        flat = undefined;
        hnsw = new HNSWVectorStore(dir, { ...args[0], allowExactFallback: true });
        return null;
      case "newFlat":
        hnsw = undefined;
        flat = new FileVectorStore(dir, args[0]);
        return null;
      case "serializer":
        hnsw!.setWriteSerializer(new HnswWriteMutex());
        return null;
      case "write":
        mkdirSync(dir, { recursive: true });
        writeFileSync(join(dir, args[0]), args[1] === "hex" ? Buffer.from(args[2], "hex") : args[2]);
        return null;
      case "truncate":
        truncateSync(join(dir, args[0]), Math.max(0, statSync(join(dir, args[0])).size - args[1]));
        return null;
      case "delete":
        rmSync(join(dir, args[0]), { recursive: true, force: true });
        return null;
      case "mkdir":
        mkdirSync(join(dir, args[0]), { recursive: true });
        return null;
      case "rewriteMetadata": {
        const file = join(dir, "metadata.json");
        const data = JSON.parse(readFileSync(file, "utf8"));
        for (const [k, v] of args[0] as [string, unknown][]) {
          if (v === "@delete") delete data[k];
          else data[k] = v;
        }
        delete data.quantizedVectors;
        writeFileSync(file, JSON.stringify(data));
        return null;
      }
      case "files":
        return snapshot(dir);
      case "idle":
        await new Promise((r) => setTimeout(r, args[0] ?? 30));
        return null;
      case "par": {
        const order: number[] = [];
        const results = await Promise.all(
          (args[0] as Step[]).map((s, i) => run(s, false).then((v) => (order.push(i), v))),
        );
        return { order, results };
      }
      case "seq": {
        const out: unknown[] = [];
        for (const s of args[0] as Step[]) out.push(await run(s, false));
        return out;
      }
      case "tick":
        for (let i = 0; i < args[0]; i++) await null;
        return null;
      case "initialize": return (await store.initialize(), null);
      case "shutdown": return (await store.shutdown(), null);
      case "upsert": return (await store.upsert(args[0]), null);
      case "upsertBatch": return (await store.upsertBatch(args[0]), null);
      case "replaceAll": return (await store.replaceAll(args[0]), null);
      case "remove": return (await store.remove(args[0]), null);
      case "removeByFile": return (await store.removeByFile(args[0]), null);
      case "search": return hits(await store.search(args[0], args[1]));
      case "count": return store.count();
      case "dimensions": return store.dimensions;
      case "resetDimensions": return (store.resetDimensions(args[0]), null);
      case "has": return store.has(args[0]);
      case "files_of": return store.listIndexedFiles().map((f: any) => [f.filePath, f.fileContentHash ?? null]);
      case "ids_of": return store.getFileChunkIds(args[0]);
      case "stats": {
        const s = store.getHNSWStats();
        return {
          elementCount: s.elementCount,
          maxElements: s.maxElements,
          config: JSON.stringify(s.config),
          totalSearches: s.totalSearches,
          memoryUsageBytes: s.memoryUsageBytes,
          quantization: s.quantization ? [s.quantization.type, s.quantization.compressionRatio] : null,
        };
      }
      case "memory": return store.getMemoryUsage();
      case "rebuild": return (await store.rebuildIndex(), null);
      case "save": return (await store.saveIndex(args[0] ? join(root, args[0]) : dir), null);
      case "load": return (store.isInitialized, await store.loadIndex(args[0] ? join(root, args[0]) : dir), null);
      case "migrate": return await store.migrateFromLegacy(args[0] ? join(root, args[0]) : dir);
      case "clear": return (store.clear(), null);
      default: throw new Error(`unknown step ${op}`);
    }
  };
  const run = async (step: Step, logs = true): Promise<unknown> => {
    const m = logs && step[0] !== "par" ? mark() : undefined;
    let out: Record<string, unknown>;
    try {
      out = { ok: await call(step) };
    } catch (error: any) {
      out = { err: { name: String(error?.name), message: String(error?.message) } };
    }
    if (m) out.logs = since(m);
    return out;
  };
  const results = [];
  try {
    for (const step of steps) {
      if (step[0] === "par") {
        const m = mark();
        const out = (await run(step)) as Record<string, unknown>;
        out.logs = since(m);
        results.push(out);
      } else {
        results.push(await run(step));
      }
    }
    results.push({ ok: snapshot(dir) });
    await flat?.shutdown().catch(() => undefined);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
  const text = JSON.stringify(results, (_k, v) =>
    typeof v === "number" && !Number.isFinite(v) ? { $js: String(v) } : v,
  );
  return JSON.parse(
    text
      .replaceAll(dir, "<dir>")
      .replaceAll(root, "<root>")
      .replace(/corrupt-\d{4}-\d\d-\d\dT\d\d-\d\d-\d\d-\d{3}Z/g, "corrupt-<t>")
      .replace(/(chunks|vectors)-\d{10,}\.(json|bin)/g, "$1-<t>.$2")
      .replace(/\.\d+\.\d+\.[0-9a-f]{8}\.tmp/g, ".<t>.tmp"),
  );
}
