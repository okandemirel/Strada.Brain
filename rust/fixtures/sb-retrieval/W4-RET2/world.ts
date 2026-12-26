// The stateful parts of the original, run against collaborators that log every call.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

const src = "../../../../src";
const { RAGPipeline } = await import(`${src}/rag/rag-pipeline.js`);
const { FileVectorStore } = await import(`${src}/rag/vector-store.js`);
const { CompositeRAGPipeline } = await import(`${src}/rag/docs/composite-rag-pipeline.js`);
const { DocRAGPipeline } = await import(`${src}/rag/docs/doc-rag-pipeline.js`);
const { discoverPackageRoots, readPackageVersion } = await import(`${src}/rag/docs/version-tagger.js`);
const { CachedEmbeddingProvider } = await import(`${src}/rag/embeddings/embedding-cache.js`);
const { OpenAIEmbeddingProvider } = await import(`${src}/rag/embeddings/openai-embeddings.js`);
const { OllamaEmbeddingProvider } = await import(`${src}/rag/embeddings/ollama-embeddings.js`);

type Ring = () => { level: string; message: string; meta?: unknown }[];

/** A score to six decimals: the original's HNSW library keeps single precision. */
const near = (n: number) => Number(n.toFixed(6));

/** The log lines since the last look, with the folder masked and clock readings blanked. */
function logReader(ring: Ring, mask: (s: string) => string) {
  let seen = ring().length;
  let last = ring()[seen - 1];
  return () => {
    const all = ring();
    const from = last === undefined ? 0 : all.lastIndexOf(last) + 1;
    const fresh = all.slice(from);
    last = all[all.length - 1];
    seen = all.length;
    // The store's own lines are unit W4-RET1's: its index is exact where the original's is
    // the HNSW library.
    return fresh.filter((e) => !e.message.startsWith("[HNSWVectorStore]")).map((e) => mask(JSON.stringify([e.level, e.message, e.meta ?? null], (k, v) => (k === "stack" ? undefined : k === "indexedAt" || k === "durationMs" || k === "queuedMs" ? "<t>" : v))));
  };
}

const failure = (error: unknown) => `${(error as Error).name}: ${(error as Error).message}`;

// ─── providers over a scripted fetch ─────────────────────────────────────────

async function withFetch(replies: any[], run: (calls: unknown[]) => Promise<unknown>) {
  const calls: unknown[] = [];
  const before = globalThis.fetch;
  const random = Math.random;
  Math.random = () => 0.5;
  let next = 0;
  globalThis.fetch = (async (url: string, init: any) => {
    calls.push({ url: String(url), method: init?.method, headers: Object.entries(init?.headers ?? {}), body: init?.body });
    const reply = replies[Math.min(next++, replies.length - 1)];
    if (reply.throw) throw new TypeError(reply.throw);
    return new Response(reply.body, { status: reply.status, headers: reply.headers });
  }) as typeof fetch;
  try {
    return await run(calls);
  } finally {
    globalThis.fetch = before;
    Math.random = random;
  }
}

export async function provider(input: any, ring: Ring) {
  const logs = logReader(ring, (s) => s);
  return withFetch(input.replies, async (calls) => {
    const made = input.kind === "openai" ? new OpenAIEmbeddingProvider(input.options) : new OllamaEmbeddingProvider(input.options);
    let result: unknown;
    try {
      result = { ok: await made.embed(input.texts) };
    } catch (error) {
      result = { err: failure(error) };
    }
    return { name: made.name, dimensions: made.dimensions, result, calls, logs: logs() };
  });
}

const resolver = await import(`${src}/rag/embeddings/embedding-resolver.js`);
const config = (c: any) => ({ ...c, rag: { enabled: true, contextMaxTokens: 4000, ...c.rag } });

/** The choice, and the request the chosen provider sends for one text. */
export async function resolve(input: any) {
  return withFetch([{ status: 200, body: '{"data":[],"embeddings":[]}', headers: {} }], async (calls) => {
    const found = resolver.resolveEmbeddingProvider(config(input));
    if (found) await found.provider.embed(["a"]);
    return {
      found: found && { source: found.source, name: found.provider.name, dimensions: found.provider.dimensions, class: found.provider.constructor.name },
      calls,
      failure: resolver.describeEmbeddingResolutionFailure(config(input), "RAG"),
    };
  });
}

// ─── the cache ───────────────────────────────────────────────────────────────

function vectorOf(text: string, dimensions: number): number[] {
  return Array.from({ length: dimensions }, (_, i) => (text.charCodeAt(i % Math.max(1, text.length)) || 0) / 128 + i);
}

export async function cache(input: any, ring: Ring) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "ret2-cache-")));
  const mask = (s: string) => s.split(root).join("<root>");
  const logs = logReader(ring, mask);
  const dir = join(root, "cache");
  for (const [name, content] of Object.entries(input.files ?? {}) as [string, any][]) {
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, name), content.hex !== undefined ? Buffer.from(content.hex, "hex") : content.text);
  }
  if (input.dirInTheWay) writeFileSync(dir, "not a folder");
  const events: unknown[] = [];
  const inner = {
    name: input.name,
    dimensions: input.dimensions,
    async embed(texts: string[]) {
      events.push(["inner", texts]);
      if (texts.includes("FAIL")) throw new Error("inner failed");
      const embeddings = texts.map((t) => vectorOf(t, input.dimensions));
      if (texts.includes("SHORT")) embeddings.pop();
      return { embeddings, usage: { totalTokens: texts.join("").length } };
    },
  };
  let made = new CachedEmbeddingProvider(inner, { maxCacheSize: input.max, persistPath: input.persist === false ? undefined : dir });
  for (const [op, arg] of input.steps) {
    try {
      if (op === "initialize") await made.initialize();
      else if (op === "shutdown") await made.shutdown();
      else if (op === "embed") events.push(["embed", await made.embed(arg)]);
      else if (op === "adopt") made.adoptMeasuredDimensions(arg);
      else if (op === "dimensions") events.push(["dimensions", made.dimensions]);
      else if (op === "reopen") made = new CachedEmbeddingProvider(inner, { maxCacheSize: input.max, persistPath: dir });
      else if (op === "file") {
        const file = join(dir, "embedding-cache.bin");
        events.push(["file", existsSync(file) ? readFileSync(file).toString("hex") : null]);
      }
    } catch (error) {
      events.push(["error", op, mask(failure(error))]);
    }
    events.push(["logs", logs()]);
  }
  rmSync(root, { recursive: true, force: true });
  return events;
}

// ─── the version tagger ──────────────────────────────────────────────────────

export async function versions(input: any) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "ret2-ver-")));
  put(root, input.files);
  const at = (p: any) => (typeof p === "string" && p !== "" ? join(root, p) : p);
  const deps = { ...input.deps, corePath: at(input.deps.corePath), modulesPath: at(input.deps.modulesPath), mcpPath: at(input.deps.mcpPath) };
  const out = {
    roots: discoverPackageRoots(deps).map((r: any) => ({ name: r.name, path: r.path.split(root).join("<root>"), version: String(r.version) })),
    read: (input.read as string[]).map((p) => {
      const found = readPackageVersion(join(root, p));
      return found === null ? null : String(found);
    }),
  };
  rmSync(root, { recursive: true, force: true });
  return out;
}

function put(root: string, files: Record<string, string>) {
  for (const [rel, content] of Object.entries(files)) {
    mkdirSync(dirname(join(root, rel)), { recursive: true });
    writeFileSync(join(root, rel), content);
  }
}

/** A folder under `base` whose path is 180 units long: a context budget counts file paths, so
 *  their length is part of the result. */
function pinned(base: string): string {
  const root = join(base, "w".repeat(180 - base.length - 1));
  mkdirSync(root);
  return root;
}

// ─── the pipelines ───────────────────────────────────────────────────────────

const VOCAB = ["seed", "tray", "water", "litre", "compost", "trellis", "vine", "damage", "pool"];

function embedder(events: unknown[], mask: (s: string) => string) {
  return {
    name: "vocab",
    dimensions: VOCAB.length + 1,
    async embed(texts: string[]) {
      events.push(["embed", texts.map((t) => createHash("sha256").update(mask(t)).digest("hex").slice(0, 8))]);
      if (texts.some((t) => t.includes("FAILEMBED"))) throw new Error("embed down");
      const embeddings = texts.map((text) => (text.includes("NOVEC") ? [] : [...VOCAB.map((w) => text.toLowerCase().split(w).length - 1), 0.1]));
      return { embeddings, usage: { totalTokens: 0 } };
    },
  };
}

/** A store that keeps its entries in memory and logs each call. */
function memoryStore(name: string, events: unknown[], listing: boolean, mask: (s: string) => string) {
  let entries: any[] = [];
  const cosine = (a: number[], b: number[]) => {
    let dot = 0, na = 0, nb = 0;
    for (let i = 0; i < a.length; i++) { dot += a[i]! * b[i]!; na += a[i]! * a[i]!; nb += b[i]! * b[i]!; }
    return na && nb ? dot / Math.sqrt(na * nb) : 0;
  };
  const rel = (p: string) => mask(p).replace(/^<root>\/(project|pkg)\//, "$1/");
  const store: any = {
    async initialize() { events.push([name, "initialize"]); },
    async shutdown() { events.push([name, "shutdown"]); },
    async upsert(added: any[]) {
      events.push([name, "upsert", added.map((e) => [rel(e.chunk.filePath), e.chunk.kind, e.chunk.fileContentHash ?? null, Object.keys(e.chunk).filter((k) => e.chunk[k] !== undefined).join()])]);
      for (const e of added) entries = entries.filter((o) => o.id !== e.id).concat(e);
    },
    async remove(ids: string[]) {
      events.push([name, "remove", ids.length]);
      entries = entries.filter((e) => !ids.includes(e.id));
    },
    async removeByFile(filePath: string) {
      events.push([name, "removeByFile", rel(filePath)]);
      entries = entries.filter((e) => e.chunk.filePath !== filePath);
    },
    async search(vector: number[], topK: number) {
      events.push([name, "search", topK]);
      return entries
        .map((e) => ({ id: e.id, chunk: e.chunk, score: cosine(vector, e.vector) }))
        .sort((a, b) => b.score - a.score)
        .slice(0, topK);
    },
    count: () => entries.length,
    has: (id: string) => entries.some((e) => e.id === id),
    getFileChunkIds: (filePath: string) => entries.filter((e) => e.chunk.filePath === filePath).map((e) => e.id),
  };
  if (listing) {
    store.listIndexedFiles = () => {
      const files = new Map<string, any>();
      for (const e of entries) files.set(e.chunk.filePath, { filePath: e.chunk.filePath, fileContentHash: e.chunk.fileContentHash });
      return [...files.values()];
    };
  }
  return store;
}

export async function pipeline(input: any, ring: Ring) {
  const root = pinned(realpathSync(mkdtempSync(join(tmpdir(), "ret2-world-"))));
  const mask = (s: string) => s.split(root).join("<root>");
  const logs = logReader(ring, mask);
  const events: any[] = [];
  const project = join(root, "project");
  mkdirSync(project, { recursive: true });
  const provider = embedder(events, mask);
  const store = input.store === "memory" ? memoryStore("code", events, input.listing !== false, mask) : undefined;
  const docStore = memoryStore("docs", events, true, mask);
  const open = () => {
    const vectors = store ?? new FileVectorStore(join(root, "vectors"), provider.dimensions);
    return new RAGPipeline(provider, vectors, input.config);
  };
  let code = open();
  let docs: any;
  let composite: any;
  const packages = (input.packages ?? []).map((p: any) => ({ name: p.name, version: p.version, path: join(root, "pkg", p.name) }));
  const makeComposite = () => {
    docs = new DocRAGPipeline(provider, docStore);
    composite = new CompositeRAGPipeline(code, docs, provider, packages);
  };
  makeComposite();
  const at = (rel: string) => join(root, rel);
  const where = (r: any) => [mask(r.chunk.filePath), r.chunk.kind, r.chunk.startLine ?? null, near(r.vectorScore), near(r.finalScore), mask(r.chunk.content)];
  const options = (o: any) => o && { ...o, ...(o.filePatternRoot !== undefined ? { filePatternRoot: at(o.filePatternRoot) } : {}) };

  async function step([op, ...args]: any[]): Promise<void> {
    const target = input.composite ? composite : code;
    try {
      if (op === "write") put(root, { [args[0]]: args[1] });
      else if (op === "delete") rmSync(at(args[0]), { force: true, recursive: true });
      else if (op === "version") for (const p of packages) p.version = args[0];
      else if (op === "initialize") await target.initialize();
      else if (op === "shutdown") await target.shutdown();
      else if (op === "reopen") { code = open(); makeComposite(); }
      else if (op === "indexFile") events.push(["indexed", await target.indexFile(at(args[0]), args[1])]);
      else if (op === "removeFile") { await target.removeFile(at(args[0])); events.push(["removed", args[0]]); }
      else if (op === "indexProject") {
        const stats = await target.indexProject(project);
        events.push(["stats", stats.totalFiles, stats.totalChunks, stats.changedFiles, stats.errors.map((e: any) => [mask(e.filePath), mask(e.error)])]);
      }
      else if (op === "indexPackage") events.push(["package", await docs.indexPackage(packages[args[0]])]);
      else if (op === "search") events.push(["found", (await target.search(args[0], options(args[1]))).map(where)]);
      else if (op === "format") {
        const found = await target.search(args[0], options(args[1]));
        const out = target.formatContextWithSpans(found, args[2]);
        events.push(["context", mask(out.text), out.included.length, out.dropped.length, target.formatContext(found, args[2]) === out.text]);
      }
      else if (op === "usingHnsw") events.push(["usingHnsw", code.isUsingHNSW()]);
      else if (op === "together") await Promise.all(args[0].map(step));
    } catch (error) {
      events.push(["error", op, mask(failure(error))]);
    }
  }
  for (const s of input.steps) {
    await step(s);
    // The ring takes a line a turn late now and then.
    await new Promise(setImmediate);
    events.push(["logs", logs()]);
  }
  rmSync(root, { recursive: true, force: true });
  return events;
}
