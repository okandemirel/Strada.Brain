// Records unit W3-PRV5: model intelligence, feeds, knowledge, catalogs and their stores.
// `rust/crates/sb-providers/tests/w3_prv5_replay.rs` runs the same cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/W3-PRV5/record.ts \
//     rust/fixtures/sb-providers/W3-PRV5/cases.json
//
// SB_SEED draws other inputs; `heldout.json` was made with one after the port.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

// ── A clock that moves only when told to ───────────────────────────────────
const START = 1_800_000_000_000;
let now = START;
let nextId = 0;
const timers = new Map<number, { at: number; id: number; every?: number; run: () => void }>();
const realTimeout = setTimeout;
Date.now = () => now;
const arm = (run: () => void, ms: number | undefined, every: boolean): any => {
  const delay = ms !== undefined && ms >= 1 && ms <= 2147483647 ? Math.trunc(ms) : 1;
  const id = ++nextId;
  timers.set(id, { at: now + delay, id, run, ...(every ? { every: delay } : {}) });
  return { id, unref() { return this; }, ref() { return this; } };
};
const disarm = (handle: { id?: number } | undefined): void => { if (handle?.id !== undefined) timers.delete(handle.id); };
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => arm(fn, ms, false);
(globalThis as any).setInterval = (fn: () => void, ms?: number) => arm(fn, ms, true);
(globalThis as any).clearTimeout = disarm;
(globalThis as any).clearInterval = disarm;
AbortSignal.timeout = () => new AbortController().signal;

// Long enough for the file writes of a refresh, which run off the loop.
const writing = new Set<Promise<unknown>>();
const settle = async (): Promise<void> => {
  for (let i = 0; i < 5; i++) {
    await new Promise((resolve) => realTimeout(resolve, 3));
    await Promise.allSettled([...writing]);
  }
};
/** Moves the clock, firing what falls due in its order. */
async function advance(ms: number): Promise<void> {
  const until = now + ms;
  for (;;) {
    await settle();
    const next = [...timers.values()].filter((t) => t.at <= until).sort((a, b) => a.at - b.at || a.id - b.id)[0];
    if (!next) break;
    now = next.at;
    if (next.every) next.at = now + next.every;
    else timers.delete(next.id);
    next.run();
  }
  now = until;
  await settle();
}

// Loaded after the clock is pinned: the static catalog is stamped when its module loads.
const { createLogger, getLogRingBuffer } = await import("../../../../src/utils/logger.js");
const intelligence = await import("../../../../src/agents/providers/model-intelligence.js");
const feeds = await import("../../../../src/agents/providers/selection/model-feeds.js");
const knowledge = await import("../../../../src/agents/providers/provider-knowledge.js");
const registry = await import("../../../../src/agents/providers/provider-source-registry.js");
const { ProviderModelCatalog } = await import("../../../../src/agents/providers/provider-model-catalog.js");
const store = await import("../../../../src/agents/providers/provider-model-catalog-store.js");
const { SqliteDynamicProfilePersistence } = await import("../../../../src/agents/providers/dynamic-profile-persistence.js");
const { getBaselineProfile } = await import("../../../../src/agents/providers/provider-behavioral-profiles.js");
const cost = await import("../../../../src/common/cost-model.js");
const shape = await import("../../../../src/agents/providers/selection/model-shape.js");

const work = mkdtempSync(join(tmpdir(), "w3prv5-"));
// Only the ring buffer is kept: a file that cannot keep up would hold back every later line.
const log = createLogger("debug", join(work, "record.log")) as any;
for (const transport of [...log.transports]) if (transport.constructor.name !== "RingBufferTransport") log.remove(transport);
const out = recorder("W3-PRV5");
const seed = Number(process.env.SB_SEED ?? 20261225);
const rand = random(seed);
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));
/** Draws until `n` cases; the name carries the number. */
const times = (n: number): number[] => Array.from({ length: n }, (_, i) => i);

// ── Plain values: dates as offsets, folders masked ─────────────────────────
let folder = work;
function plain(v: unknown): any {
  if (v instanceof Error) return { name: v.name, message: v.message };
  if (v instanceof Map) return plain([...v]);
  if (typeof v === "number") {
    if (Math.abs(v - START) < 1e10) return `T+${v - START}`;
    return Number.isFinite(v) ? v : String(v);
  }
  if (typeof v === "string") {
    const masked = v.split(folder).join("<W>");
    return /^1\d{12}$/.test(masked) && Math.abs(Number(masked) - START) < 1e10 ? `T+${Number(masked) - START}` : masked;
  }
  if (Array.isArray(v)) return v.map(plain);
  if (v && typeof v === "object") {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) if (x !== undefined) Object.defineProperty(o, k, { value: plain(x), enumerable: true });
    return o;
  }
  return v ?? null;
}

let marks = 0;
function mark(): () => any[] {
  const name = `-- mark ${++marks}`;
  log.info(name);
  return () => {
    const all = getLogRingBuffer() as any[];
    const from = all.map((e) => e.message).lastIndexOf(name) + 1;
    if (from === 0) throw new Error("the log lost its mark");
    return all.slice(from).map((e) => ({ level: e.level, message: e.message, meta: plain(e.meta?.err?.stack === undefined ? (e.meta ?? null) : { ...e.meta, err: { ...e.meta.err, stack: undefined } }) }));
  };
}

// ── Faked `fetch` ──────────────────────────────────────────────────────────
type Reply = { status?: number; body?: string | null; length?: string; reject?: string };
let routes: Record<string, Reply> = {};
let fetched: any[] = [];
let since: () => any[] = () => [];
globalThis.fetch = (async (input: any, init?: any) => {
  const url = String(input);
  fetched.push({ url, headers: Object.entries((init?.headers ?? {}) as Record<string, string>), logs: since().length });
  const reply = routes[url];
  if (!reply || reply.reject !== undefined) throw new Error(reply?.reject ?? "offline");
  const headers: Record<string, string> = reply.length === undefined ? {} : { "content-length": reply.length };
  return new Response(reply.body ?? null, { status: reply.status ?? 200, headers });
}) as typeof fetch;

// ── Source registry and signals ────────────────────────────────────────────
const registryTexts: string[] = [
  "{}", "[]", "null", "5", "\"x\"", "not json", "",
  JSON.stringify({ version: "2", providers: null }),
  JSON.stringify({ version: 3, providers: "abc" }),
  JSON.stringify({ providers: [[{ url: "u" }], [{ url: 5 }]] }),
  JSON.stringify({ providers: { B: [{ url: "https://b.example/1", label: 7, kind: "text" }], "2": [{ url: "two" }], a: [{ url: "x", kind: "pdf" }, { url: "y", kind: null }, "s", null] } }),
  "{\"providers\":{\"Z\":[{\"url\":\"first\"}],\"__proto__\":[{\"url\":\"p\"}],\"z\":[{\"url\":\"second\",\"label\":null}],\"10\":[{\"url\":\"ten\",\"kind\":\"json\"}],\"E\":[]}}",
];
registryTexts.forEach((text, i) => {
  const file = join(work, `registry-${i}.json`);
  writeFileSync(file, text);
  const logs = mark();
  out.case(`registry ${i}`, "registry", { text }, () => plain({ registry: registry.loadProviderSourceRegistry(file), logs: logs() }));
});
for (const [name, path] of [["default", undefined], ["legacy", registry.DEFAULT_PROVIDER_SOURCE_REGISTRY_PATH], ["missing", join(work, "none.json")], ["folder", work]] as const) {
  const logs = mark();
  out.case(`registry ${name}`, "registry-path", { kind: name }, () => plain({ registry: registry.loadProviderSourceRegistry(path), logs: logs() }));
}

const fragments = [
  "<h1>/plan</h1>", "/loop", "/a", "/compact-now run", " /Init\n", "<script type=x>/hidden tool calling</script>",
  "<style>.a{}</style>", "<p>Grounding and tool calling support for coding workflows.</p>", "multi-agent swarm orchestration is here",
  "支持工具调用和结构化输出的智能体模型系列说明", "JSON schema and structured outputs supported", "Model Context Protocol (MCP) servers",
  "Prompt caching lowers cost &amp; latency &lt;fast&gt;", "Vision &nbsp; and audio input for multimodal work", "{\"object\":\"list\",\"data\":[]}",
  "[a list that mentions planning and loops]", "kimi-for-coding", "claude-sonnet-4-6 and claude-opus-5.", "gpt-5.5 o3-mini openai/gpt-oss",
  "Gemini-3.1-pro-preview", "MiniMax-M2.7 minimax-m2.5/highspeed", "llama-3.3 mistral-large qwen3.6-plus deepseek-chat", "haiku opus sonnet o4x",
  "hooks&#39; &quot;hook&quot; planning", "short plan", `a very long line about reasoning ${"x".repeat(180)}`, "think step by step before the answer",
  "\r\n\r\n", "<br><br>", "Browser use and computer use arrive today", "STREAMING responses with 流式输出 enabled", "搜索 and 思考 and 规划 and 循环 and 缓存 features",
  "🙂🙂🙂🙂🙂🙂🙂🙂 tool use", "reasoning and search and vision 🙂", "ſearch with the long s is here today", "Kelvin agent \u212A swarm line",
];
const providersForSignals = ["claude", "openai", "gemini", "kimi", "minimax", "ollama", "mistral", "qwen", "deepseek", "groq", "unknown", "Claude"];
for (const i of times(260)) {
  const kind = pick(["html", "markdown", "json", "text", undefined] as const);
  let content = many(14, () => pick(fragments), 1).join(pick(["\n", " ", "</li><li>", "\t"]));
  if (kind === "json" && chance(0.7)) content = JSON.stringify({ data: many(6, () => pick(fragments), 1), note: pick(fragments) });
  const source = { url: pick(["https://a.example/x", "https://b.example"]), ...(chance(0.6) ? { label: "Docs" } : {}), ...(kind ? { kind } : {}) };
  const provider = pick(providersForSignals);
  out.case(`signals ${i}`, "signals", { provider, source, content }, () => plain(registry.extractProviderOfficialSignals(provider, source, content)));
}

// ── Knowledge ──────────────────────────────────────────────────────────────
const featureNames = ["grounding", "search", "web_search", "Thinking_Level", "code_execution", "coding", "json_mode", "function_calling", "fast_inference", "latency-sensitive", "local_inference", "privacy", "offline", "prompt_caching", "context-caching", "multilingual", "reasoning", "reasoning_details", "adaptive-thinking", "code_generation", "tool_calling"];
const sizes = [0, 1000, 4000, 8000, 15999, 16000, 16001, 31999, 32000, 128_000, 249_999, 250_000, 262_144, 999_999, 1_000_000, 2_000_000, 204_800, 1500, 64500];
const size = (): number => (chance(0.6) ? pick(sizes) : int(3_000_000));
const price = (): number | undefined => pick([undefined, 0, 0.5, 1, 1.005, 2.675, 4, 4.0001, 10, 20, 21, 0.004, 15, 3.5]);
const flag = (): boolean => chance(0.5);
const optFlag = (): boolean | undefined => pick([undefined, true, false]);
const info = () => ({ contextWindow: size(), maxOutputTokens: size(), inputPricePerMillion: price(), outputPricePerMillion: price(), supportsVision: flag(), supportsThinking: flag(), supportsToolCalling: flag(), supportsStreaming: flag() });
for (const i of times(500)) {
  const provider = pick(["claude", "openai", "gemini", "ollama", "groq", "kimi", " Claude ", "OpenCode", "mystery", "", "documentation", "fireworks"]);
  const modelId = pick([undefined, "", "m1", "vendor/m1"]);
  const caps = chance(0.25) ? undefined : chance(0.5)
    ? { maxTokens: 100, structuredStreaming: false, systemPrompt: true, contextWindow: chance(0.6) ? size() : undefined, vision: flag(), thinkingSupported: optFlag(), toolCalling: flag(), streaming: flag(), specialFeatures: chance(0.8) ? many(5, () => pick(featureNames)) : undefined }
    : { contextWindow: chance(0.6) ? size() : undefined, supportsVision: optFlag(), supportsThinking: optFlag(), supportsToolCalling: optFlag(), supportsStreaming: optFlag(), specialFeatures: chance(0.8) ? many(5, () => pick(featureNames)) : undefined };
  const lookup = chance(0.3) ? undefined : { info: chance(0.7) ? info() : null, seat: pick(["none", "unknown", { input: price() ?? 1, output: price() ?? 2 }] as const) };
  const label = pick([undefined, "Label", ""]);
  const override = chance(0.15) ? pick(["claude", "openai", "groq", "ollama"]) : undefined;
  const asked: any[] = [];
  const mi = lookup && {
    getModelInfo: (id: string) => { asked.push(["info", id]); return lookup.info ?? undefined; },
    ...(lookup.seat === "none" ? {} : { getSeatPrice: (s: string, m: string) => { asked.push(["seat", s, m]); return lookup.seat === "unknown" ? undefined : lookup.seat; } }),
  };
  out.case(`knowledge ${i}`, "knowledge", { provider, modelId: modelId ?? null, caps: caps ? { full: "vision" in caps, ...plain(caps) } : null, lookup: lookup ? plain(lookup) : null, label: label ?? null, override: override ?? null }, () => {
    const snapshot = knowledge.getProviderIntelligenceSnapshot(provider, modelId, mi as any, caps as any, label, override ? getBaselineProfile(override) : undefined);
    const calls = asked.splice(0);
    return plain({
      snapshot, calls,
      text: knowledge.buildProviderIntelligence(provider, modelId, mi as any, caps as any, label),
      maxMessages: knowledge.getRecommendedMaxMessages(provider, modelId, mi as any, caps as any, label),
      context: knowledge.formatContextWindow(snapshot.contextWindow),
    });
  });
}
for (const i of times(600)) {
  // `Math.log10` is where the platforms differ in the last bit: an unknown provider's scores carry it.
  const tokens = i < 100 ? 4000 + i : 4000 + int(5_000_000);
  out.case(`context score ${i}`, "context-score", { tokens }, () => knowledge.getProviderIntelligenceSnapshot("mystery", undefined, undefined, { contextWindow: tokens }).workloadScores);
}

// ── Feeds ──────────────────────────────────────────────────────────────────
const LITELLM = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const DEV = "https://models.dev/api.json";
const modelNames = ["claude-sonnet-5", "claude-opus-5", "claude-gap-1", "gpt-5.4", "gpt-gap", "o3-mini", "o4-mini", "gemini-gap-pro", "deepseek-chat", "deepseek-r9", "qwen-thinking-x", "kimi-k2.6", "moonshot-v9", "mistral-large-3", "codestral-x", "pixtral-y", "llama-gap", "minimax-z", "groq-fast", "plain-model", "thing-free", "thing:FREE", "qwen3.6-plus", "opencode/gpt-5.5", "a/b/c", "42", "7", "Claude-SONNET-up", "ollama-local", "llama3.3", "MiniMax-M2.7", "claude-haiku-4-5"];
const routesOfFeed = ["", "openai/", "anthropic/", "together_ai/", "fireworks_ai/", "moonshot/", "dashscope/", "gemini/", "ollama/", "Ollama/", "groq/", "openrouter/anthropic/", "vertex_ai/"];
const litellmProviders = ["anthropic", "openai", "gemini", "together_ai", "fireworks_ai", "moonshot", "dashscope", "ollama", "ollama_chat", "groq", "vertex_ai-language-models", "openrouter", "xai", " Google ", "Anthropic Claude", "llamacpp", "kimi (Moonshot)", "cohere"];
const feedNumber = (): unknown => pick([undefined, undefined, null, 0, 1, 4096, 8000, 128_000, 200_000, 1_000_000, 2_000_000, 131072.5, -1, "5000"]);
const perToken = (): unknown => pick([undefined, undefined, null, 0, 0.000003, 0.000015, 0.000000004, 0.00000015, 1.25e-7, 0.0000025, 0.00075, -0.5, "0.1", 1e-13, 4.5e-12]);
const maybe = (o: Record<string, unknown>): Record<string, unknown> => Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined));
const feedFlag = (): unknown => pick([undefined, true, false, null, undefined, "yes"]);
function litellmRow(): unknown {
  if (chance(0.04)) return pick([null, 5, "x", [], {}]);
  return maybe({
    max_tokens: feedNumber(), max_input_tokens: feedNumber(), max_output_tokens: feedNumber(),
    input_cost_per_token: perToken(), output_cost_per_token: perToken(),
    supports_vision: feedFlag(), supports_function_calling: feedFlag(), supports_tool_choice: feedFlag(),
    mode: pick([undefined, "chat", "chat", "chat", "responses", "embedding", "", null]),
    litellm_provider: chance(0.85) ? pick(litellmProviders) : pick([undefined, null, "", 3]),
  });
}
const litellmFeed = (rows: number): Record<string, unknown> => {
  const feed: Record<string, unknown> = {};
  for (let i = 0; i < rows; i++) feed[chance(0.02) ? pick(["openai/", "sample_spec", ""]) : pick(routesOfFeed) + pick(modelNames)] = litellmRow();
  return feed;
};
const devProviders = ["anthropic", "openai", "google", "moonshotai-cn", "moonshotai", "alibaba-cn", "alibaba", "opencode", "opencode-go", "fireworks-ai", "togetherai", "testprovider", "ollama", "x-cn", "5"];
const devNumber = (): unknown => pick([undefined, null, 0, 2, 0.4, 1.6, 15, -3, 1e400 > 0 ? 3 : 3, "2", 200_000, 8000, 64_000]);
function devModel(key: string): unknown {
  if (chance(0.05)) return pick([null, 1, "m", []]);
  return maybe({
    id: chance(0.7) ? key : pick([undefined, null, "", pick(modelNames), 4]),
    reasoning: feedFlag(), tool_call: feedFlag(), attachment: feedFlag(),
    modalities: pick([undefined, null, {}, { input: ["text"] }, { input: ["text", "image"], output: ["text"] }, { input: null }, { input: [1] }]),
    cost: pick([undefined, null, {}, maybe({ input: devNumber(), output: devNumber() }), maybe({ input: devNumber(), output: devNumber(), cache_read: 1 })]),
    limit: pick([undefined, null, maybe({ context: devNumber(), output: devNumber() }), { context: 200_000, output: 64_000 }, { context: 8000 }]),
    reasoning_options: pick([undefined, null, [], [{ type: "toggle" }], [{ type: "effort", values: ["low", null, 3, "high"] }], [{ type: "toggle" }, { type: "effort", values: [] }], [{ type: "effort" }], [{ values: [] }]]),
    release_date: pick([undefined, "2026-01-02", null]), status: pick([undefined, "deprecated", null]),
  });
}
const devFeed = (providers: number): Record<string, unknown> => {
  const feed: Record<string, unknown> = {};
  for (let i = 0; i < providers; i++) {
    const models: Record<string, unknown> = {};
    for (const key of many(7, () => pick(modelNames))) models[key] = devModel(key);
    feed[pick(devProviders)] = chance(0.06) ? pick([null, 4, {}, { models: [] }, { name: "n" }]) : { name: "N", models };
  }
  return feed;
};
const failure = (): Reply => pick([{ reject: "offline" }, { status: 503, body: "x" }, { status: 429, body: null }, { body: "{not json" }, { body: "" }, { body: null }, { status: 204, body: null }, { body: "5" }, { body: "[1]" }, { body: "null" }, { body: "{}", length: "99999999" }, { body: "{}", length: "junk" }, { body: "\uFEFF{}" }]);
const litellmReply = (rows = int(14)): Reply => (chance(0.15) ? failure() : { body: JSON.stringify(litellmFeed(rows)) });
const devReply = (providers = int(6)): Reply => (chance(0.2) ? failure() : { body: JSON.stringify(devFeed(providers)) });
const factsOf = (facts: unknown[]) => plain(facts);
async function feedsCase(name: string, litellm: Reply, dev: Reply): Promise<void> {
  routes = { [LITELLM]: litellm, [DEV]: dev };
  await out.caseAsync(name, "feeds", { litellm, dev }, async () => {
    fetched = [];
    since = mark();
    const lite = await feeds.fetchLiteLLM();
    const other = await feeds.fetchModelsDev();
    const logs = since();
    const merged = new Map(lite.models);
    feeds.mergeEnrichment(merged, other.models);
    const alone = new Map();
    feeds.mergeEnrichment(alone, other.models);
    return plain({ fetched, logs, lite: [...lite.models.values()], liteFacts: factsOf(lite.facts), dev: [...other.models.values()], devFacts: factsOf(other.facts), merged: [...merged], alone: [...alone] });
  });
}
for (const i of times(130)) await feedsCase(`feeds ${i}`, litellmReply(), devReply());
for (const [i, key] of ["constructor", "__proto__", "Constructor "].entries()) {
  await feedsCase(`feeds inherited ${i}`, { body: JSON.stringify({ a: { max_tokens: 5, litellm_provider: key } }) }, { body: `{"${key}":{"models":{"m":{"limit":{"context":5}}}}}` });
}
for (const name of new Set([...litellmProviders, ...devProviders, "", "  ", "TOGETHERAI", "Moonshot (Kimi)", "toString"])) {
  out.case(`feed key ${JSON.stringify(name)}`, "feed-key", { name }, () => feeds.feedProviderKey(name));
}
out.case("feed key constructor", "feed-key", { name: "constructor" }, () => feeds.feedProviderKey("constructor"));

// ── Catalog and its store ──────────────────────────────────────────────────
const served = () => maybe({ id: pick(modelNames), type: pick([undefined, undefined, "image"]), createdAt: pick([undefined, 1_700_000_000_000]), contextWindow: pick([undefined, 128_000]), maxOutput: pick([undefined, 4096]), status: pick([undefined, "deprecated"]) });
const seats = ["claude", "OpenAI", " groq ", "kimi", "3", "__proto__"];
const loadedList = () => many(3, () => ({ name: pick(seats), models: many(3, () => (chance(0.3) ? pick(modelNames) : served())) }));
const persistedTexts = [
  null, "not json", "null", "5", "{}", JSON.stringify({ providers: { a: { models: [], fetchedAt: 1 } } }),
  JSON.stringify({ source: "served" }), JSON.stringify({ source: "served", providers: null }), JSON.stringify({ source: "served", providers: "ab" }),
  JSON.stringify({ source: "served", providers: [{ models: [{ id: "x" }], fetchedAt: START - 5 }] }),
  JSON.stringify({ source: "served", providers: { " OpenAI ": { models: [{ id: "x", extra: { a: [1] }, contextWindow: "big" }, null, 3, { id: 4 }, { name: "n" }, ["id"]], fetchedAt: START - 100 }, bad: { models: {}, fetchedAt: 1 }, worse: { models: [] , fetchedAt: "1" }, none: null, "2": { models: [], fetchedAt: START - 5000 } } }),
];
/** The store itself, its writes waited for before the clock moves on. */
const watched = (inner: InstanceType<typeof store.ProviderModelCatalogStore>) => ({
  load: () => inner.load(),
  save: (snapshot: any) => {
    const write = inner.save(snapshot);
    writing.add(write);
    void write.finally(() => writing.delete(write)).catch(() => {});
    return write;
  },
});
// The getter's declared fields. A file can hold anything under them: the whole model stays in
// the snapshot and the file, which are compared as they are.
const typed = (model: any): unknown =>
  Object.fromEntries(
    Object.entries({ id: "string", type: "string", createdAt: "number", contextWindow: "number", maxOutput: "number", status: "string" })
      .filter(([field, kind]) => typeof model?.[field] === kind)
      .map(([field]) => [field, model[field]]),
  );
for (const i of times(80)) {
  now = START;
  folder = join(work, `catalog-${i}`);
  const file = join(folder, "nested", "provider-model-catalog.json");
  const persisted = pick(persistedTexts);
  if (persisted !== null) { mkdirSync(join(folder, "nested"), { recursive: true }); writeFileSync(file, persisted); }
  const ttl = pick([0, 1000, 60_000]);
  const steps = many(9, () => pick<any>([
    { refresh: { onlyDue: chance(0.5) }, loaded: loadedList() },
    { refresh: {}, loaded: loadedList() },
    { refresh: { seat: pick(seats), onlyDue: true }, loaded: loadedList() },
    { refresh: {}, fail: "boom" },
    { advance: pick([1, 503, 1009, 1013, 70_007]) },
    { start: pick([100, 1000]), loaded: loadedList() },
    { stop: true },
    { listen: true },
    { unlisten: true },
  ]), 3);
  await out.caseAsync(`catalog ${i}`, "catalog", { persisted, ttl, steps }, async () => {
    timers.clear();
    let next: any = { loaded: [] };
    const events: any[] = [];
    const catalog = await ProviderModelCatalog.create({
      load: async (isDue) => {
        events.push({ load: seats.map((s) => isDue(s)) });
        if (next.fail) throw new Error(next.fail);
        return next.loaded;
      },
      now: () => Date.now(),
      ttlMs: ttl,
      persist: watched(new store.ProviderModelCatalogStore(file)),
    });
    const off: Array<() => void> = [];
    const state = () => ({
      snapshot: catalog.snapshot(),
      providers: seats.map((s) => ({ models: catalog.getProviderModels(s).map(typed), fetchedAt: catalog.getFetchedAt(s), stale: catalog.isStale(s) })),
      file: existsSync(file) ? readFileSync(file, "utf8").replace(/"fetchedAt": (\d+)/g, (_, t) => `"fetchedAt": T+${Number(t) - START}`) : null,
    });
    const results: any[] = [{ state: state() }];
    for (const step of steps) {
      let result: unknown;
      if (step.refresh) { next = step; result = await catalog.refresh(step.refresh); }
      else if (step.advance) await advance(step.advance);
      else if (step.start) { next = step; catalog.startAutoRefresh(step.start); }
      else if (step.stop) catalog.stopAutoRefresh();
      else if (step.listen) { const n = off.length; off.push(catalog.onRefresh(() => events.push({ told: n }))); }
      else off.shift()?.();
      results.push({ result, events: events.splice(0), state: state() });
    }
    catalog.stopAutoRefresh();
    return plain(results);
  });
}
for (const kind of ["parent-is-a-file", "target-is-a-folder", "tmp-is-a-folder"]) {
  folder = join(work, kind);
  mkdirSync(folder);
  const file = kind === "parent-is-a-file" ? join(folder, "f", "c.json") : join(folder, "c.json");
  if (kind === "parent-is-a-file") writeFileSync(join(folder, "f"), "");
  if (kind === "target-is-a-folder") mkdirSync(file);
  if (kind === "tmp-is-a-folder") mkdirSync(`${file}.tmp`);
  await out.caseAsync(`store ${kind}`, "store-error", { kind }, async () => {
    const catalog = new ProviderModelCatalog({ load: async () => [{ name: "a", models: ["m"] }], now: () => Date.now(), ttlMs: 1, persist: new store.ProviderModelCatalogStore(file) });
    return plain({ result: await catalog.refresh(), loaded: await new store.ProviderModelCatalogStore(file).load() });
  });
}
folder = work;
for (const [name, dbPath, env] of [["given", "/data/x", "/env"], ["env", null, "/env/y/../z"], ["empty env", null, ""], ["empty", "", "/env"]] as const) {
  if (env !== null) process.env["MEMORY_DB_PATH"] = env;
  out.case(`catalog path ${name}`, "catalog-path", { dbPath, env }, () => store.resolveProviderModelCatalogPath(dbPath ?? undefined));
  delete process.env["MEMORY_DB_PATH"];
}

// ── Dynamic profile persistence ────────────────────────────────────────────
const OLD_PROFILES = "CREATE TABLE dynamic_behavioral_profiles (key TEXT NOT NULL, dimension TEXT NOT NULL, ema REAL NOT NULL, samples REAL NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY (key, dimension))";
const dump = (file: string, tables: string[]) => {
  const db = new Database(file, { readonly: false });
  const result: Record<string, unknown> = {};
  for (const table of tables) {
    const columns = (db.prepare(`PRAGMA table_info(${table})`).all() as Array<{ name: string }>).map((c) => c.name);
    if (columns.length === 0) continue;
    const select = columns.map((c) => `typeof(${c}), ${c}`).join(", ");
    result[table] = db.prepare(`SELECT ${select} FROM ${table} ORDER BY rowid`).raw().all();
  }
  db.close();
  return result;
};
for (const i of times(60)) {
  folder = join(work, `profiles-${i}`);
  const file = join(folder, "deep", "profiles.db");
  const old = chance(0.3);
  const seeded = old ? many(3, (n) => ({ key: `k${n}`, dimension: "deepPlanning", ema: rand(), samples: int(9) + 0.5, updated_at: int(1000) })) : [];
  if (old) {
    mkdirSync(join(folder, "deep"), { recursive: true });
    const db = new Database(file);
    db.exec(OLD_PROFILES);
    for (const r of seeded) db.prepare("INSERT INTO dynamic_behavioral_profiles VALUES (?, ?, ?, ?, ?)").run(r.key, r.dimension, r.ema, r.samples, r.updated_at);
    db.close();
  }
  const saves = many(3, () => many(4, () => ({
    key: pick(["openai", "openai::gpt", "", "b"]), dimension: pick(["deepPlanning", "fastExecution", "zz"]),
    ema: pick([0, 0.25, 1, 0.123456789012345]), samples: pick([1, 1.5, 3]), updatedAt: int(100000),
    ...(chance(0.7) ? { observations: pick([0, 1, 2.9, -4, 7]) } : {}),
  })));
  await out.caseAsync(`profiles ${i}`, "profiles", { old, seeded, saves }, async () => {
    const results: unknown[] = [];
    let persist = new SqliteDynamicProfilePersistence(file);
    results.push(persist.load());
    for (const rows of saves) { persist.save(rows); results.push(persist.load()); }
    persist.close();
    persist.close();
    persist = new SqliteDynamicProfilePersistence(file);
    results.push(persist.load());
    persist.close();
    return plain({ results, dump: dump(file, ["dynamic_behavioral_profiles"]) });
  });
}

// ── The service ────────────────────────────────────────────────────────────
const TABLES = ["model_info", "model_meta", "provider_official_snapshot", "model_facts"];
const sourceUrls = ["https://official.example/one", "https://official.example/two", "https://official.example/three"];
const ids = [...modelNames, "openai/gpt-5.4", "x/claude-sonnet-5", "x/", "nothing", "accounts/fireworks/models/gap", "qwen3.6-plus"];
const seatsAsked = ["claude", "anthropic", "openai", "opencode", "opencode2", "ollama", "gemini", "kimi", "together", "groq", "qwen"];
const officialReply = (): Reply => pick([{ body: many(5, () => pick(fragments), 1).join("\n") }, { body: "<p>/plan</p><p>Grounding and tool calling support.</p>" }, { status: 500, body: "" }, { reject: "offline" }, { body: "nothing to see here" }, { body: null }, { body: "x", length: "20000000" }]);
const seedRows = () => many(4, () => ({
  table: "model_info",
  values: [pick(modelNames), pick(["anthropic", "together_ai", "openai", "claude", "constructor", "moonshot"]), pick([5, 100_000, 2.5]), pick([5, 4096]), pick([0, 1, 2.5]), pick([0, 2]), pick([0, 1]), pick([0, 1]), pick([0, 1, 2]), 1, -pick([0, 1000, 100_000_000])],
}));
const seedSnapshots = () => many(3, () => ({
  table: "provider_official_snapshot",
  values: [pick(["claude", "gemini", "one"]), -pick([0, 5000, 90_000_000]), pick(['["https://a"]', "{bad", "[]"]), pick(["[]", '[{"kind":"model","title":"t","value":"v","url":"u","sourceLabel":"l","tags":["model"]}]', "{not json"]), pick(['["search"]', "[]", ""])],
}));
for (const i of times(60)) {
  now = START;
  folder = join(work, `service-${i}`);
  mkdirSync(folder);
  const dbPath = join(folder, "db", "models.db");
  const sources = chance(0.2) ? null : JSON.stringify({ providers: Object.fromEntries(many(3, (n) => [pick(["claude", "gemini", "one", "kimi"]), many(2, () => ({ url: sourceUrls[n % 3]!, ...(chance(0.5) ? { label: "L" } : {}) }), 1)])) });
  if (sources !== null) writeFileSync(join(folder, "sources.json"), sources);
  const refreshHours = pick([undefined, 1, 24, 0.5]);
  const world = (): Record<string, Reply> => ({
    [LITELLM]: chance(0.3) ? failure() : litellmReply(3 + int(10)),
    [DEV]: chance(0.3) ? failure() : devReply(1 + int(4)),
    ...Object.fromEntries(sourceUrls.map((u) => [u, officialReply()])),
  });
  const offline = (): Record<string, Reply> => (chance(0.5) ? {} : world());
  const blocked = chance(0.04);
  if (blocked) writeFileSync(join(folder, "db"), "");
  const steps: any[] = [];
  if (chance(0.25)) steps.push({ do: "refresh", world: offline() });
  if (chance(0.3) && !blocked) steps.push({ do: "seed", rows: [...seedRows(), ...seedSnapshots(), ...(chance(0.5) ? [{ table: "model_meta", values: ["last_refresh", pick(["-1000", "-200000000", "soon", "0"])] }] : [])] });
  steps.push({ do: "init", world: chance(0.6) ? world() : offline(), ...(chance(0.35) ? { refreshOnInitialize: false } : {}) });
  for (const _ of many(5, () => 0, 1)) {
    steps.push(pick<any>([
      { do: "refresh", world: world() },
      { do: "refresh", world: offline() },
      { do: "advance", ms: pick([5, 1_900_007, 3_700_013, 90_000_017]), world: offline() },
      { do: "restart", world: offline(), ...(chance(0.4) ? { refreshOnInitialize: false } : {}) },
    ]));
  }
  steps.push({ do: "shutdown" });
  await out.caseAsync(`service ${i}`, "service", { sources, refreshHours: refreshHours ?? null, blocked, steps }, async () => {
    timers.clear();
    const options = { providerSourcesPath: join(folder, "sources.json"), ...(refreshHours === undefined ? {} : { refreshHours }) };
    let service = new intelligence.ModelIntelligenceService(options);
    const results: any[] = [];
    const view = () => ({
      size: service.size,
      all: service.getAllModels(),
      info: ids.map((id) => service.getModelInfo(id)),
      byProvider: ["claude", "anthropic", "openai", "Kimi (Moonshot)", "opencode"].map((p) => service.getProviderModels(p).map((m) => m.id)),
      official: ["claude", "Gemini", "one", "kimi"].map((p) => service.getProviderOfficialSnapshot(p)),
      health: [undefined, "", " Claude ", "gemini", "one"].map((p) => service.getCatalogHealth(p)),
      stale: service.isStale(),
      seats: seatsAsked.map((s) => ["claude-sonnet-5", "gpt-5.4", "gpt-gap", "qwen3.6-plus", "claude-haiku-4-5-20251001", "thing-free", "plain-model"].map((m) => service.getSeatPrice(s, m) ?? null)),
      rates: ["openai", "claude", "groq"].map((s) => cost.resolveCostRates(s, "gpt-gap")),
      // The declared fields of a shape.
      shape: seatsAsked.slice(0, 4).map((s) => {
        const facts = shape.statedFacts(s, "gpt-gap") as any;
        return facts ? Object.fromEntries(["contextWindow", "maxOutputTokens", "supportsVision", "reasoningEfforts", "releaseDate", "structuredOutput"].map((f) => [f, facts[f]])) : null;
      }),
    });
    for (const step of steps) {
      fetched = [];
      since = mark();
      if (step.world) routes = step.world;
      let result: unknown;
      if (step.do === "init") await service.initialize(dbPath, step.refreshOnInitialize === false ? { refreshOnInitialize: false } : {});
      else if (step.do === "refresh") result = await service.refresh();
      else if (step.do === "advance") await advance(step.ms);
      else if (step.do === "restart") {
        service.shutdown();
        service = new intelligence.ModelIntelligenceService(options);
        await service.initialize(dbPath, step.refreshOnInitialize === false ? { refreshOnInitialize: false } : {});
      } else if (step.do === "shutdown") service.shutdown();
      else {
        mkdirSync(join(folder, "db"), { recursive: true });
        const db = new Database(dbPath);
        db.exec("CREATE TABLE IF NOT EXISTS model_info (id TEXT PRIMARY KEY, provider TEXT NOT NULL, context_window INTEGER NOT NULL, max_output_tokens INTEGER NOT NULL, input_price_per_million REAL NOT NULL, output_price_per_million REAL NOT NULL, supports_vision INTEGER NOT NULL DEFAULT 0, supports_thinking INTEGER NOT NULL DEFAULT 0, supports_tool_calling INTEGER NOT NULL DEFAULT 0, supports_streaming INTEGER NOT NULL DEFAULT 0, last_updated INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS model_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS provider_official_snapshot (provider TEXT PRIMARY KEY, last_updated INTEGER NOT NULL, source_urls_json TEXT NOT NULL, signals_json TEXT NOT NULL, feature_tags_json TEXT NOT NULL)");
        for (const row of step.rows) {
          const values = [...row.values];
          // Times are written as offsets from now.
          if (row.table === "model_info") values[10] = now + values[10];
          if (row.table === "provider_official_snapshot") values[1] = now + values[1];
          if (row.table === "model_meta" && /^-\d+$/.test(values[1])) values[1] = String(now + Number(values[1]));
          db.prepare(`INSERT OR REPLACE INTO ${row.table} VALUES (${values.map(() => "?").join(", ")})`).run(...values);
        }
        db.close();
      }
      await settle();
      const logs = since();
      results.push({ result, fetched: fetched.splice(0), logs, view: view() });
    }
    service.shutdown();
    const tables = !blocked && existsSync(dbPath) ? dump(dbPath, TABLES) : null;
    timers.clear();
    return plain({ results, tables });
  });
}

// ── A database written by the original, to be read by the port ──────────────
for (const i of times(3)) {
  now = START;
  folder = join(work, `written-${i}`);
  const dbPath = join(folder, "models.db");
  const sourcesFile = join(folder, "sources.json");
  mkdirSync(folder);
  writeFileSync(sourcesFile, JSON.stringify({ providers: { claude: [{ url: sourceUrls[0], label: "Docs" }] } }));
  routes = { [LITELLM]: { body: JSON.stringify(litellmFeed(60)) }, [DEV]: { body: JSON.stringify(devFeed(12)) }, [sourceUrls[0]!]: { body: fragments.join("\n") } };
  const writer = new intelligence.ModelIntelligenceService({ providerSourcesPath: sourcesFile });
  await writer.initialize(dbPath);
  writer.shutdown();
  timers.clear();
  const bytes = readFileSync(dbPath).toString("base64");
  routes = {};
  await out.caseAsync(`written ${i}`, "written", { database: bytes }, async () => {
    const reader = new intelligence.ModelIntelligenceService({ providerSourcesPath: join(folder, "none.json") });
    await reader.initialize(dbPath, { refreshOnInitialize: false });
    const view = {
      all: reader.getAllModels(),
      official: reader.getProviderOfficialSnapshot("claude"),
      seats: seatsAsked.map((s) => modelNames.map((m) => reader.getSeatPrice(s, m) ?? null)),
      stale: reader.isStale(),
    };
    reader.shutdown();
    timers.clear();
    return plain(view);
  });
}

rmSync(work, { recursive: true, force: true });
out.write();
process.exit(0);
