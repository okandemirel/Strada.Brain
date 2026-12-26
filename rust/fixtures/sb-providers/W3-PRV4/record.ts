// Records unit W3-PRV4: the manager, the preference and roster stores, the owner's limits, the
// chooser, the probe and its scheduler, `/routing info` and the second opinion, on a pinned
// clock. `rust/crates/sb-providers/tests/w3_prv4_replay.rs` runs the same cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/W3-PRV4/record.ts \
//     rust/fixtures/sb-providers/W3-PRV4/cases.json
//
// SB_SEED draws other scenarios; `heldout.json` was made with one after the port.
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogger } from "../../../../src/utils/logger.js";
import { ProviderManager } from "../../../../src/agents/providers/provider-manager.js";
import { ProviderPreferenceStore } from "../../../../src/agents/providers/provider-preferences.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { validateConfiguredModel } from "../../../../src/agents/providers/validate-configured-model.js";
import { ModelRoster, DAY_MS } from "../../../../src/agents/providers/selection/model-roster.js";
import { OwnerLimits } from "../../../../src/agents/providers/selection/owner-limits.js";
import { ModelChooser } from "../../../../src/agents/providers/selection/model-chooser.js";
import { probeModel, PROBE_SCHEMA } from "../../../../src/agents/providers/selection/model-probe.js";
import { ProbeScheduler } from "../../../../src/agents/providers/selection/probe-scheduler.js";
import { routingInfoText } from "../../../../src/agents/providers/selection/routing-info.js";
import { extractCodexAnswer, hasVerdict, deliveryReviewPrompt, renderSecondOpinion } from "../../../../src/agents/review/codex-second-opinion.js";
import { parseTierSpec, blendedPrice, isNeverAutoSelected } from "../../../../src/agents/multi/delegation/tier-resolution.js";
import { FreeSeatsFirst } from "../../../../src/agent-core/routing/free-seats-first.js";
import { recordContextCeiling, noteContextAnswered, effectiveContextWindow, configureContextCeilingStore, readContextCeilings } from "../../../../src/agents/context-ceilings.js";

/* eslint-disable @typescript-eslint/no-explicit-any */

const work = mkdtempSync(join(tmpdir(), "w3prv4-"));
createLogger("debug", join(work, "record.log"));
const out = recorder("W3-PRV4");
const seed = Number(process.env.SB_SEED ?? 20261226);
const rand = random(seed);
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));

// Far ahead, so that the port's virtual clock, which only goes forward, can reach it.
const START = 4_000_000_000_000;
let now = START;
Date.now = () => now;

/** JSON as it travels: `undefined` members gone. */
const plain = <T>(value: T): any => (value === undefined ? null : JSON.parse(JSON.stringify(value)));
const tried = <T>(call: () => T): any => {
  try { return { ok: plain(call()) }; } catch (error: any) { return { err: error.message }; }
};

/** What the originals log, taken at the logger itself. Lines of the call log are another unit's. */
const lines: any[] = [];
for (const level of ["debug", "info", "warn", "error"] as const) {
  (getLogger() as any)[level] = (message: string, meta?: unknown) => {
    if (!/^Provider (ready|call)|^Skipping provider/.test(message)) lines.push({ level, message, meta: meta === undefined ? null : plain(meta) });
  };
}
function capture(): () => any[] {
  const from = lines.length;
  return () => lines.slice(from);
}

/** A roster row with its members in one order: the order of an object held in memory is nobody's. */
const ROW = ["seat", "model", "state", "failedCheck", "reason", "responseFormat", "attempts", "failures", "firstSeenAt", "probedAt", "nextAttemptAt", "goneAt"];
function rowOf(row: any): any {
  if (row === undefined) return null;
  return plain(Object.fromEntries(ROW.filter((k) => row[k] !== undefined).map((k) => [k, row[k]])));
}

const TEXTS = ["", " ", "a", "gpt-5.2", "deepseek-chat", "openai/gpt-5.2", "claude-sonnet-5", "Kimi K2", "model-free", "x:free", "o3-mini", "gemini-2.5-pro", "a b  c", "\u{1F600} model", "embed-large", "gpt-image-2", "opencode/big-pickle", "A/B/C", ":x", "y:", "Ωmega"];
const SEATS = ["claude", "anthropic", "openai", "deepseek", "groq", "mistral", "ollama", "opencode", "opencode2", "kimi", "nobody"];

// ── Pure parts ─────────────────────────────────────────────────────────────
for (let i = 0; i < 60; i += 1) {
  const spec = chance(0.5) ? `${pick(SEATS)}:${pick(TEXTS)}` : pick([...TEXTS, ...SEATS, " openai : gpt-5.2 ", "openai:", ":", "a:b:c"]);
  const model = pick(TEXTS);
  const price = { inputPricePerMillion: pick([undefined, 0, 1.25, 300, NaN]), outputPricePerMillion: pick([undefined, 0, 10, 2.5]) };
  out.case(`tier ${i}`, "tier", { spec, model, price }, () => ({ spec: plain(parseTierSpec(spec)), never: isNeverAutoSelected(model), blended: String(blendedPrice(price as any)) }));
}
for (let i = 0; i < 60; i += 1) {
  const provider = pick(SEATS);
  const model = pick([...TEXTS, "gpt-5", "GPT-5.2"]);
  const known = many(5, () => pick([...TEXTS, "openai/gpt-5.2", "gpt-5.2-mini", "claude-sonnet-4"]));
  out.case(`validate ${i}`, "validate", { provider, model, known }, () => plain(validateConfiguredModel(provider, model, known)));
}
const splitter = new FreeSeatsFirst("replay");
for (let i = 0; i < 60; i += 1) {
  const seat = () => ({ name: pick(SEATS), model: pick([undefined, "gpt-5.2", "big-pickle-free", "x:free", "kimi-for-coding", ""]) });
  const configured = many(4, seat);
  const live = configured.filter(() => chance(0.6));
  const done = capture();
  out.case(`split ${i}`, "split", { configured, live }, () => {
    const split = splitter.split(configured, live, (s) => s);
    const at = (s: any) => live.indexOf(s);
    return { chosen: split.chosen.map(at), held: split.held.map(at), note: split.note, logs: done() };
  });
}

// ── Context ceilings: one story on one file ────────────────────────────────
{
  const file = join(work, "ceilings.json");
  configureContextCeilingStore(file);
  for (let i = 0; i < 80; i += 1) {
    const provider = pick(["openai", "OpenAI", "claude", "deepseek"]);
    const model = pick([undefined, "gpt-5.2", "a", ""]);
    const declared = pick([undefined, 200_000, 128_000, 0, -5, NaN]);
    const observed = pick([1000, 64_000, 150_000, 500, 0, -1, NaN, 9999.7, 1e9]);
    const step = pick(["record", "record", "answered", "window"]);
    now += pick([1, 3_600_000, 86_400_000]);
    const done = capture();
    out.case(`ceiling ${i}`, "ceiling", { step, provider, model, declared, observed, now }, () => {
      let result: any = null;
      if (step === "record") result = plain(recordContextCeiling(provider, observed, now, { model, declaredWindow: declared }));
      else if (step === "answered") noteContextAnswered(provider, observed, { model, declaredWindow: declared });
      else result = plain(effectiveContextWindow(provider, declared ?? Number.NaN, { model }));
      let stored = "";
      try { stored = readFileSync(file, "utf8"); } catch { /* not written yet */ }
      return { result, stored, read: plain(readContextCeilings(file)), logs: done() };
    });
  }
  now = START;
}

// ── The preference database, written here and replayed by the port ─────────
async function preferences(): Promise<void> {
  const path = join(work, "prefs", "provider-preferences.db");
  const store = new ProviderPreferenceStore(path);
  store.initialize();
  const chats = ["a", "b", "c", "__strada_global_default__", "d ", ""];
  const steps: any[] = [];
  for (let i = 0; i < 60; i += 1) {
    now += int(3) * 1000;
    const chat = pick(chats);
    const op = pick(["set", "set", "get", "recent", "delete", "claim"]);
    const args = { op, chat, provider: pick(SEATS), model: pick([undefined, null, "gpt-5.2", "", "m \u{1F600}"]), mode: pick([undefined, "strada-preference-bias", "strada-hard-pin"]), now };
    let result: any;
    if (op === "set") result = tried(() => store.set(chat, args.provider, args.model as any, args.mode as any));
    else if (op === "get") result = tried(() => store.get(chat));
    else if (op === "recent") result = tried(() => store.getMostRecent(chat));
    else if (op === "delete") result = tried(() => store.delete(chat));
    else result = tried(() => store.claimOnce(chat || "mark"));
    steps.push({ ...args, result });
  }
  store.close();
  out.case("preferences story", "preferences", { steps: plain(steps) }, () => ({
    closed: [tried(() => store.get("a")), tried(() => store.set("a", "x")), tried(() => store.claimOnce("m")), tried(() => store.delete("a"))],
  }));
  out.case("preferences database", "preferences-db", { db: readFileSync(path).toString("base64") }, () => {
    const again = new ProviderPreferenceStore(path);
    again.initialize();
    const seen = { rows: chats.map((chat) => plain(again.get(chat))), recent: plain(again.getMostRecent("a")) };
    again.close();
    return seen;
  });
}

// ── The roster database ────────────────────────────────────────────────────
function roster(): void {
  const path = join(work, "roster", "model-roster.db");
  const store = new ModelRoster(path);
  const seats = ["openai", "opencode", "claude", "chain(a>b)"];
  const models = ["gpt-5.2", "opencode/big-pickle", "big-pickle", "claude-sonnet-5", "anthropic/claude-sonnet-5", "z"];
  const done = capture();
  const steps: any[] = [];
  now = START;
  for (let i = 0; i < 90; i += 1) {
    now += pick([0, 1, 3_600_000, DAY_MS, 10 * DAY_MS]);
    const seat = pick(seats);
    const model = pick(models);
    const op = pick(["sync", "start", "record", "record", "release", "format", "verdict", "drop", "verdicts", "bench", "strike", "clear", "get"]);
    const args: any = { op, seat, model, now };
    let result: any = null;
    if (op === "sync") { args.models = many(4, () => pick(models)); result = tried(() => store.sync(seat, args.models, now)); }
    else if (op === "start") result = tried(() => store.startAttempt(seat, model, now));
    else if (op === "record") {
      args.verdict = pick([
        { state: "passed", responseFormat: pick([undefined, true, false]) },
        { state: "rejected", failedCheck: pick(["answers", "tool", "structured", "csharp"]), reason: "no \u{1F600}", responseFormat: pick([undefined, false]) },
        { state: "unmeasured", reason: "quota" },
      ]);
      result = tried(() => store.record(seat, model, args.verdict, now));
    } else if (op === "release") result = tried(() => store.release(seat, model));
    else if (op === "format") { args.on = chance(0.5); result = tried(() => store.setResponseFormat(seat, model, args.on)); }
    else if (op === "verdict") {
      args.row = { seat, model, kind: pick(["implementation", "planning"]), run: pick(["r1", "r2", "r3"]), success: chance(0.6), at: now - int(3) };
      args.keep = now - pick([DAY_MS, 100 * DAY_MS]);
      result = tried(() => store.recordVerdict(args.row, args.keep));
    } else if (op === "drop") { args.row = { seat, model, kind: pick(["implementation", "planning"]), run: pick(["r1", "r2"]) }; result = tried(() => store.dropVerdict(args.row)); }
    else if (op === "verdicts") { args.one = chance(0.5); args.since = now - 30 * DAY_MS; result = tried(() => store.verdicts(args.since, args.one ? seat : undefined, args.one ? model : undefined)); }
    else if (op === "bench") { args.ms = pick([1000, DAY_MS]); result = tried(() => store.bench(seat, model, args.ms, "why", now)); }
    else if (op === "strike") result = tried(() => store.strike(seat, model, "silent", now));
    else if (op === "clear") result = tried(() => store.clearStrikes(seat, model));
    else result = tried(() => ({ row: rowOf(store.get(seat, model)), until: store.benchedUntil(seat, model, now) ?? null, attempts: store.attemptsSince(now - DAY_MS) }));
    steps.push({ ...args, result });
  }
  out.case("roster story", "roster", { steps: plain(steps) }, () => ({ list: store.list().map(rowOf), logs: done() }));
  store.close();
  out.case("roster database", "roster-db", { db: readFileSync(path).toString("base64"), now }, () => {
    const again = new ModelRoster(path);
    const seen = { list: plain(again.list()), verdicts: plain(again.verdicts(0)), attempts: again.attemptsSince(0), benched: seats.flatMap((s) => models.map((m) => again.benchedUntil(s, m, now) ?? null)) };
    again.close();
    return seen;
  });
}

// ── The owner's limits ─────────────────────────────────────────────────────
const MODELS = ["gpt-5.2", "gpt-5.2-mini", "claude-sonnet-5", "deepseek-chat", "big-pickle-free", "opencode/big-pickle-free", "text-embedding-3", "kimi-k2", "o3", "gpt-image-2", "cheap-1", "dear-1"];
const priceTable = (): Array<[string, { input: number; output: number } | null]> => MODELS.map((m) => [m, chance(0.2) ? null : { input: pick([0, 0.5, 2, 20]), output: pick([0, 1, 8, 80]) }]);
const settingsOf = () => ({
  mode: pick(["auto", "off"]),
  exclude: many(2, () => pick(["*mini", "openai:*", "claude-*", "opencode/*", "*.2", "anthropic:claude-sonnet-5"])),
  pins: chance(0.25) ? [{ seat: pick(["openai", "claude", "anthropic"]), model: pick(MODELS) }] : [],
  priceCeiling: pick([undefined, undefined, 0, 5, 50]),
  probesPerDay: pick([0, 1, 3, 20]),
});
for (let i = 0; i < 25; i += 1) {
  const settings = settingsOf();
  const seats = [{ seat: "openai", configuredModel: pick(MODELS) }, { seat: "claude", configuredModel: "claude-sonnet-5" }, { seat: "opencode", configuredModel: pick(MODELS) }].slice(0, 1 + int(3));
  const specs = many(3, () => pick(["openai:dear-1", "claude:o3", "anthropic:claude-sonnet-5", "nobody:x", "junk", "opencode:big-pickle-free"]));
  const prices = priceTable();
  const table = new Map(prices);
  const limits = new OwnerLimits({ settings: settings as any, seats: { list: () => seats }, configuredSpecs: specs, price: (_s, m) => table.get(m) ?? undefined });
  const asks = many(8, () => ({ seat: pick(["openai", "claude", "opencode"]), id: pick(MODELS), type: pick([undefined, "chat", "embedding", "image_generation"]) }), 3);
  out.case(`limits ${i}`, "limits", { settings, seats, specs, prices, asks }, () => ({
    models: limits.configuredModels(),
    configured: [...limits.configured()].map(([s, m]) => [s, [...m]]),
    ceiling: limits.ceiling(),
    refusals: asks.map((a) => limits.refusal(a.seat, a, table.get(a.id) ?? undefined, limits.ceiling().value) ?? null),
    pinned: seats.map((s) => limits.pinnedModels(s.seat)),
  }));
}

// ── The chooser ────────────────────────────────────────────────────────────
for (let i = 0; i < 120; i += 1) {
  const drawn = settingsOf();
  const settings = chance(0.7) ? { ...drawn, pins: [], exclude: drawn.exclude.slice(0, 1), priceCeiling: 100 } : drawn;
  const seats = [{ seat: "openai", configuredModel: "gpt-5.2" }, { seat: "claude", configuredModel: "claude-sonnet-5" }, { seat: "opencode", configuredModel: "big-pickle-free" }].slice(0, 1 + int(3));
  const served = seats.map(({ seat, configuredModel }) => [seat, [...new Set([...(chance(0.85) ? [configuredModel] : []), ...many(4, () => pick(MODELS))])].map((id) => ({ id }))] as const);
  const prices = priceTable();
  const table = new Map(prices);
  const price = (_s: string, m: string) => table.get(m) ?? undefined;
  const rows = served.flatMap(([seat, list]) => list.filter(() => chance(0.7)).map(({ id }) => ({ seat, model: id, state: pick(["passed", "passed", "passed", "passed", "rejected", "found", "unmeasured"]), attempts: 1, failures: 0, firstSeenAt: START })));
  const benched = rows.filter(() => chance(0.1)).map((r) => `${r.seat}:${r.model}`);
  const verdict = () => ({ n: pick([0, 3, 9, 20, 30]), successes: 1, score: pick([0.1, 0.45, 0.55, 0.8, 0.95]), label: pick(["unproven", "weak", "weak", "good", "good", "strong", "strong", "strong"]) });
  const records = served.flatMap(([seat, list]) => list.filter(() => chance(0.5)).map(({ id }) => ({ seat, model: id, kinds: { implementation: verdict(), ...(chance(0.5) ? { planning: verdict() } : {}) }, pooled: verdict() })));
  const facts = MODELS.filter(() => chance(0.3)).map((m) => [m, { contextWindow: pick([8000, 200000]), supportsVision: chance(0.5), releaseDate: pick([undefined, "2026-01-01", "2025-06-01"]) }] as const);
  const down = seats.filter(() => chance(0.15)).map((s) => s.seat);
  const weights = { capabilityWeight: pick([0.7, 1, 0]), costWeight: pick([0.3, 0, 1]) };
  const factTable = new Map(facts);
  const chooser = new ModelChooser({
    limits: new OwnerLimits({ settings: settings as any, seats: { list: () => seats }, configuredSpecs: [], price }),
    seats: { list: () => seats },
    served: (seat) => served.find(([s]) => s === seat)?.[1] ?? [],
    roster: {
      get: (seat: string, model: string) => rows.find((r) => r.seat === seat && r.model === model) as any,
      list: () => rows as any,
      benchedUntil: (seat: string, model: string) => (benched.includes(`${seat}:${model}`) ? START + 1 : undefined),
    },
    records: () => records as any,
    price,
    facts: (_s, m) => factTable.get(m),
    available: (seat) => !down.includes(seat),
    weights: () => weights as any,
    now: () => START,
  });
  const asks = many(6, () => ({
    op: pick(["choose", "choose", "choose", "trial", "stands", "standing"]),
    kind: pick(["implementation", "planning"]),
    role: pick(["worker", "worker", "unmeasured"]),
    baseline: { seat: seats[0]!.seat, model: chance(0.8) ? seats[0]!.configuredModel : pick(MODELS) },
    failed: chance(0.2) ? [`${seats[0]!.seat}\u0000${pick(MODELS)}`] : [],
    refuses: chance(0.15) ? pick(MODELS) : null,
    tier: pick([undefined, undefined, "cheap", "premium", "local", "standard"]),
    vision: chance(0.15),
  }), 2);
  const done = capture();
  out.case(`chooser ${i}`, "chooser", { settings, seats, served, prices, rows, benched, records, facts, down, weights, asks: plain(asks) }, () => ({
    answers: asks.map((a) => {
      const request: any = { kind: a.kind, role: a.role, baseline: a.baseline, failed: new Set(a.failed), tier: a.tier, vision: a.vision || undefined, ...(a.refuses ? { allows: (c: any) => c.model !== a.refuses } : {}) };
      if (a.op === "choose") return plain(chooser.choose(request)) ?? null;
      if (a.op === "trial") return plain(chooser.trial(request)) ?? null;
      if (a.op === "stands") return chooser.stands(chooser.choose(request), a.baseline);
      return plain(chooser.standing(request, a.baseline));
    }),
    logs: done(),
  }));
}

// ── The probe: what is asked, in what order, and what is concluded ─────────
const GOOD_CODE = "```csharp\npublic static class LanternTally { public static int CountLit(int[] a) { var n = 0; foreach (var x in a) if (x > 0) n++; return n; } }\n```";
const summaryText = () => {
  const props = (PROBE_SCHEMA.schema as any).properties;
  const make = (s: any): any => s.type === "object" ? Object.fromEntries(Object.entries(s.properties).map(([k, v]) => [k, make(v)])) : s.type === "array" ? [make(s.items)] : s.type === "integer" || s.type === "number" ? 12 : s.type === "boolean" ? true : s.enum ? s.enum[0] : "north";
  return JSON.stringify(make({ type: "object", properties: props }));
};
const TOOL_INPUT = { bed: "north", plants: 12, temperature: 21.5, watered: true, soil: "damp", tags: ["herbs"], readings: [{ sensor: "s1", values: [1.5, 2], sample: 3 }], observer: { name: "Ada", shift: 2 } };
type Step = { kind: "reply"; text: string; stop: string; calls: any[] } | { kind: "error"; message: string };
const reply = (text: string, calls: any[] = [], stop = "end_turn"): Step => ({ kind: "reply", text, stop, calls });
function script(): Step[] {
  const usual = [
    reply("<think>x</think> ready"),
    reply("", [{ id: "t1", name: "record_greenhouse_reading", input: TOOL_INPUT }], "tool_use"),
    reply("Recorded."),
    reply(summaryText()),
    reply(GOOD_CODE),
  ];
  const steps = usual.slice();
  for (let i = 0; i < steps.length; i += 1) {
    if (!chance(0.15)) continue;
    steps[i] = pick<Step>([
      reply(""),
      reply("half", [], "max_tokens"),
      reply("no tool"),
      reply("```json\n" + summaryText() + "\n```"),
      reply("class Nothing {}"),
      reply("", [{ id: "t2", name: "record_greenhouse_reading", input: { bed: 3 } }], "tool_use"),
      { kind: "error", message: pick(["429 rate limit exceeded", "404 model not found", "400 Bad Request: response_format is not supported", "500 upstream", "The operation was aborted due to timeout", "insufficient balance (400)", "model `x` is not supported"]) },
    ]);
    if (steps[i]!.kind === "reply" && (steps[i] as any).stop === "max_tokens" && chance(0.5)) steps.splice(i, 0, steps[i]!);
  }
  return steps;
}
const asked = (messages: any[], tools: any[], options: any) => ({ messages: messages.length, last: messages.at(-1)?.role, tools: tools.map((t) => t.name), maxTokens: options.maxTokens, schema: options.responseSchema !== undefined });
function scripted(steps: Step[], seen: any[]): any {
  let at = 0;
  return {
    name: "fake",
    capabilities: { maxTokens: 4096, streaming: false, toolCalling: true, vision: false, systemPrompt: true },
    async chat(_system: string, messages: any[], tools: any[], options: any) {
      seen.push(asked(messages, tools, options));
      const step = steps[at++] ?? reply("");
      if (step.kind === "error") throw new Error(step.message);
      return { text: step.text, toolCalls: step.calls, stopReason: step.stop, usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };
    },
  };
}
async function probes(): Promise<void> {
  for (let i = 0; i < 60; i += 1) {
    const steps = script();
    const sendsSchema = chance(0.7);
    const allowed = pick([99, 99, 99, 0, 2, 4]);
    const seen: any[] = [];
    let asks = 0;
    await out.caseAsync(`probe ${i}`, "probe", { steps, sendsSchema, allowed }, async () => {
      const outcome = await probeModel({ seat: "openai", model: "cheap-1", provider: scripted(steps, seen), sendsSchema, mayCall: () => asks++ < allowed, timeoutMs: 1_000_000 });
      return { outcome: plain(outcome), seen };
    });
  }
}

// ── The scheduler: a day of probing ────────────────────────────────────────
async function scheduler(): Promise<void> {
  for (let i = 0; i < 25; i += 1) {
    now = START;
    const settings = { ...settingsOf(), priceCeiling: 50, probesPerDay: pick([1, 3, 5]) };
    const seats = [{ seat: "openai", configuredModel: "gpt-5.2" }, { seat: "claude", configuredModel: "claude-sonnet-5" }];
    const served = seats.map(({ seat, configuredModel }) => [seat, [...new Set([configuredModel, ...many(4, () => pick(MODELS))])].map((id) => ({ id, ...(chance(0.3) ? { createdAt: START - int(1000) } : {}) }))] as const);
    const prices = priceTable();
    const table = new Map(prices);
    const released = MODELS.filter(() => chance(0.4)).map((m) => [m, pick(["2026-01-01", "2025-06-01", "junk"])] as const);
    const dates = new Map(released);
    const budget = pick(["yes", "yes", "yes", "yes", "no", "none"]);
    const scripts = new Map(MODELS.map((m) => [m, script()]));
    const seen: any[] = [];
    const roster = new ModelRoster(":memory:");
    const done = capture();
    const probe = new ProbeScheduler({
      catalog: { getProviderModels: (seat: string) => (served.find(([s]) => s === seat)?.[1] ?? []) as any, onRefresh: () => () => {} },
      roster,
      settings: settings as any,
      seats: { list: () => seats, sendsSchema: () => true, create: (seat: string, model: string) => { seen.push({ create: `${seat}:${model}` }); return scripted(scripts.get(model)!, seen); } },
      configuredSpecs: [],
      price: (_s, m) => table.get(m) ?? undefined,
      releaseDate: (_s, m) => dates.get(m),
      ...(budget === "none" ? {} : { budget: { canSpend: (estimate: number, source: string) => { seen.push({ estimate: String(estimate), source }); return budget === "yes"; } } }),
      now: () => now,
    });
    await out.caseAsync(`scheduler ${i}`, "scheduler", { settings, seats, served, prices, released, budget, scripts: [...scripts] }, async () => {
      const views: any[] = [];
      for (const later of [0, 1000, 2 * DAY_MS]) {
        now += later;
        await probe.runOnce();
        views.push(plain(probe.view()));
      }
      return { seen, views, rows: roster.list().map(rowOf), logs: done() };
    });
    roster.close();
  }
  now = START;
}

// ── /routing info ──────────────────────────────────────────────────────────
function routing(): void {
  for (let i = 0; i < 40; i += 1) {
    const provider = () => pick(SEATS);
    const model = () => pick([undefined, "", "gpt-5.2", "m\u{1F600}"]);
    const phase = () => pick(["planning", "executing"]);
    const role = () => pick(["planner", "executor"]);
    const decisions = many(3, () => ({ provider: provider(), model: model(), identityKey: pick([undefined, "u1", "u2"]), task: { type: pick(["planning", "code-generation"]), complexity: "simple", criticality: "low" }, reason: "why \u{1F600}", timestamp: 1, ...(chance(0.5) ? { catalogSignal: { freshnessScore: pick([0, 0.005, 1.005, 0.35]), alignmentScore: pick([0.5, 2.675]), stale: chance(0.5), degraded: false } } : {}) }));
    const executionTraces = many(2, () => ({ provider: provider(), model: model(), phase: phase(), role: role(), source: "tool-turn-affinity", reason: "r", task: { type: "planning", complexity: "simple", criticality: "low" }, timestamp: 1 }));
    const phaseOutcomes = many(2, () => ({ provider: provider(), model: model(), phase: phase(), role: role(), source: "tool-turn-affinity", status: "approved", reason: "ok", task: { type: "planning", complexity: "simple", criticality: "low" }, timestamp: 1 }));
    const num = () => pick([0, 1, 2.5, 0.125, 1234.5, -0.5]);
    const phaseScores = many(2, () => ({ provider: provider(), phase: phase(), role: role(), score: num(), sampleSize: num(), verifierCleanRate: num(), rollbackRate: num(), avgRetryCount: num(), avgTokenCost: num(), repeatedFailureCount: int(3), approvedCount: int(3), continuedCount: int(3), replannedCount: int(3), failedCount: int(3), latestTimestamp: 1 }));
    const artifacts: any[] = [];
    const candidates = many(6, () => ({ seat: "openai", model: "m", state: pick(["configured", "found", "passed", "rejected", "unmeasured", "gone"]), price: "unknown", ...(chance(0.3) ? { benchedUntil: 5 } : {}) }));
    const roster = chance(0.5) ? { mode: pick(["auto", "off"]), priceCeiling: pick([0, 1.5, 1e21, 0.0000001]), ceilingFrom: pick(["MODEL_PRICE_CEILING", "configured models"]), probesPerDay: 1, probesLastDay: 0, pins: many(2, () => "openai:m"), seats: [], candidates } : undefined;
    const active = pick([undefined, { providerName: provider(), model: model(), selectionMode: pick(["strada-hard-pin", "strada-preference-bias"]) }, { selectionMode: "strada-hard-pin" }]);
    const available = chance(0.7) ? many(3, () => ({ name: provider(), defaultModel: model() })) : null;
    const input = { identityKey: "u1", active: active ?? null, available, decisions, executionTraces, phaseOutcomes, phaseScores, roster: roster ?? null };
    out.case(`routing ${i}`, "routing", plain(input), () =>
      routingInfoText({ identityKey: "u1", seats: { getActiveInfo: () => active, ...(available ? { listAvailable: () => available } : {}) }, decisions: decisions as any, executionTraces: executionTraces as any, phaseOutcomes: phaseOutcomes as any, phaseScores: phaseScores as any, artifacts, roster: roster as any }) ?? null);
  }
}

// ── The second opinion's text ──────────────────────────────────────────────
function codex(): void {
  const line = () => pick(["", "  ", "tokens used", "Tokens Used: 5", "12,345", "VERDICT: DELIVERABLE", " VERDICT:NOT DELIVERABLE.", "VERDICT: DELIVERABLES", "say VERDICT: DELIVERABLE", "1.5", "text \u{1F600}", "\u00a0", "tokensused"]);
  for (let i = 0; i < 60; i += 1) {
    const stdout = many(8, line).join(pick(["\n", "\r\n"]));
    out.case(`answer ${i}`, "answer", { stdout }, () => ({ answer: extractCodexAnswer(stdout), verdict: hasVerdict(stdout) }));
  }
  const word = () => pick(["a", "\"q\"", "b\\\\\"c", "Ω", "界", "\u{1F600}", " ", "\n", "x".repeat(1 + int(50))]);
  const text = (max: number) => many(max, word, 0).join("");
  for (let i = 0; i < 40; i += 1) {
    const huge = i % 12 === 0;
    const params = {
      gddPath: chance(0.4) ? "Docs/GDD.md" : undefined,
      gddText: chance(0.6) ? (huge ? "界\u{1F600}\"".repeat(4100 + int(10)) : text(6)) : undefined,
      measurements: many(3, () => text(5)),
      ladder: many(3, () => text(5)),
      rows: chance(0.8) ? many(huge ? 300 : 6, (n) => ({ rid: `R${n}`, label: pick([undefined, "", "L"]), where: text(huge ? 30 : 8), text: text(huge ? 40 : 12), test: pick([undefined, "T.a", ""]) })) : undefined,
      checks: chance(0.6) ? many(4, (n) => ({ path: `Assets/StradaAcceptance/c${n}.cs`, source: huge ? "y\"".repeat(int(12_000)) : text(8) })) : undefined,
      platform: pick(["win32", "linux", "darwin"]) as NodeJS.Platform,
    };
    out.case(`prompt ${i}`, "prompt", plain(params), () => deliveryReviewPrompt(params));
  }
  for (let i = 0; i < 30; i += 1) {
    const items = () => many(pick([0, 3, 12]), () => text(pick([3, 40])));
    const opinion = chance(0.1) ? undefined : {
      ok: chance(0.6), model: "gpt-6-astra", text: many(5, line).join("\n"), ms: pick([0, 1499, 1500, 90_500]),
      ...(chance(0.5) ? { error: text(4) } : {}),
      ...(chance(0.5) ? { gate: { reopened: items(), added: items(), disclosed: items(), mode: pick([undefined, "shadow", "on"]) } } : {}),
    };
    out.case(`render ${i}`, "render", plain({ opinion: opinion ?? null }), () => renderSecondOpinion(opinion as any));
  }
}

// ── The manager ────────────────────────────────────────────────────────────
const KEY = ["sk", "replay000000000000000000"].join("-");
async function manager(): Promise<void> {
  for (let i = 0; i < 16; i += 1) {
    ProviderHealthRegistry.resetInstance();
    now = START;
    const names = ["claude", "openai", "deepseek", "groq", "mistral", "kimi"];
    const keyed = names.filter(() => chance(0.55));
    const order = many(3, () => pick([...names, "anthropic", "OpenAI", " groq ", "ollama", ""]));
    const overrides = chance(0.5) ? { [pick(names)]: pick(["own-model", ""]) } : undefined;
    const strict = chance(0.4);
    const ollama = chance(0.3);
    const dir = join(work, `manager-${i}`);
    const credentials = Object.fromEntries(keyed.map((n) => [n, { apiKey: KEY }]));
    const official = names.filter(() => chance(0.3)).map((n) => [n, { provider: n, lastUpdated: START - pick([0, 3_600_000, 9e8]), sourceUrls: ["https://docs.invalid/x"], signals: [{ kind: "model", value: pick(["gpt-5.2", "official-1"]), title: "t", url: "https://docs.invalid/x", sourceLabel: "Docs", tags: ["a"] }], featureTags: many(3, () => pick(["tool calling", "Reasoning", "multimodal", "streaming", "other_tag"])) }] as const);
    const health = names.filter(() => chance(0.2)).map((n) => [n, { refreshIntervalMs: pick([1000, 86_400_000]), stale: chance(0.5), ...(chance(0.5) ? { snapshotAgeMs: pick([0, 5_000_000]) } : {}) }] as const);
    const listed = names.filter(() => chance(0.4)).map((n) => [n, many(2, () => pick(["gpt-5.2", `${n}/own-model`, "picked", "official-1"]), 1)] as const);
    const failing = names.filter(() => chance(0.15));
    for (const n of failing) ProviderHealthRegistry.getInstance().recordFailure(n, "503 down");
    let done = capture();
    const built = new ProviderManager({ name: "chain(default)", capabilities: {}, chat: async () => { throw new Error("unused"); } } as any, credentials, overrides, dir, order, undefined, undefined, undefined, strict);
    built.setOllamaVerified(ollama);
    const offic = new Map(official);
    const healths = new Map(health);
    const lists = new Map(listed);
    built.setModelCatalog({
      getProviderModels: (p: string) => (lists.get(p) ?? []).map((id) => ({ id })),
      getProviderOfficialSnapshot: (p: string) => offic.get(p) as any,
      getCatalogHealth: (p: string) => healths.get(p),
      isStale: (p: string) => !lists.has(p),
      getFetchedAt: (p: string) => (lists.has(p) ? START - 5 : undefined),
    });
    const chats = ["c1", "c2", "", "__strada_global_default__"];
    const who = () => pick([...names, "anthropic", "ollama", "Claude", "nobody"]);
    const what = () => pick([undefined, "gpt-5.2", "picked", "own-model", ""]);
    const steps: any[] = [];
    for (let j = 0; j < 30; j += 1) {
      now += int(1000);
      const op = pick(["set", "set", "clear", "provider", "active", "available", "candidates", "routable", "snapshot", "metadata", "byName", "primary", "ordered", "picked", "allows", "isAvailable", "vision", "describe", "freshness", "capabilities"]);
      const args: any = { op, chat: pick(chats), name: who(), model: what(), mode: pick([undefined, "strada-hard-pin"]), order: many(3, who), now };
      const nameOf = (p: any) => (p ? p.name : null);
      let run: () => any;
      if (op === "set") run = () => built.setPreference(args.chat, args.name, args.model, args.mode);
      else if (op === "clear") run = () => built.clearPreference(args.chat);
      else if (op === "provider") run = () => nameOf(built.getProvider(args.chat));
      else if (op === "active") run = () => built.getActiveInfo(args.chat);
      else if (op === "available") run = () => built.listAvailable();
      else if (op === "candidates") run = () => built.listExecutionCandidates(args.chat);
      else if (op === "routable") run = () => built.listRoutable().map((e) => e.name);
      else if (op === "snapshot") run = () => built.getCatalogSnapshot(args.chat);
      else if (op === "metadata") run = () => built.getRoutingMetadata(args.name, args.model, args.chat);
      else if (op === "byName") run = () => nameOf(built.getProviderByName(args.name, args.model));
      else if (op === "primary") run = () => nameOf(built.getPrimaryProviderByName(args.name, args.model));
      else if (op === "ordered") run = () => nameOf(built.buildResilientProviderWithOrder(args.order, args.model));
      else if (op === "picked") run = () => nameOf(built.buildPickedProvider({ seat: args.name, model: args.model ?? "picked", newcomer: true, accountListedModel: true, why: "w" }, { seat: args.order[0] ?? "openai", model: "base" }, chance(0.5) ? args.order : undefined));
      else if (op === "allows") run = () => built.allowsProvider(args.name);
      else if (op === "isAvailable") run = () => built.isAvailable(args.name);
      else if (op === "vision") run = () => { const v = built.getVisionProvider(); return v ? [v.provider.name, v.name, v.model] : null; };
      else if (op === "describe") run = () => built.describeAvailable();
      else if (op === "freshness") run = () => built.getModelCatalogFreshness(args.name) ?? null;
      else run = () => built.getProviderCapabilities(args.name, args.model) ?? null;
      // `picked` draws whether an order is passed: kept with the step.
      if (op === "picked") {
        const passed = chance(0.5);
        args.passed = passed;
        run = () => nameOf(built.buildPickedProvider({ seat: args.name, model: args.model ?? "picked", newcomer: true, accountListedModel: true, why: "w" }, { seat: args.order[0] ?? "openai", model: "base" }, passed ? args.order : undefined));
      }
      done = capture();
      const result = tried(run);
      steps.push({ ...args, result, logs: done() });
    }
    out.case(`manager ${i}`, "manager", plain({ keyed, order, overrides: overrides ?? null, strict, ollama, official, health, listed, failing, steps }), () => null);
    built.shutdown();
  }
}

await preferences();
roster();
await probes();
await scheduler();
routing();
codex();
await manager();
out.write();
