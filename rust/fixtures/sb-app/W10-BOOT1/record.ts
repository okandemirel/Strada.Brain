// Records the boot stages' order of work, failure disposal, log lines, the embedding provider
// identity and the model-selection boot, on invented configurations. No network.
import { join } from "node:path";
import { tmpdir } from "node:os";
import { writeFileSync } from "node:fs";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import {
  initializeProviderRuntimeStage,
} from "../../../../src/core/bootstrap-stages/stage-providers.js";
import {
  initializeKnowledgeStage,
  initializeOpsMonitoringStage,
} from "../../../../src/core/bootstrap-stages/stage-knowledge.js";
import { embeddingProviderIdentity, _resetWeakIdentityLog } from "../../../../src/core/bootstrap-memory.js";
import { isTransientEmbeddingVerificationError } from "../../../../src/core/bootstrap-providers.js";
import { startModelSelection } from "../../../../src/core/model-selection-boot.js";
import { loadConfig } from "../../../../src/config/config.js";
import { resolveEmbeddingProvider } from "../../../../src/rag/embeddings/embedding-resolver.js";
import { CachedEmbeddingProvider } from "../../../../src/rag/embeddings/embedding-cache.js";
import { WebSocketDashboardServer } from "../../../../src/dashboard/websocket-server.js";
import { PrometheusMetrics } from "../../../../src/dashboard/prometheus.js";
import { createLogger } from "../../../../src/utils/logger.js";

createLogger("error", join(tmpdir(), "record.log"));
const record = recorder("sb-app/boot1");
const plain = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null));

let events: unknown[] = [];
const line = (level: string) => (message: string, meta?: unknown) => {
  events.push(meta === undefined ? [level, message] : [level, message, plain(meta)]);
};
const logger = { info: line("info"), warn: line("warn"), error: line("error"), debug: line("debug") } as never;
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

// ---- the provider runtime stage -------------------------------------------------------------
interface Stage {
  provider?: "reject";
  memory?: "none" | "reject";
  channel?: "reject";
  throwing?: ("memory" | "channel" | "provider")[];
  embedding?: "none" | "ok" | "adopt" | "transient" | "permanent" | "empty";
  resolutionNotice?: string;
  /** Which finishes first. */
  order?: ("provider" | "memory" | "channel")[];
  authThrows?: boolean;
}

async function providerStage(spec: Stage) {
  events = [];
  const delay = (name: string) => sleep(10 * ((spec.order ?? ["provider", "memory", "channel"]).indexOf(name as never) + 1));
  const disposer = (name: "memory" | "channel" | "provider") => {
    events.push(`dispose ${name}`);
    if (spec.throwing?.includes(name)) throw new Error(`${name} would not close`);
  };
  const embedding = spec.embedding ?? "ok";
  const embedder = embedding === "none" ? undefined : {
    name: "Invented",
    dimensions: 8,
    adoptMeasuredDimensions(n: number) { events.push(`adopt ${n}`); },
    async embed(texts: string[]) {
      events.push(["embed", texts]);
      if (embedding === "transient") throw new Error("API error 503: try later");
      if (embedding === "permanent") throw new Error("API error 401: no");
      if (embedding === "empty") return { embeddings: [] };
      return { embeddings: [new Array(embedding === "adopt" ? 12 : 8).fill(0)] };
    },
  };
  const status = { state: "active", ragEnabled: true, configuredProvider: "auto", verified: false, usingHashFallback: false, notice: spec.resolutionNotice };
  let result: unknown;
  try {
    const out = await initializeProviderRuntimeStage(
      { channelType: "web", config: {} as never, logger },
      {
        initializeAuth: () => {
          events.push("auth");
          if (spec.authThrows) throw new Error("no auth");
          return {} as never;
        },
        resolveAndCacheEmbeddings: async () => {
          events.push("embeddings");
          return { cachedProvider: embedder as never, notice: spec.resolutionNotice, status: status as never };
        },
        initializeAIProvider: async () => {
          events.push("start provider");
          await delay("provider");
          events.push("end provider");
          if (spec.provider === "reject") throw new Error("provider broke");
          return { manager: { shutdown: () => disposer("provider") } as never, notices: ["provider notice"] };
        },
        initializeMemory: async () => {
          events.push("start memory");
          await delay("memory");
          events.push("end memory");
          if (spec.memory === "reject") throw new Error("memory broke");
          if (spec.memory === "none") return undefined;
          return { shutdown: async () => disposer("memory") } as never;
        },
        initializeChannel: async () => {
          events.push("start channel");
          await delay("channel");
          events.push("end channel");
          if (spec.channel === "reject") throw new Error("channel broke");
          return { disconnect: async () => disposer("channel") } as never;
        },
        isTransientEmbeddingVerificationError,
      },
    );
    result = {
      notices: out.startupNotices,
      memory: out.memoryManager !== undefined,
      embedder: out.cachedEmbeddingProvider !== undefined,
      status: plain(out.embeddingStatus),
    };
  } catch (error) {
    result = { threw: (error as Error).message };
  }
  return { events, result };
}

const stages: Record<string, Stage> = {};
for (const provider of [undefined, "reject"] as const)
  for (const memory of [undefined, "none", "reject"] as const)
    for (const channel of [undefined, "reject"] as const)
      stages[`p=${provider ?? "ok"} m=${memory ?? "ok"} c=${channel ?? "ok"}`] = { provider, memory, channel };
Object.assign(stages, {
  "every disposer throws": { channel: "reject", throwing: ["memory", "provider"] },
  "the channel disposer throws": { provider: "reject", throwing: ["channel"] },
  "the first rejection in list order wins": { provider: "reject", channel: "reject", order: ["channel", "memory", "provider"] },
  "memory rejects first in time": { memory: "reject", channel: "reject", order: ["channel", "memory", "provider"] },
  "no embedder": { embedding: "none", resolutionNotice: "no embeddings" },
  "dimensions adopted": { embedding: "adopt", resolutionNotice: "resolved" },
  "empty reply": { embedding: "empty" },
  "transient verification": { embedding: "transient", resolutionNotice: "resolved" },
  "permanent verification": { embedding: "permanent" },
  "auth throws": { authThrows: true },
} satisfies Record<string, Stage>);
for (const [name, spec] of Object.entries(stages)) {
  const out = await providerStage(spec);
  record.case(`provider stage: ${name}`, "provider-stage", plain(spec), () => out);
}

// ---- knowledge stage ------------------------------------------------------------------------
for (const spec of [{}, { rag: "throws" }, { learning: "throws" }, { notice: "rag notice" }] as const) {
  events = [];
  let result: unknown;
  try {
    const out = await initializeKnowledgeStage(
      { config: {} as never, logger, startupNotices: ["earlier"] },
      {
        initializeRAG: async () => {
          events.push("rag");
          if ("rag" in spec) throw new Error("rag broke");
          return { notice: "notice" in spec ? spec.notice : undefined };
        },
        initializeLearning: async () => {
          events.push("learning");
          if ("learning" in spec) throw new Error("learning broke");
          return { notices: ["learning notice"] } as never;
        },
      },
    );
    result = { notices: out.startupNotices };
  } catch (error) {
    result = { threw: (error as Error).message };
  }
  const out = { events, result };
  record.case(`knowledge stage: ${JSON.stringify(spec)}`, "knowledge-stage", plain(spec), () => out);
}

// ---- ops monitoring stage -------------------------------------------------------------------
const ops = {
  "nothing enabled": {},
  "both start": { web: "free", prometheus: "free" },
  "web socket fails": { web: "busy", prometheus: "free" },
  "prometheus fails after web socket": { web: "free", prometheus: "busy" },
  "prometheus fails alone": { prometheus: "busy" },
  "a dashboard stop that throws": { prometheus: "busy", stopThrows: true },
  "web socket with a token": { web: "free", token: true },
} as Record<string, { web?: string; prometheus?: string; token?: boolean; stopThrows?: boolean }>;
// The sandbox refuses to listen, so the two listeners' start and stop stand in: port 1 is taken.
for (const [label, server] of [["web socket", WebSocketDashboardServer], ["prometheus", PrometheusMetrics]] as const) {
  (server.prototype as any).start = async function (this: { port: number }) {
    events.push(`start ${label}`);
    if (this.port === 1) throw new Error(`listen EADDRINUSE: ${label}`);
  };
  (server.prototype as any).stop = async function () {
    events.push(`stop ${label}`);
  };
}
const port = (kind?: string) => (kind === "busy" ? 1 : 9100);
for (const [name, spec] of Object.entries(ops)) {
  events = [];
  let result: unknown;
  const dbPath = join(tmpdir(), "ops", name.replaceAll(" ", "-"));
  try {
    const out = await initializeOpsMonitoringStage(
      {
        config: {
          bindHost: "127.0.0.1",
          websocketDashboard: { enabled: spec.web !== undefined, port: port(spec.web), authToken: spec.token ? "invented-token" : undefined, allowedOrigins: [] },
          prometheus: { enabled: spec.prometheus !== undefined, port: port(spec.prometheus) },
          memory: { dbPath },
        } as never,
        logger,
        metrics: { setToolCallObserver: () => {} } as never,
      },
      {
        initializeDashboard: async () => {
          events.push("dashboard");
          return {
            stop: async () => {
              events.push("stop dashboard");
              if (spec.stopThrows) throw new Error("dashboard would not stop");
            },
          } as never;
        },
        initializeRateLimiter: () => {
          events.push("rate limiter");
          return undefined;
        },
      },
    );
    result = { servers: out.stoppableServers.length, storage: out.metricsStorage !== undefined, recorder: out.metricsRecorder !== undefined };
    for (const server of out.stoppableServers) await server.stop();
  } catch (error) {
    result = { threw: (error as Error).message };
  }
  const seen = JSON.parse(JSON.stringify(events).replaceAll(dbPath, "<db>"));
  record.case(`ops stage: ${name}`, "ops-stage", plain(spec), () => ({ events: seen, result }));
}

// ---- embedding provider identity ------------------------------------------------------------
const key = "invented" + "-value";
const identities: Record<string, string>[] = [
  { EMBEDDING_PROVIDER: "openai", OPENAI_API_KEY: key },
  { EMBEDDING_PROVIDER: "openai", OPENAI_API_KEY: key, EMBEDDING_MODEL: "text-embedding-3-large" },
  { EMBEDDING_PROVIDER: "gemini", GEMINI_API_KEY: key },
  { EMBEDDING_PROVIDER: "deepseek", DEEPSEEK_API_KEY: key },
  { EMBEDDING_PROVIDER: "mistral", MISTRAL_API_KEY: key },
  { EMBEDDING_PROVIDER: "together", TOGETHER_API_KEY: key },
  { EMBEDDING_PROVIDER: "fireworks", FIREWORKS_API_KEY: key },
  { EMBEDDING_PROVIDER: "qwen", QWEN_API_KEY: key },
  { EMBEDDING_PROVIDER: "ollama" },
  { EMBEDDING_PROVIDER: "ollama", EMBEDDING_MODEL: "nomic-embed-text:latest" },
  { EMBEDDING_PROVIDER: "ollama", EMBEDDING_MODEL: "text-embedding-3-small" },
  { EMBEDDING_PROVIDER: "ollama", EMBEDDING_MODEL: "invented/model:8b:q4" },
];
for (const env of identities) {
  events = [];
  _resetWeakIdentityLog();
  const config = loadConfig({ ANTHROPIC_API_KEY: "invented" + "-anthropic", UNITY_PROJECT_PATH: tmpdir(), ...env });
  const resolved = resolveEmbeddingProvider(config);
  let out: unknown = { resolved: false };
  if (resolved) {
    const cached = new CachedEmbeddingProvider(resolved.provider, { persistPath: join(tmpdir(), "cache") });
    const id = embeddingProviderIdentity(cached as never, logger);
    out = { resolved: true, name: cached.name, id, events };
  }
  const shown = { provider: env["EMBEDDING_PROVIDER"]!, model: env["EMBEDDING_MODEL"] ?? null };
  record.case(`identity: ${shown.provider} ${shown.model}`, "identity", shown, () => out);
}

// ---- model selection ------------------------------------------------------------------------
const catalog = { getProviderModels: () => [], onRefresh: () => () => {}, refresh: async () => {} };
const seats = { list: () => [] };
const selections: Record<string, { env: Record<string, string>; served?: boolean; unopenable?: boolean }> = {
  "nothing served": { env: {}, served: false },
  "auto with nothing named": { env: {} },
  "off": { env: { MODEL_SELECTION: "off" } },
  "pins, exclusions and a ceiling": { env: { MODEL_PINS: "claude:invented-a,openai:invented-b", MODEL_EXCLUDE: "invented-c,invented-d", MODEL_PRICE_CEILING: "7.5", MODEL_PROBES_PER_DAY: "3" } },
  "the roster cannot be opened": { env: {}, unopenable: true },
};
for (const [name, spec] of Object.entries(selections)) {
  events = [];
  const dir = join(tmpdir(), "selection", name.replaceAll(/\W/g, "-"));
  if (spec.unopenable) {
    writeFileSync(join(tmpdir(), "a-file"), "");
  }
  const loaded = loadConfig({ ANTHROPIC_API_KEY: "invented" + "-anthropic", UNITY_PROJECT_PATH: tmpdir(), ...spec.env });
  const config = { ...loaded, modelIntelligence: { ...loaded.modelIntelligence, dbPath: join(spec.unopenable ? join(tmpdir(), "a-file") : dir, "intelligence.db") } };
  const handle = startModelSelection({ config, served: spec.served === false ? undefined : { catalog, seats } as never, logger });
  events.push(handle ? "started" : "nothing");
  handle?.stop();
  handle?.stop();
  const seen = events.map((event) => (Array.isArray(event) && event[1] === "Model selection is off: the roster cannot be opened" ? [event[0], event[1]] : event));
  record.case(`selection: ${name}`, "selection", { env: spec.env, served: spec.served !== false, unopenable: spec.unopenable === true }, () => ({ events: seen }));
}

record.write();
process.exit(0);
