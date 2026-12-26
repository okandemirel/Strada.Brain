// Cases drawn by the checker of unit W3-PRV5: odd text, JSON as text (so that a key can come
// twice, be `__proto__`, or hold a number `JSON.stringify` never writes), bodies in chunks, and
// refreshes that overlap or are cut by a shutdown. `rust/crates/sb-providers/tests/
// w3_prv5_checker_test.rs` runs them on the port, with the runner of `record.ts`.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/W3-PRV5/record-checker.ts \
//     rust/fixtures/sb-providers/W3-PRV5/checker.json
//
// SB_SEED draws other inputs.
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
  for (let i = 0; i < 4; i++) {
    await new Promise((resolve) => realTimeout(resolve, 1));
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
type Reply = { status?: number; body?: string | null; length?: string; reject?: string; delay?: number; hex?: string[]; pad?: number };
let routes: Record<string, Reply> = {};
let fetched: any[] = [];
const taken = new Set<number>();
let since: () => any[] = () => [];
globalThis.fetch = (async (input: any, init?: any) => {
  const url = String(input);
  fetched.push({ url, headers: Object.entries((init?.headers ?? {}) as Record<string, string>), logs: since().length });
  const reply = routes[url];
  if (reply?.delay) {
    // No two answers in one millisecond: their order would be the timers', not the service's.
    let at = now + reply.delay;
    while (taken.has(at)) at++;
    taken.add(at);
    const wait = at - now;
    await new Promise<void>((resolve) => setTimeout(resolve, wait));
  }
  if (!reply || reply.reject !== undefined) throw new Error(reply?.reject ?? "offline");
  const headers: Record<string, string> = reply.length === undefined ? {} : { "content-length": reply.length };
  if (reply.hex) {
    const chunks = [...reply.hex.map((h) => Buffer.from(h, "hex")), ...(reply.pad ? [Buffer.alloc(reply.pad, " ")] : [])].map((c) => new Uint8Array(c));
    return new Response(new ReadableStream({ start(c) { for (const chunk of chunks) c.enqueue(chunk); c.close(); } }), { status: reply.status ?? 200, headers });
  }
  return new Response(reply.body ?? null, { status: reply.status ?? 200, headers });
}) as typeof fetch;


// ── Text the recorder does not draw ────────────────────────────────────────
const bits = ["<", ">", "<script", "<ſcript>", "</script>", "</SCRIPT>", "</ſcript>", "<style ", "</style>", "&nbsp;", "&nbſp;", "&amp;lt;", "&#39;", "&QUOT;", "ſ", "\u212A", "İ", "ı", "ß", "Σ", "ς", "\u2028", "\u2029", "\u0085", "\u00a0", "\ufeff", "\u180e", "\v", "\f", "\t", "\r", "\n", " ", "  ", "/", "/a", "/ab", "/plan", "/K\u212Ax", "/ſet-up", "/a_b", "-", ".", "_", "1", "é", "日本", "🙂", "e\u0301", "gpt", "gpt-5", "GPT-ſ", "o1", "o3-mini.", "O4\u212A", "claude", "opus-4.8/", "kimi-k2", "\u212Aimi-x", "llama3", "qwen/", "mistral-", "tool", "tool\u00a0use", "toolcalling", "tool-use", "functionCalling", "json", "schema", "jſon mode", "agent", "agentſ", "éagent", "agenté", "_agent", "智能体", "hook", "hooks", "hoo\u212As", "think", "reasoning", "search", "\u017Fearch", "cache", "cached", "recaching", "plan", "loop", "{", "[", "\"object\"", "coding", "codin", "stream", "browser use", "computer  use", "video", "MCP", "model context protocol", "x".repeat(15), "x".repeat(150), "🙂".repeat(80), "$&", "$1"];
const soup = (n: number): string => Array.from({ length: 1 + int(n) }, () => pick(bits)).join(pick(["", "", " ", "\n"]));
const jsonBits = ["\"\\ud800 agent swarm and tool use\"", "1e999", "-0", "1e21", "0.1e-7", "123456789012345678901234567890", "{\"__proto__\":{\"search\":\"tool calling for agents\"}}", "{\"b\":1,\"2\":\"a plan for the coding agent\",\"1\":[],\"b\":{}}", "\"\\u2028 think about reasoning now\"", "[]", "{}", "\"gpt-5\\nclaude-x /plan \"", "\"line\\t/loop\"", "null", "\"\\u007f\\u0000 hooks are here now\""];
for (const i of times(500)) {
  const kind = pick(["html", "markdown", "json", "json", "text", undefined, "pdf"] as const);
  const content = kind === "json" && chance(0.8) ? pick([() => `[${many(5, () => pick(jsonBits)).join(",")}]`, () => `{"a":${pick(jsonBits)}, "c": ${JSON.stringify(soup(20))}}`, () => `\ufeff[]`, () => `[1,] agent tool use here`])() : soup(40);
  const source = { url: pick(["https://a.example/x", ""]), ...(chance(0.5) ? { label: pick<any>(["Docs", "", null, 0, false, 1e21, ["a", null, [1, 2]], { a: 1 }]) } : {}), ...(kind ? { kind } : {}) };
  const provider = pick(["claude", "CLAUDE", " claude", "openai", "ollama", "kimi", "\u212Aimi", "qwen", "mistral", "unknown", ""]);
  // The answer's label is text in the port.
  out.case(`signals ${i}`, "signals", { provider, source, content }, () => plain(registry.extractProviderOfficialSignals(provider, source as any, content)).map((s: any) => ({ ...s, sourceLabel: String(s.sourceLabel) })));
}
for (const [i, content] of [`${"x".repeat(12)} agent`, `${"x".repeat(11)} agent`, `agent ${"🙂".repeat(87)}`, `agent ${"🙂".repeat(87)}x`, "[".repeat(2000) + "]".repeat(2000), "{\"a\":".repeat(3000) + "1" + "}".repeat(3000), "<script>".repeat(300) + "tool use for agents", "<".repeat(5000), `/a${"b".repeat(31)}`, `/a${"b".repeat(32)}`, `/a${"b".repeat(33)}`, `claude-${"b".repeat(63)}`, `claude-${"b".repeat(64)} x`, `claude-${"b.".repeat(40)}`, many(1, () => 0, 1) && Array.from({ length: 30 }, (_, n) => `/cmd-${n}`).join(" ")].entries()) {
  for (const kind of ["html", "json"]) out.case(`signals edge ${kind} ${i}`, "signals", { provider: "claude", source: { url: "u", kind }, content }, () => plain(registry.extractProviderOfficialSignals("claude", { url: "u", kind } as any, content)));
}

// ── Registry files ─────────────────────────────────────────────────────────
const src = (url: string, more = {}) => [{ url, ...more }];
const registryTexts: string[] = [
  "\ufeff{}", "{\"providers\":{},}", "{\"a\":1", "{\"a\":\"\u0001\"}", "[1 2]", "{'a':1}", "tru", "\"\\x\"", "{\"a\":01}", "é", "{\"providers\":é and more text that goes on for a while}", "\"abc", "-", "1.", "{} x", "   ", "false", "{\"a\" 1}", "[1,]", "\"\\ud800",
  JSON.stringify({ version: null, providers: false }), "{\"version\":1e999,\"providers\":7}", "{\"version\":-0}", "{\"version\":2.5,\"providers\":[]}",
  JSON.stringify({ providers: { İx: src("a"), "i\u0307x": src("b"), "\u212Aimi": src("c"), kimi: src("d"), " Kimi ": src("e") } }),
  "{\"providers\":{\"01\":[{\"url\":\"a\"}],\"4294967295\":[{\"url\":\"b\"}],\"4294967294\":[{\"url\":\"c\"}],\"-1\":[{\"url\":\"d\"}],\"9\":[{\"url\":\"e\"}],\"1.5\":[{\"url\":\"f\"}],\"\":[{\"url\":\"\"}]}}",
  "{\"providers\":{\"__PROTO__\":[{\"url\":\"a\"}],\"constructor\":[{\"url\":\"b\"}],\"toString\":[{\"url\":\"c\"}]}}",
  JSON.stringify({ providers: { a: [{ url: "u", label: { x: [1] }, kind: "HTML" }, { url: "u", label: { x: [1] } }, { url: "v", label: [1, null], more: 1 }, { url: "w", label: "", kind: "" }, { url: "z", label: false, kind: ["html"] }, [["url", "x"]]] } }),
  "{\"providers\":{\"a\":[{\"__proto__\":{\"url\":\"p\"}},{\"url\":\"q\",\"url\":\"r\"},{\"url\":\"\\ud800\"}]},\"providers\":{\"b\":[{\"url\":\"\\ud83d\\ude42\"}]}}",
  JSON.stringify({ providers: { a: { length: 1, 0: { url: "x" } } } }), JSON.stringify([{ providers: { a: src("x") } }]), JSON.stringify({ providers: { __proto__x: src("x") } }),
];
registryTexts.forEach((text, i) => {
  const file = join(work, `registry-${i}.json`);
  writeFileSync(file, text);
  const logs = mark();
  out.case(`registry ${i}`, "registry", { text }, () => plain({ registry: registry.loadProviderSourceRegistry(file), logs: logs() }));
});
for (const [i, path] of ["/a//b/../none.json", "/./x/", "/registry-0.json/y", "/a b\u00a0"].entries()) {
  const logs = mark();
  out.case(`registry given ${i}`, "registry-path", { kind: "given", path }, () => plain({ registry: registry.loadProviderSourceRegistry(work + path), logs: logs() }));
}

// ── Knowledge ──────────────────────────────────────────────────────────────
const oddFeatures = ["JSON_MODE", "Web__Search", "web_search", "WEB_SEARCH", "OFFLİNE", "PRİVACY", "\u212Aelvin", "multilingual", "MultiLingual", "streaming", "Long_Context", "", "_", "coding", "Coding", "tool_calling", "privacy"];
const oddSize = (): number => pick([-1, 0.5, 3999.5, 4000.0000001, 1e300, 1e21, 500, 1499, 1500, 2500, 31999.99, 249999.5, 1e15, 128_000]);
const oddPrice = (): number | undefined => pick([undefined, 1e21, 1e-7, 0.005, 0.015, 1.255, 1.045, 8.345, -1, -0.001, 1e20, 123456789.125, 0.1 + 0.2, 1.0000001]);
for (const i of times(150)) {
  const provider = pick(["constructor", "toString", "__proto__", "KIMI (Moonshot)", "Claude", "İ", "anthropic", "openai:sub", "mystery", "", "openai", "hasOwnProperty"]);
  const modelId = pick([undefined, "", "m1", " "]);
  const info = () => ({ contextWindow: oddSize(), maxOutputTokens: 1, inputPricePerMillion: oddPrice(), outputPricePerMillion: oddPrice(), supportsVision: chance(0.5), supportsThinking: chance(0.5), supportsToolCalling: chance(0.5), supportsStreaming: chance(0.5) });
  const caps = chance(0.2) ? undefined : { contextWindow: chance(0.7) ? oddSize() : undefined, supportsVision: pick([undefined, true, false]), supportsThinking: pick([undefined, true, false]), supportsToolCalling: pick([undefined, true, false]), supportsStreaming: pick([undefined, true, false]), specialFeatures: many(6, () => pick(oddFeatures)) };
  const lookup = chance(0.3) ? undefined : { info: chance(0.7) ? info() : null, seat: pick(["none", "unknown", { input: oddPrice() ?? 1, output: oddPrice() ?? 2 }] as const) };
  const label = pick([undefined, "Label", ""]);
  const asked: any[] = [];
  const mi = lookup && {
    getModelInfo: (id: string) => { asked.push(["info", id]); return lookup.info ?? undefined; },
    ...(lookup.seat === "none" ? {} : { getSeatPrice: (s: string, m: string) => { asked.push(["seat", s, m]); return lookup.seat === "unknown" ? undefined : lookup.seat; } }),
  };
  out.case(`knowledge ${i}`, "knowledge", { provider, modelId: modelId ?? null, caps: caps ? { full: false, ...plain(caps) } : null, lookup: lookup ? plain(lookup) : null, label: label ?? null, override: null }, () => {
    const snapshot = knowledge.getProviderIntelligenceSnapshot(provider, modelId, mi as any, caps as any, label);
    const calls = asked.splice(0);
    return plain({ snapshot, calls, text: knowledge.buildProviderIntelligence(provider, modelId, mi as any, caps as any, label), maxMessages: knowledge.getRecommendedMaxMessages(provider, modelId, mi as any, caps as any, label), context: knowledge.formatContextWindow(snapshot.contextWindow) });
  });
}

// ── Feeds ──────────────────────────────────────────────────────────────────
const LITELLM = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const DEV = "https://models.dev/api.json";
const numbers = ["0", "-0", "0.0", "1e999", "-1e999", "1e-400", "5e-324", "1e300", "0.5", "1.5", "200000", "4096", "9007199254740993", "-1e-9", "true", "\"7\"", "null", "[]", "{}"];
const tokenPrice = (): string => (chance(0.3) ? pick(numbers) : chance(0.5) ? String(int(1e6) / 1e12 + 0.5e-12) : String(rand() * 10 ** -int(14)));
const quoted = (s: string): string => JSON.stringify(s);
const oddIds = ["claude-opus-5", "CLAUDE-SONNET", "\u212Aimi-\u212A2", "kimi-\u212A2", "kimi-K2", "qwen\nthinking", "qwen thinking", "O3-x", "ſonnet", "x-free", "x:free", "X-FREE", "a//b", "/x", "x/", "/", "constructor", "__proto__", "toString", "10", "9", "01", "İlaude", "gpt🙂", "\u0000z", "a\u0000b", "opencode/m", "llama-guard", "ollama-llama", "", " ", "deepſeek"];
const oddRoutes = ["", "", "OLLAMA/", "ollama/", "/", "a/b/", "openai/"];
const oddProviders = ["ANTHROPIC", "\u00a0Google\ufeff", "Together_AI", "\u212AIMI", "ollama", "LMStudio", "vllm", "OLLAMA_CHAT", "\t", " ", "claude (Anthropic)", "x (y) (z)", "opencode", "OpenCode Zen", "İ", "moonshot"];
const field = (name: string, value: string): string => `${quoted(name)}:${value}`;
const flagText = (): string => pick(["true", "false", "null", "0", "\"true\""]);
const litellmText = (rows: number): string => `{${many(rows, () => field(pick(oddRoutes) + pick(oddIds), `{${[
  ...["max_tokens", "max_input_tokens", "max_output_tokens"].filter(() => chance(0.6)).map((f) => field(f, chance(0.75) ? pick(["0", "4096", "200000", "1.5"]) : pick(numbers))),
  ...["input_cost_per_token", "output_cost_per_token"].filter(() => chance(0.7)).map((f) => field(f, tokenPrice())),
  ...["supports_vision", "supports_function_calling", "supports_tool_choice"].filter(() => chance(0.4)).map((f) => field(f, chance(0.8) ? pick(["true", "false", "null"]) : flagText())),
  ...(chance(0.3) ? [field("mode", pick(["\"chat\"", "\"Chat\"", "\"\"", "\"responses\"", "\"completion\"", "[]"]))] : []),
  ...(chance(0.7) ? [field("litellm_provider", quoted(pick(oddProviders)))] : []),
  ...(chance(0.1) ? ["\"__proto__\":{\"max_tokens\":77,\"mode\":\"embedding\"}"] : []),
].join(",")}}`)).join(",")}}`;
const devText = (providers: number): string => `{${many(providers, () => field(pick(["anthropic", "x-cn", "-cn", "X-CN", "moonshotai-cn", "moonshotai", "", " ", "7", "3", "\u212Aimi", "ollama", "opencode", "toString", "google", "Google ", "opencode-go"]), chance(0.08) ? pick(["{\"models\":null}", "{\"models\":[{}]}", "{\"models\":\"x\"}", "{\"__proto__\":{\"models\":{}}}", "[]"]) : `{"models":{${many(6, () => field(pick(oddIds), `{${[
  ...(chance(0.4) ? [field("id", pick([quoted(pick(oddIds)), "\"\"", "null", "\" \""]))] : []),
  ...["reasoning", "tool_call"].filter(() => chance(0.5)).map((f) => field(f, chance(0.85) ? pick(["true", "false", "null"]) : flagText())),
  ...(chance(0.4) ? [field("modalities", pick(["{\"input\":[]}", "{\"input\":[\"IMAGE\"]}", "{\"input\":[\"image\",\"image\"]}", "{\"input\":[\"text\",null]}", "[]", "{\"output\":5}", "\"x\""]))] : []),
  ...(chance(0.6) ? [field("cost", `{"input":${chance(0.7) ? String(int(9999) / 1000) : pick(numbers)},"output":${chance(0.7) ? "3" : pick(numbers)}}`)] : []),
  ...(chance(0.7) ? [field("limit", `{"context":${chance(0.8) ? "8000" : pick(numbers)},"output":${chance(0.8) ? "100" : pick(numbers)}}`)] : []),
  ...(chance(0.4) ? [field("reasoning_options", pick(["[{\"type\":\"effort\",\"values\":null},{\"type\":\"effort\",\"values\":[\"x\"]}]", "[{\"type\":\"effort\",\"values\":[\"\\ud800\",\"low\",[\"high\"],1e999]}]", "[{\"type\":\"Effort\",\"values\":[\"x\"]}]", "[{\"type\":\"effort\",\"values\":\"low\"}]", "{}"]))] : []),
  ...(chance(0.3) ? [field("release_date", pick(["\"\"", "\"2026\"", "5"]))] : []),
  ...(chance(0.3) ? [field("status", pick(["\"\"", "\"beta\"", "false"]))] : []),
  ...(chance(0.1) ? ["\"__proto__\":{\"id\":\"sneaky\"}"] : []),
].join(",")}}`)).join(",")}}}`)).join(",")}}`;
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
    return plain({ fetched, logs, lite: [...lite.models.values()], liteFacts: plain(lite.facts), dev: [...other.models.values()], devFacts: plain(other.facts), merged: [...merged], alone: [...alone] });
  });
}
for (const i of times(120)) await feedsCase(`feeds ${i}`, { body: litellmText(14) }, { body: devText(6) });
const small = "{\"a\":{\"max_tokens\":5}}";
const hex = (s: string): string => Buffer.from(s).toString("hex");
const LIMIT = 10 * 1024 * 1024;
const wire: Reply[] = [
  ...["10485760", "10485761", "1e9", "0xA00001", "99999999, 99999999", "Infinity", "-5", "99999999.5", "٣"].map((length) => ({ body: small, ...(length === "٣" ? {} : { length }) })),
  { hex: [hex("{\"é"), "", hex("🙂\":{\"max_tokens\":5}}")] },
  { hex: [hex("{\"") + "f09f", "9982", hex("\":{\"max_tokens\":5}}")] },
  { hex: [hex("{\"") + "f09f", hex("\":{\"max_tokens\":5}}")] },
  { hex: [hex("{\"") + "ed", "a080c0afe282ff", hex("\":{\"max_tokens\":5}}")] },
  { hex: ["ef", "bb", "bf" + hex(small)] },
  { hex: ["efbbbfefbbbf" + hex(small)] },
  { hex: ["efbb"] }, { hex: [] }, { hex: ["f0"] },
  { hex: [hex(small)], pad: LIMIT - small.length }, { hex: [hex(small)], pad: LIMIT - small.length + 1 },
  { status: 299, body: small }, { status: 304, body: null }, { status: 404, body: "" },
  ...["{\"a\":}", "<html>\n<body>Too many requests</body>", "{\"a\":\"\t\"}", "[1", "{\"a\":1}}", "nope 🙂 and then some more text to be cut", "\u0000", "{\"a\":{\"max_tokens\":5,}}", "tr", "undefined", "NaN", "\"\\u12\"", `${" ".repeat(60)}x${" ".repeat(60)}`, `[${"1,".repeat(40)}x${",1".repeat(40)}]`, "{\n\"a\": 1,\n\n b}"].map((body) => ({ body })),
  { reject: "" }, { reject: "multi\nline 🙂" },
];
for (const [i, reply] of wire.entries()) await feedsCase(`feeds wire ${i}`, reply, reply);
for (const name of [...oddProviders, "valueOf", "PROTOTYPE", " __PROTO__ ", "\u00a0constructor\n", "CONSTRUCTOR (x)", "hasOwnProperty", "Ollama_Chat ", "google (x)", "(x)", "a (", "MOONSHOTAI-CN", "fireworks_ai (Fire)"]) {
  out.case(`feed key ${JSON.stringify(name)}`, "feed-key", { name }, () => feeds.feedProviderKey(name));
}

// ── Catalog ────────────────────────────────────────────────────────────────
const seats = ["claude", "OpenAI", " groq ", "kimi", "3", "__proto__"];
const persistedTexts = [
  null,
  "\ufeff{\"source\":\"served\",\"providers\":{\"a\":{\"models\":[],\"fetchedAt\":1}}}",
  "\"served\"", "{\"source\":\"Served\",\"providers\":{\"a\":{\"models\":[],\"fetchedAt\":1}}}",
  "{\"source\":\"served\",\"providers\":{\"\\ufeffOpenAI\\u00a0\":{\"models\":[{\"id\":\"\",\"__proto__\":{\"x\":1},\"type\":null,\"2\":1,\"1\":2}],\"fetchedAt\":1e999},\"openai\":{\"models\":[{\"id\":\"later\"}],\"fetchedAt\":1.5},\"\u212Aimi\":{\"models\":[],\"fetchedAt\":-0,\"more\":1},\"10\":{\"models\":[{\"id\":\"\\ud800\"}],\"fetchedAt\":1e21},\"9\":{\"models\":[{\"id\":\"n\",\"createdAt\":1e999,\"maxOutput\":-0}],\"fetchedAt\":-7}}}",
  "{\"source\":\"served\",\"providers\":{\"__proto__\":{\"models\":[{\"id\":\"p\"}],\"fetchedAt\":3},\" __PROTO__ \":{\"models\":[{\"id\":\"q\"}],\"fetchedAt\":4},\"constructor\":{\"models\":[{\"id\":\"c\"}],\"fetchedAt\":5}}}",
  "{\"source\":\"served\",\"providers\":[null,[],{\"models\":[[],\"id\",{\"id\":{}},{\"id\":\"ok\"}],\"fetchedAt\":0}]}",
];
const watched = (inner: InstanceType<typeof store.ProviderModelCatalogStore>) => ({
  load: () => inner.load(),
  save: (snapshot: any) => {
    const write = inner.save(snapshot);
    writing.add(write);
    void write.finally(() => writing.delete(write)).catch(() => {});
    return write;
  },
});
const typed = (model: any): unknown =>
  Object.fromEntries(
    Object.entries({ id: "string", type: "string", createdAt: "number", contextWindow: "number", maxOutput: "number", status: "string" })
      .filter(([field, kind]) => typeof model?.[field] === kind)
      .map(([field]) => [field, typeof model[field] === "string" ? model[field].toWellFormed() : model[field]]),
  );
const oddNames = ["\u00a0OpenAI\ufeff", "\u212Aimi", "İ", "Claude", "claude", "2", "10", "01", "constructor", "", "__PROTO__", "groq"];
const loadedList = () => many(4, () => ({ name: pick(oddNames), models: many(3, () => (chance(0.3) ? pick(["", "🙂", "m"]) : { id: pick(["a", "b"]), ...(chance(0.5) ? { type: "" } : {}), ...(chance(0.5) ? { createdAt: pick([0, 1.5, 1e21, -1]) } : {}), ...(chance(0.3) ? { status: "x\u2028\"" } : {}) })) }));
for (const i of times(60)) {
  now = START;
  folder = join(work, `catalog-${i}`);
  const file = join(folder, "nested", "provider-model-catalog.json");
  const persisted = pick(persistedTexts);
  if (persisted !== null) { mkdirSync(join(folder, "nested"), { recursive: true }); writeFileSync(file, persisted); }
  const ttl = pick([0, -1, 500, 1e300]);
  const steps = many(10, () => pick<any>([
    { refresh: { onlyDue: true, seat: "" }, loaded: loadedList() },
    { refresh: { seat: pick(["\ufeffKIMI", "3 ", "GROQ", "none"]) }, loaded: loadedList() },
    { refresh: {}, loaded: [] },
    { begin: {}, delay: pick([30, 700]), loaded: loadedList() },
    { begin: { onlyDue: true }, delay: 90, fail: "late 🙂" },
    { advance: pick([1, 29, 503, 1009]) },
    { start: pick([100, 0, 0.5, 100.9, -3, 3e9]), delay: pick([0, 250]), loaded: loadedList() },
    { stop: true }, { listen: true }, { unlisten: true },
  ]), 3);
  // A clock that fires each millisecond is only looked at for a moment.
  if (steps.some((s) => s.start < 1 || s.start > 2147483647)) for (const s of steps) if (s.advance) s.advance = Math.min(s.advance, 7);
  await out.caseAsync(`catalog ${i}`, "catalog", { persisted, ttl, steps }, async () => {
    timers.clear();
    let next: any = { loaded: [] };
    const events: any[] = [];
    const catalog = await ProviderModelCatalog.create({
      load: async (isDue) => {
        events.push({ load: seats.map((s) => isDue(s)) });
        const step = next;
        if (step.delay) await new Promise<void>((resolve) => setTimeout(resolve, step.delay));
        if (step.fail) throw new Error(step.fail);
        return step.loaded;
      },
      now: () => Date.now(), ttlMs: ttl, persist: watched(new store.ProviderModelCatalogStore(file)),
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
      else if (step.begin) { next = step; void catalog.refresh(step.begin).then((r) => events.push({ done: r })); await settle(); }
      else if (step.advance) await advance(step.advance);
      else if (step.start !== undefined) { next = step; catalog.startAutoRefresh(step.start); }
      else if (step.stop) catalog.stopAutoRefresh();
      else if (step.listen) { const n = off.length; off.push(catalog.onRefresh(() => events.push({ told: n }))); }
      else off.shift()?.();
      results.push({ result, events: events.splice(0), state: state() });
    }
    catalog.stopAutoRefresh();
    return plain(results);
  });
}

// ── Profiles ───────────────────────────────────────────────────────────────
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
for (const i of times(40)) {
  folder = join(work, `profiles-${i}`);
  const file = join(folder, "deep", "profiles.db");
  const saves = many(4, () => many(5, () => ({ key: pick(["🙂", "a\u0000b", "K", "k", "'"]), dimension: pick(["", "d", "D"]), ema: pick([-0.5, 1e300, 5e-324, 1]), samples: pick([1e21, 0.1, 9007199254740993]), updatedAt: pick([0.5, -3, 1e15, 1e19]), ...(chance(0.7) ? { observations: pick([0.999, -0.5, 1e15 + 0.5, 1e19, 2147483648]) } : {}) })));
  await out.caseAsync(`profiles ${i}`, "profiles", { old: false, seeded: [], saves }, async () => {
    const results: unknown[] = [];
    let persist = new SqliteDynamicProfilePersistence(file);
    results.push(persist.load());
    for (const rows of saves) { persist.save(rows); results.push(persist.load()); }
    persist.close();
    persist = new SqliteDynamicProfilePersistence(file);
    results.push(persist.load());
    persist.close();
    return plain({ results, dump: dump(file, ["dynamic_behavioral_profiles"]) });
  });
}

// ── The service: refreshes that overlap, odd rows, odd sources ─────────────
const TABLES = ["model_info", "model_meta", "provider_official_snapshot", "model_facts"];
const modelNames = ["claude-sonnet-5", "claude-opus-5", "claude-gap-1", "gpt-5.4", "gpt-gap", "o3-mini", "o4-mini", "gemini-gap-pro", "deepseek-chat", "deepseek-r9", "qwen-thinking-x", "kimi-k2.6", "moonshot-v9", "mistral-large-3", "codestral-x", "pixtral-y", "llama-gap", "minimax-z", "groq-fast", "plain-model", "thing-free", "thing:FREE", "qwen3.6-plus", "opencode/gpt-5.5", "a/b/c", "42", "7", "Claude-SONNET-up", "ollama-local", "llama3.3", "MiniMax-M2.7", "claude-haiku-4-5"];
const ids = [...modelNames, "openai/gpt-5.4", "x/claude-sonnet-5", "x/", "nothing", "accounts/fireworks/models/gap", "qwen3.6-plus"];
const seatsAsked = ["claude", "anthropic", "openai", "opencode", "opencode2", "ollama", "gemini", "kimi", "together", "groq", "qwen"];
const sourceUrls = ["https://official.example/one", "https://official.example/two", "https://official.example/three"];
const SEED = "CREATE TABLE IF NOT EXISTS model_info (id TEXT PRIMARY KEY, provider TEXT NOT NULL, context_window INTEGER NOT NULL, max_output_tokens INTEGER NOT NULL, input_price_per_million REAL NOT NULL, output_price_per_million REAL NOT NULL, supports_vision INTEGER NOT NULL DEFAULT 0, supports_thinking INTEGER NOT NULL DEFAULT 0, supports_tool_calling INTEGER NOT NULL DEFAULT 0, supports_streaming INTEGER NOT NULL DEFAULT 0, last_updated INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS model_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS provider_official_snapshot (provider TEXT PRIMARY KEY, last_updated INTEGER NOT NULL, source_urls_json TEXT NOT NULL, signals_json TEXT NOT NULL, feature_tags_json TEXT NOT NULL)";
const slow = (reply: Reply): Reply => ({ ...reply, delay: pick([0, 10, 25, 60]) });
const officialReply = (): Reply => pick([{ body: `${soup(30)}\n/plan and tool calling for agents` }, { status: 500, body: "" }, { reject: "offline 🙂" }, { body: "nothing" }, { body: "x", length: "20000000" }, { hex: ["2f706c616e20", "e6999ae883bde4bd93", "ff"] }, { body: Array.from({ length: 24 }, (_, n) => `/cmd-${n}x`).join(" ") }]);
const world = (): Record<string, Reply> => ({
  [LITELLM]: slow(chance(0.3) ? pick([{ reject: "down" }, { body: "{" }, { body: "{}" }]) : { body: litellmText(8).replace("a//b", pick(modelNames)) }),
  [DEV]: slow(chance(0.3) ? pick([{ reject: "down" }, { body: "[" }]) : { body: devText(4).replace("10", pick(modelNames)) }),
  ...Object.fromEntries(sourceUrls.map((u) => [u, slow(officialReply())])),
});
const sourcesText = (): string => JSON.stringify({ providers: Object.fromEntries(many(4, () => [pick(["claude", "Gemini", "zed", "kimi", "10", "2"]), many(3, () => ({ url: pick(sourceUrls), ...(chance(0.6) ? { label: pick<any>(["L", "", 5, null, [1, "b"], { a: 1 }]) } : {}), ...(chance(0.3) ? { kind: "text" } : {}) }), 1)])) });
const seedRows = () => [
  ...many(5, () => ({ table: "model_info", values: [pick([...modelNames.slice(0, 6), "x-free", "🙂"]), pick(["ANTHROPIC", " OpenAI ", "together_ai", "", "vllm", "\u212Aimi", "Google (x)", "__proto__"]), pick([1e300, -5, 0, 1.5]), pick([0, 9007199254740991]), pick([-1, 0, 1e-9]), pick([0, 2]), pick([0, 1, -1, 1.5]), pick([0, 1]), 1, 0, pick([0, 5, -1.5])] })),
  ...many(3, () => ({ table: "provider_official_snapshot", values: [pick(["zed", "10", "Zed"]), pick([0, 100, -90_000_000]), pick(["[\"\\ud800\"]", "{\"2\":1,\"1\":2}", "5", "[1e999,-0]"]), pick(["null", "[{\"kind\":\"odd\",\"more\":[{}]}]", "\"text\"", "[1,]", ""]), pick(["[]", "{\"__proto__\":1}", "[\"🙂\",null]", "tru"])] })),
  ...(chance(0.6) ? [{ table: "model_meta", values: ["last_refresh", pick(["", " 5 ", "0x10", "Infinity", "-1", "9e99", "1,5"])] }] : []),
];
for (const i of times(30)) {
  now = START;
  routes = {};
  taken.clear();
  folder = join(work, `service-${i}`);
  mkdirSync(folder);
  const dbName = pick(["db/models.db", "db/models.db", "a b/🙂/models.db", "x/../y/models.db", "models.db "]);
  const dbPath = `${folder}/${dbName}`;
  const sources = sourcesText();
  writeFileSync(join(folder, "sources.json"), sources);
  const refreshHours = pick([undefined, undefined, 0.00005, 0, -1, 720, 0.0000001, 1]);
  const quick = refreshHours !== undefined && (refreshHours < 0.001 || refreshHours > 500);
  const every = refreshHours !== undefined && (refreshHours < 1e-6 || refreshHours > 500);
  const steps: any[] = [];
  if (chance(0.4) && dbName.startsWith("db/")) steps.push({ do: "seed", rows: seedRows() });
  for (const _ of many(7, () => 0, 2)) {
    steps.push(pick<any>([
      { do: "begin", what: "init", world: world(), ...(chance(0.5) ? { refreshOnInitialize: false } : {}) },
      { do: "begin", what: "init", world: world() },
      { do: "begin", what: "refresh", world: world() },
      { do: "begin", what: "refresh" },
      { do: "advance", ms: every ? pick([2, 6, 11]) : quick ? pick([7, 45, 133]) : pick([1, 12, 37, 100, 400, 3_700_013]) },
      { do: "advance", ms: every ? 9 : pick([20, 90]), world: world() },
      { do: "shutdown" },
      { do: "sources", text: pick([sourcesText(), "{}", "{\"providers\":{\"zed\":[{\"url\":\"https://official.example/none\"}],\"10\":[{\"url\":\"https://official.example/two\"}]}}"]) },
    ]));
  }
  // A refresh every millisecond is answered at once, or its answers fall on the next one's start.
  if (every) for (const step of steps) for (const reply of Object.values<Reply>(step.world ?? {})) reply.delay = 0;
  steps.push({ do: "advance", ms: every ? 65 : 211 }, { do: "shutdown" }, { do: "advance", ms: every ? 65 : 211 });
  await out.caseAsync(`service ${i}`, "service", { sources, refreshHours: refreshHours ?? null, blocked: false, dbName, steps }, async () => {
    timers.clear();
    const service = new intelligence.ModelIntelligenceService({ providerSourcesPath: join(folder, "sources.json"), ...(refreshHours === undefined ? {} : { refreshHours }) });
    const results: any[] = [];
    const done: any[] = [];
    const view = () => ({
      size: service.size,
      all: service.getAllModels(),
      info: ids.map((id) => service.getModelInfo(id)),
      byProvider: ["claude", "anthropic", "openai", "Kimi (Moonshot)", "opencode"].map((p) => service.getProviderModels(p).map((m) => m.id)),
      official: ["claude", "Gemini", "one", "kimi"].map((p) => { const x = service.getProviderOfficialSnapshot(p); return x && { ...x, signals: x.signals.map((s) => ({ ...s, sourceLabel: String(s.sourceLabel) })) }; }),
      health: [undefined, "", " Claude ", "gemini", "one"].map((p) => service.getCatalogHealth(p)),
      stale: service.isStale(),
      seats: seatsAsked.map((s) => ["claude-sonnet-5", "gpt-5.4", "gpt-gap", "qwen3.6-plus", "claude-haiku-4-5-20251001", "thing-free", "plain-model"].map((m) => service.getSeatPrice(s, m) ?? null)),
      rates: ["openai", "claude", "groq"].map((s) => cost.resolveCostRates(s, "gpt-gap")),
      shape: seatsAsked.slice(0, 4).map((s) => {
        const facts = shape.statedFacts(s, "gpt-gap") as any;
        return facts ? Object.fromEntries(["contextWindow", "maxOutputTokens", "supportsVision", "reasoningEfforts", "releaseDate", "structuredOutput"].map((f) => [f, facts[f]])) : null;
      }),
    });
    for (const [n, step] of steps.entries()) {
      fetched = [];
      since = mark();
      if (step.world) routes = step.world;
      if (step.do === "begin") {
        void (step.what === "init" ? service.initialize(dbPath, step.refreshOnInitialize === false ? { refreshOnInitialize: false } : {}) : service.refresh()).then((r) => done.push([n, r ?? null]));
      } else if (step.do === "advance") await advance(step.ms);
      else if (step.do === "sources") writeFileSync(join(folder, "sources.json"), step.text);
      else if (step.do === "shutdown") service.shutdown();
      else {
        mkdirSync(join(folder, "db"), { recursive: true });
        const db = new Database(dbPath);
        db.exec(SEED);
        for (const row of step.rows) {
          const values = [...row.values];
          if (row.table === "model_info") values[10] = now + values[10];
          if (row.table === "provider_official_snapshot") values[1] = now + values[1];
          if (row.table === "model_meta" && /^-\d+$/.test(values[1])) values[1] = String(now + Number(values[1]));
          db.prepare(`INSERT OR REPLACE INTO ${row.table} VALUES (${values.map(() => "?").join(", ")})`).run(...values);
        }
        db.close();
      }
      await settle();
      const logs = since();
      results.push({ result: done.splice(0), fetched: fetched.splice(0), logs, view: view() });
    }
    service.shutdown();
    const tables = existsSync(dbPath) ? dump(dbPath, TABLES) : null;
    timers.clear();
    return plain({ results, tables });
  });
}

rmSync(work, { recursive: true, force: true });
out.write();
process.exit(0);
