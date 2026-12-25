// Records unit W3-PRV3: the failover chain and the health registry on a clock that only moves
// when told to, and the pure parts beside them. `rust/crates/sb-providers/tests/w3_prv3_replay.rs`
// runs the same cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/W3-PRV3/record.ts \
//     rust/fixtures/sb-providers/W3-PRV3/cases.json
//
// SB_SEED draws other scenarios; `heldout.json` was made with one after the port.
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { FallbackChainProvider, describeCoolingChain } from "../../../../src/agents/providers/fallback-chain.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { QuotaExhaustedError } from "../../../../src/common/fetch-with-retry.js";
import * as failure from "../../../../src/agents/providers/selection/chain-model-failure.js";
import * as identity from "../../../../src/agents/providers/provider-identity.js";
import { getBaselineProfile, WORKLOAD_TYPES } from "../../../../src/agents/providers/provider-behavioral-profiles.js";
import { DynamicBehavioralProfileStore } from "../../../../src/agents/providers/dynamic-behavioral-profiles.js";
import { TrialCounter, stillOnTrial, byTrialOrder } from "../../../../src/agents/providers/selection/trial-policy.js";
import { feedProviderForSeat, recordSeatEndpoint, seatPrice } from "../../../../src/agents/providers/selection/seat-price.js";
import { installModelPins, pinFor } from "../../../../src/agents/providers/selection/model-pins.js";
import { ConversationHolds } from "../../../../src/agents/providers/selection/conversation-hold.js";

/* eslint-disable @typescript-eslint/no-explicit-any */

const work = mkdtempSync(join(tmpdir(), "w3prv3-"));
createLogger("debug", join(work, "record.log"));
const out = recorder("W3-PRV3");
const seed = Number(process.env.SB_SEED ?? 20261225);
const rand = random(seed);
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));

// ── A clock that moves only to the next timer ──────────────────────────────
const START = 1_800_000_000_000;
let now = START;
let nextId = 0;
const timers = new Map<number, { at: number; id: number; run: () => void }>();
const realImmediate = setImmediate;
Date.now = () => now;
(globalThis as any).setTimeout = (fn: (...a: unknown[]) => void, ms?: number, ...args: unknown[]) => {
  const delay = ms !== undefined && ms >= 1 && ms <= 2147483647 ? Math.trunc(ms) : 1;
  const id = ++nextId;
  timers.set(id, { at: now + delay, id, run: () => fn(...args) });
  return { id, unref() { return this; }, ref() { return this; } };
};
(globalThis as any).clearTimeout = (handle: { id?: number } | undefined) => { if (handle?.id !== undefined) timers.delete(handle.id); };
AbortSignal.timeout = (ms: number): AbortSignal => {
  const controller = new AbortController();
  setTimeout(() => controller.abort(new DOMException("The operation was aborted due to timeout", "TimeoutError")), ms);
  return controller.signal;
};

/** Runs until `work` settles, firing timers in their order. `stuck` when nothing can move it. */
async function drive<T>(promise: Promise<T>): Promise<{ ok: T } | { err: unknown } | { stuck: true }> {
  let done: { ok: T } | { err: unknown } | undefined;
  promise.then((ok) => { done = { ok }; }, (err) => { done = { err }; });
  for (;;) {
    await new Promise((resolve) => realImmediate(resolve));
    if (done) return done;
    const next = [...timers.values()].sort((a, b) => a.at - b.at || a.id - b.id)[0];
    if (!next) return { stuck: true };
    timers.delete(next.id);
    now = next.at;
    next.run();
  }
}

let marks = 0;
function mark(): () => Array<{ level: string; message: string; meta: unknown }> {
  const name = `-- case ${++marks}`;
  (createLogger("debug", "") as any).info(name);
  return () => {
    const all = getLogRingBuffer() as any[];
    const from = all.map((e) => e.message).lastIndexOf(name) + 1;
    return all.slice(from).map((e) => ({ level: e.level, message: e.message, meta: e.meta === undefined ? null : JSON.parse(JSON.stringify(e.meta)) }));
  };
}
const fresh = (env: Record<string, string> = {}): ProviderHealthRegistry => {
  ProviderHealthRegistry.resetInstance();
  ProviderHealthRegistry.clearFailureLog();
  for (const key of Object.keys(process.env)) if (key.startsWith("PROVIDER_HEALTH") || key.startsWith("PROVIDER_MAX")) delete process.env[key];
  Object.assign(process.env, env);
  return ProviderHealthRegistry.getInstance();
};
const entries = (health: ProviderHealthRegistry) => [...health.getAllEntries()].map(([k, v]) => [k, JSON.parse(JSON.stringify(v))]);

// ── Failures a provider throws ─────────────────────────────────────────────
const MESSAGES = [
  "boom",
  "socket hang up",
  "kimi API error 401: invalid api key",
  "openai API error 403: quota exceeded for this billing cycle",
  "openai API error 403: forbidden",
  "API error 402: payment required",
  "API error 429: rate limit reached",
  "API error 503: overloaded",
  "API error 529: Overloaded",
  "API error 400: messages: at least one message is required",
  "API error 400: invalid tool schema",
  "API error 400: tool_call_id not found",
  "maximum context length exceeded",
  "The model 'x-9' does not exist or you do not have access to it",
  "FreeUsageLimitError: Rate limit exceeded. Please try again later.",
  "Provider usage quota exhausted — resets in 3 days",
  "This request was aborted",
  "Claude Code is unable to respond: reasoning_content missing",
  "API error 401: ModelError: model not supported",
  "insufficient balance",
  "",
];
type Fault = { message: string; status?: number; retryAfterMs?: number };
const fault = (): Fault => {
  const message = pick(MESSAGES);
  if (chance(0.1)) return { message: "Provider usage quota exhausted", retryAfterMs: pick([1000, 3600_000, 9e9]) };
  return chance(0.2) ? { message, status: pick([400, 401, 402, 403, 429, 500, 503, 529]) } : { message };
};
const errorOf = (f: Fault): Error => {
  if (f.retryAfterMs !== undefined) return new QuotaExhaustedError("p", f.retryAfterMs, f.message);
  const error = new Error(f.message);
  if (f.status !== undefined) (error as any).status = f.status;
  return error;
};

// ── The chain ──────────────────────────────────────────────────────────────
type Act =
  | { do: "answer"; text: string; toolCalls?: number; usage?: [number, number] }
  | ({ do: "fail" } & Fault)
  | { do: "hang" }
  | { do: "after"; ms: number; then: Act }
  | { do: "backoff"; status: number; ms: number; then: Act }
  | { do: "chunks"; chunks: string[]; then: Act };

const answer = (): Act => ({
  do: "answer",
  text: pick(["ok", "done", "done", "", "  ", "<think>only thinking</think>"]),
  ...(chance(0.1) ? { toolCalls: 1 } : {}),
  ...(chance(0.8) ? { usage: [int(100), int(100)] as [number, number] } : {}),
});
const act = (depth = 0): Act => {
  const draw = int(depth > 1 ? 2 : 10);
  if (draw === 0) return answer();
  if (draw === 1) return { do: "fail", ...fault() };
  if (draw === 2) return chance(0.5) ? { do: "hang" } : answer();
  if (draw === 3) return { do: "after", ms: pick([5, 900, 1001, 5000, 40_000]), then: act(depth + 1) };
  if (draw === 4) return { do: "backoff", status: pick([429, 503]), ms: pick([200, 2000, 9000]), then: act(depth + 1) };
  if (draw === 5) return { do: "chunks", chunks: pick([["a"], [""], ["", "b"]]), then: act(depth + 1) };
  return answer();
};

function member(spec: any, calls: any[]): any {
  let at = 0;
  const run = async (stream: boolean, system: string, onChunk: ((c: string) => void) | undefined, options: any): Promise<any> => {
    calls.push({ t: now - START, name: spec.name, stream, system });
    let next: Act = spec.acts[Math.min(at++, spec.acts.length - 1)];
    for (;;) {
      if (next.do === "answer") {
        return {
          text: next.text,
          toolCalls: Array.from({ length: next.toolCalls ?? 0 }, (_, i) => ({ id: `t${i}`, name: "n", input: {} })),
          stopReason: "end_turn",
          ...(next.usage ? { usage: { inputTokens: next.usage[0], outputTokens: next.usage[1], totalTokens: next.usage[0] + next.usage[1] } } : {}),
        };
      }
      if (next.do === "fail") throw errorOf(next);
      if (next.do === "hang") return new Promise(() => undefined);
      if (next.do === "after") await new Promise((resolve) => setTimeout(resolve, next.ms));
      else if (next.do === "backoff") {
        options?.onBackoff?.({ status: next.status, delayMs: next.ms });
        await new Promise((resolve) => setTimeout(resolve, next.ms));
      } else for (const chunk of next.chunks) onChunk?.(chunk);
      next = next.then;
    }
  };
  const provider: any = {
    name: spec.name,
    capabilities: {
      maxTokens: 100, streaming: spec.streaming, structuredStreaming: false, toolCalling: true, vision: spec.vision, systemPrompt: true,
      ...(spec.thinking ? { thinkingSupported: true } : {}),
      ...(spec.budget !== undefined ? { firstResponseTimeoutMs: spec.budget } : {}),
    },
    chat: (system: string, _m: unknown, _t: unknown, options: any) => run(false, system, undefined, options),
    ...(spec.thinking ? { disableThinking: false } : {}),
  };
  if (spec.streaming) provider.chatStream = (system: string, _m: unknown, _t: unknown, onChunk: any, options: any) => run(true, system, onChunk, options);
  return provider;
}

async function chainCase(index: number | string, given?: any): Promise<void> {
  const names = ["alpha", "beta", "gamma"].slice(0, 1 + int(3)).map((n) => `${n}${index}`);
  if (names.length > 1 && chance(0.1)) names.push(names[0]!);
  const random = names.map((name) => ({
    name,
    streaming: chance(0.4),
    thinking: chance(0.3),
    vision: chance(0.5),
    ...(chance(0.15) ? { budget: pick([500, 1500, 60_000]) } : {}),
    acts: many(5, () => act(), 1),
  }));
  const meta0 = chance(0.6)
    ? random.map((s, i) => ({ provider: s.name, model: `m${i}`, ...(chance(0.12) && i === 0 ? { newcomer: true } : {}) }))
    : undefined;
  const input = given ?? {
    timeout: pick([0, 0, 1000, 3000]),
    members: random,
    ...(meta0 ? { meta: meta0 } : {}),
    calls: many(6, () => ({
      stream: chance(0.4),
      advance: pick([0, 0, 1000, 31_000, 61_000, 700_000, 30_000_000]),
      image: chance(0.1),
      ...(chance(0.1) ? { cancelAt: pick([0, 3, 700, 2500]) } : {}),
      ...(chance(0.07) ? { stallAt: pick([0, 3, 700, 2500]) } : {}),
    }), 1),
  };
  const specs = input.members;
  const meta = input.meta;
  now = START;
  timers.clear();
  const health = fresh();
  const logs = mark();
  const calls: any[] = [];
  const providers = specs.map((s) => member(s, calls));
  const notices: unknown[] = [];
  const chain = new FallbackChainProvider(providers, {
    attemptTimeoutMs: input.timeout,
    ...(meta ? { attemptMeta: meta } : {}),
    onModelUnresponsive: (p, m) => notices.push(["unresponsive", p, m]),
    onModelResponsive: (p, m) => notices.push(["responsive", p, m]),
    onMemberFailure: (p, m) => notices.push(["failure", p, m]),
  });
  const results: unknown[] = [];
  for (const call of input.calls) {
    // What an abandoned call left waiting goes on, each timer at its own time.
    const until = now + call.advance;
    for (;;) {
      await new Promise((resolve) => realImmediate(resolve));
      const next = [...timers.values()].sort((a, b) => a.at - b.at || a.id - b.id)[0];
      if (!next || next.at > until) break;
      timers.delete(next.id);
      now = next.at;
      next.run();
    }
    now = until;
    const external = new AbortController();
    const stall = new AbortController();
    if (call.cancelAt !== undefined) setTimeout(() => external.abort(), call.cancelAt);
    if (call.stallAt !== undefined) setTimeout(() => stall.abort(), call.stallAt);
    const options = { externalSignal: external.signal, signal: AbortSignal.any([external.signal, stall.signal]) };
    const messages: any[] = [{ role: "user", content: call.image ? [{ type: "text", text: "see" }, { type: "image", source: { type: "base64", media_type: "image/png", data: "AA==" } }] : "hi" }];
    const chunks: string[] = [];
    const from = calls.length;
    const done = await drive(call.stream
      ? chain.chatStream("s", messages, [], (c) => { chunks.push(c); }, options)
      : chain.chat("s", messages, [], options));
    const t = now - START;
    if ("stuck" in done) results.push({ stuck: true });
    else if ("err" in done) results.push({ t, err: { name: (done.err as Error).name, message: (done.err as Error).message, spend: JSON.parse(JSON.stringify((done.err as any).usage ?? null)) } });
    else results.push({ t, ok: { text: done.ok.text, servedBy: done.ok.servedBy ?? null, auxiliary: done.ok.auxiliaryUsage ?? null }, chunks });
    void from;
    if ("stuck" in done) break;
  }
  const result = {
    name: chain.name,
    results,
    calls,
    notices,
    health: entries(health),
    failures: ProviderHealthRegistry.failuresSince(0),
    logs: logs(),
  };
  out.case(`chain ${index}`, "chain", input, () => JSON.parse(JSON.stringify(result)));
}

// ── Timelines written by hand ──────────────────────────────────────────────
/** The three states of an attempt's first-response budget, and a benched member coming back. */
async function timelines(): Promise<void> {
  const answer = { do: "answer", text: "done", usage: [3, 4] };
  const after = (ms: number, then: any = answer) => ({ do: "after", ms, then });
  const limited = (ms: number, then: any, status = 429) => ({ do: "backoff", status, ms, then });
  const chunks = (list: string[], then: any) => ({ do: "chunks", chunks: list, then });
  const fail = (message: string, status?: number) => ({ do: "fail", message, ...(status ? { status } : {}) });
  const scripts: [string, number, any[], any[], number?][] = [
    ["armed: answers inside the budget", 1000, [after(999)], [{}]],
    ["armed: the budget runs out", 1000, [after(1001)], [{}]],
    ["armed: a member's own budget", 5000, [{ do: "hang" }], [{}], 700],
    ["armed: the caller cancels first", 1000, [{ do: "hang" }], [{ cancelAt: 300 }]],
    ["armed: the watchdog fires first", 1000, [{ do: "hang" }], [{ stallAt: 300 }]],
    ["extended: a 429 wait does not count", 1000, [limited(1500, after(10))], [{}]],
    ["extended: and then silence", 1000, [limited(1500, { do: "hang" })], [{}]],
    ["extended: twice", 1000, [limited(900, limited(900, after(5)))], [{}]],
    ["extended: other statuses", 1000, [limited(1500, after(10), 503)], [{}]],
    ["disarmed: a first chunk", 1000, [chunks(["x"], after(5000))], [{ stream: true }]],
    ["disarmed: an empty chunk", 1000, [chunks([""], after(5000))], [{ stream: true }]],
    ["disarmed: a chunk after a 429", 1000, [limited(1500, chunks(["x"], after(9000)))], [{ stream: true }]],
    ["disarmed: then cancelled", 1000, [chunks(["x"], { do: "hang" })], [{ stream: true, cancelAt: 4000 }]],
    ["failover: down, cooling, probed, back", 1000,
      [fail("API error 503: overloaded", 503), fail("API error 503: overloaded", 503), fail("API error 503: overloaded", 503), answer],
      [{}, {}, {}, { advance: 1000 }, { advance: 31_000 }, { advance: 301_000 }, { advance: 3_600_000 }]],
  ];
  for (const [what, timeout, acts, asked, budget] of scripts) {
    const names = [`${what} / first`, `${what} / second`];
    await chainCase(`timeline, ${what}`, {
      timeout,
      members: [
        { name: names[0], streaming: true, thinking: false, vision: false, ...(budget ? { budget } : {}), acts },
        { name: names[1], streaming: false, thinking: false, vision: false, acts: [answer] },
      ],
      meta: names.map((provider, i) => ({ provider, model: `m${i}` })),
      calls: asked.map((c) => ({ stream: false, advance: 0, image: false, ...c })),
    });
  }
  const down = { seat: "kimi", error: "API error 503: overloaded" };
  const wait = (ms: number) => ({ op: "advance", ms });
  await healthCase("timeline", {
    env: {},
    ops: [
      { op: "failure", ...down }, { op: "failure", ...down }, { op: "status", ...down }, { op: "failure", ...down },
      { op: "entry", ...down }, { op: "available", ...down }, wait(59_999), { op: "available", ...down }, wait(1),
      { op: "available", ...down }, { op: "recovering", ...down }, { op: "probe", ...down }, { op: "entry", ...down },
      { op: "overloaded", ...down }, { op: "wait" }, wait(300_000), { op: "entry", ...down },
      { op: "quota", ...down }, { op: "entry", ...down }, wait(90_000_000), { op: "available", ...down },
      { op: "success", ...down }, { op: "entry", ...down }, { op: "episodes", ...down },
    ],
  });
}

// ── The health registry ────────────────────────────────────────────────────
const SEATS = ["kimi", "OpenAI", " claude ", "Moonshot AI", "opencode", "chain(a→b)", ""];
const STORED = [
  "",
  "{",
  "null",
  "{}",
  "[]",
  '{"entries":null}',
  '{"entries":[["kimi",{"status":"down","consecutiveFailures":3,"lastFailureAt":1,"lastError":"old","cooldownUntil":9900000000000,"extra":[1]}]],"thinkingDisabled":["kimi"],"downEpisodes":[["kimi",2]]}',
  '{"entries":[["openai",{"status":"degraded","consecutiveFailures":1,"cooldownUntil":0}],["claude",null]]}',
  '{"entries":[1]}',
  '{"entries":[[5,{}]]}',
  '{"downEpisodes":3}',
  '{"thinkingDisabled":[null]}',
  '{"entries":[["kimi",{"status":"nonsense","cooldownUntil":"9900000000000","lastError":7}]],"identities":[["kimi","x"]]}',
];
const HEALTH_OPS = [
  "success", "probe", "failure", "overloaded", "overloadedShort", "credential", "quota", "quotaShort", "freeTier", "hardStop",
  "disableThinking", "enableThinking", "thinkingSuccess", "resetThinking", "available", "status", "entry", "episodes", "allUnavailable",
  "recovering", "wait", "unavailable", "successor", "identities", "clear", "advance", "thinking",
];

async function healthCase(index: number | string, given?: { env: Record<string, string>; ops: any[] }): Promise<void> {
  const env: Record<string, string> = {};
  if (chance(0.2)) env.PROVIDER_HEALTH_COOLDOWN_MS = pick(["1000", "0", "abc"]);
  if (chance(0.2)) env.PROVIDER_HEALTH_DOWN_AFTER = pick(["1", "5", "-1"]);
  if (chance(0.2)) env.PROVIDER_MAX_QUOTA_COOLDOWN_MS = pick(["1000", "x"]);
  const stored = chance(0.3) ? pick(STORED) : undefined;
  const ops = many(40, () => {
    const op = pick(HEALTH_OPS);
    const seat = pick(SEATS);
    if (op === "advance") return { op, ms: pick([1, 1000, 30_000, 61_000, 300_001, 3600_000, 90_000_000]) };
    if (op === "credential") return { op, seat, error: pick(MESSAGES), ...(chance(0.5) ? { next: chance(0.5) ? pick(SEATS) : null } : {}) };
    if (op === "hardStop") return { op, seat, error: pick(MESSAGES), ms: pick([-1, 0, 5000, 8 * 3600_000, 1e12, NaN]) };
    if (op === "successor") return { op, seat, chain: many(4, () => pick(SEATS)) };
    if (op === "wait") return { op, ...(chance(0.5) ? { names: many(3, () => pick(SEATS)) } : {}) };
    if (op === "identities") return { op, identities: many(3, () => [pick(SEATS), pick(["a", "b", "c"])]) };
    return { op, seat, error: pick([...MESSAGES, "x".repeat(600), `${"y".repeat(499)}😀z`]) };
  }, 5);
  const input: { env: Record<string, string>; stored?: string; ops: any[] } = given ?? { env, ...(stored !== undefined ? { stored } : {}), ops };
  now = START;
  const health = fresh(input.env);
  const logs = mark();
  const benches: unknown[] = [];
  health.onCredentialBench((event) => benches.push(JSON.parse(JSON.stringify(event))));
  const path = join(work, `health-${index}.json`);
  if (input.stored !== undefined) writeFileSync(path, input.stored);
  health.load(path);
  const results = input.ops.map((o: any) => {
    try {
      switch (o.op) {
        case "success": return health.recordSuccess(o.seat);
        case "probe": return health.recordSuccess(o.seat, "probe");
        case "failure": return health.recordFailure(o.seat, o.error);
        case "overloaded": return health.recordOverloaded(o.seat, o.error);
        case "overloadedShort": return health.recordOverloadedShort(o.seat, o.error);
        case "credential": return "next" in o ? health.recordCredentialRejected(o.seat, o.error, o.next) : health.recordCredentialRejected(o.seat, o.error);
        case "quota": return health.recordQuotaExhausted(o.seat, o.error);
        case "quotaShort": return health.recordQuotaExhaustedShort(o.seat, o.error);
        case "freeTier": return health.recordFreeTierExhausted(o.seat, o.error);
        case "hardStop": return health.recordQuotaHardStop(o.seat, o.ms, o.error);
        case "disableThinking": return health.disableThinking(o.seat);
        case "enableThinking": return health.enableThinking(o.seat);
        case "thinking": return health.isThinkingDisabled(o.seat);
        case "thinkingSuccess": return health.recordThinkingSuccess(o.seat);
        case "resetThinking": return health.resetThinkingSuccessCounter(o.seat);
        case "available": return health.isAvailable(o.seat);
        case "status": return health.getStatus(o.seat);
        case "entry": return health.getEntry(o.seat) ?? null;
        case "episodes": return health.getDownEpisodes(o.seat);
        case "allUnavailable": return health.areAllUnavailable();
        case "recovering": return health.isRecovering(o.seat);
        case "wait": return health.suggestRecoveryWaitMs(now, o.names);
        case "unavailable": return health.unavailableProviders();
        case "successor": return health.liveSuccessor(o.chain, o.seat);
        case "identities": return health.reconcileSeatIdentities(new Map(o.identities));
        case "clear": return health.clearProviderState(o.seat);
        case "advance": now += o.ms; return undefined;
        default: throw new Error(`no op ${o.op}`);
      }
    } catch (error) {
      return { threw: (error as Error).message };
    }
  }).map((r: unknown) => (r === undefined ? null : JSON.parse(JSON.stringify(r))));
  const file = existsSync(path) ? readFileSync(path, "utf8") : null;
  const lines = logs().map((l: any) => (l.meta?.path ? { ...l, meta: { ...l.meta, path: "<file>" } } : l));
  const result = { results, health: entries(health), file, benches, failures: ProviderHealthRegistry.failuresSince(START + 1000), logs: lines };
  out.case(`health ${index}`, "health", input, () => JSON.parse(JSON.stringify(result)));
}

// ── What a failure means ───────────────────────────────────────────────────
function classifyCases(): void {
  const corpus: Fault[] = MESSAGES.flatMap((message) => [{ message }, ...[400, 401, 403, 429].map((status) => ({ message, status }))]);
  for (let i = 0; i < 80; i++) corpus.push({ message: `${pick(MESSAGES)} ${pick(MESSAGES)}`, ...(chance(0.3) ? { status: pick([401, 402, 403, 500]) } : {}) });
  corpus.push({ message: "Provider usage quota exhausted", retryAfterMs: 7000 });
  corpus.forEach((f, i) => {
    now = START;
    const single = chance(0.5);
    const health = fresh();
    let mismatched = 0;
    const error = errorOf(f);
    out.case(`classify ${i}`, "classify", { ...f, single }, () => {
      failure.recordClassifiedFailure(health, "seat", error, error.message, single, () => { mismatched++; });
      return JSON.parse(JSON.stringify({
        fatal: failure.isNonRetryableRequestError(error),
        credential: failure.isCredentialRejection(error),
        newcomer: failure.newcomerFailure(error),
        entry: health.getEntry("seat") ?? null,
        mismatched,
      }));
    });
  });
}

function coolingCases(): void {
  for (let i = 0; i < 60; i++) {
    const names = many(4, () => pick(["a", "b", "c"]));
    const table = Object.fromEntries(["a", "b"].map((n) => [n, chance(0.8)
      ? { cooldownUntil: START + pick([-5, 1, 400, 59_999, 60_000, 3_599_999, 7_300_000]), ...(chance(0.7) ? { lastError: pick([...MESSAGES, "  two\n\nlines\u00a0here  ", "z".repeat(200)]) } : {}) }
      : {}]));
    out.case(`cooling ${i}`, "cooling", { names, table }, () => describeCoolingChain(names.map((name) => ({ name })), (n) => table[n], START));
  }
}

// ── The learned profiles ───────────────────────────────────────────────────
async function dynamicCases(): Promise<void> {
  const provider = () => pick(["claude", "Kimi", " openai ", "novel", "chain(a→b)", ""]);
  const model = () => pick([undefined, "", "m-1", " m-2 ", "a::b"]);
  for (let i = 0; i < 40; i++) {
    const rows = chance(0.5) ? many(6, () => ({
      key: pick(["claude", "kimi::m-1", "chain(a)", "novel"]), dimension: pick(["complexReasoning", "toolCallReliability", "nope", "deepPlanning"]),
      ema: pick([-1, 0, 0.3, 0.9, 2]), samples: pick([-2, 0, 5, 99]), updatedAt: pick([0, 5, 9]), ...(chance(0.6) ? { observations: pick([0, 3, 12, -1]) } : {}),
    })) : [];
    const outcomes = many(14, () => ({
      provider: provider(), model: model(), role: "executor",
      phase: pick(["planning", "executing", "reflecting", "replanning", "synthesis", "completion-review", "clarification-review"]),
      source: pick(["supervisor-strategy", "shell-review", "clarification-review"]),
      status: pick(["approved", "continued", "replanned", "blocked", "failed"]),
      reason: "r",
      task: { type: pick(["planning", "code-generation", "refactoring", "analysis", "debugging", "simple-question"]), complexity: "moderate", criticality: pick(["low", "medium", "high", "critical"]) },
      timestamp: pick([1, 5, 100]),
      ...(chance(0.6) ? { telemetry: {
        ...(chance(0.5) ? { verifierDecision: pick(["approve", "continue", "replan"]) } : {}),
        ...(chance(0.4) ? { phaseVerdictScore: pick([-1, 0, 0.5, 1.5]) } : {}),
        ...(chance(0.4) ? { retryCount: pick([0, 1, 9]) } : {}),
        ...(chance(0.3) ? { rollbackDepth: pick([0, 2]) } : {}),
      } } : {}),
    }), 1);
    const live = chance(0.3) ? { claude: ["m-1"], kimi: [] as string[] } : undefined;
    const input = { rows, outcomes: JSON.parse(JSON.stringify(outcomes)), ...(live ? { live } : {}) };
    const saved: unknown[] = [];
    const store = new DynamicBehavioralProfileStore({ load: () => rows, save: (r) => { saved.push(r); } });
    await store.initialize();
    for (const outcome of outcomes) store.ingest(outcome as any);
    await store.flush();
    await store.flush();
    const liveMap = live ? new Map(Object.entries(live).map(([k, v]) => [k, new Set(v)])) : undefined;
    out.case(`dynamic ${i}`, "dynamic", input, () => JSON.parse(JSON.stringify({
      saved,
      snapshots: store.getAllSnapshots(),
      rankings: WORKLOAD_TYPES.map((w) => store.rankModelsForWorkload(w, liveMap)),
      blended: ["claude", "novel", "nobody", "DeepSeek"].map((p) => store.getBlendedProfile(p) ?? null),
    })));
  }
}

// ── Names, prices, trials, pins, holds ─────────────────────────────────────
function nameCases(): void {
  const names = ["", " ", "claude", "Claude", "Anthropic Claude", "openai", "OpenAI (ChatGPT/Codex subscription)", "Moonshot AI", "kimi", "Kimi (Moonshot)", "Qwen", "Alibaba Qwen", "DeepSeek", "Google Gemini", "gemini", "Z.ai", "OpenCode Zen", "opencode2", "chain(a→b)", "Chain(x)", "chain(", "fallback", "İstanbul", "Ollama (local)", "Together AI", "Fireworks AI", "MiniMax", "Groq", "Mistral AI", "OpenRouter", "constructor", "__proto__", "toString", "hasOwnProperty"];
  const models = [null, "", "m", "openai/gpt-5", "opencode/x", "a/b/c", " spaced ", "models/gemini-3", "UPPER/Case"];
  names.forEach((name, i) => out.case(`name ${i}`, "name", { name }, () => ({
    chain: identity.isChainName(name),
    canonical: identity.canonicalizeProviderName(name) ?? null,
    key: identity.providerRecordKey(name),
    baseline: JSON.parse(JSON.stringify(getBaselineProfile(name) ?? null)),
  })));
  models.forEach((model, i) => out.case(`bare ${i}`, "bare", { model }, () => identity.toBareModelId(model)));
}

function priceCases(): void {
  const seats = ["claude", "opencode", "opencode2", "OpenCode Zen", "kimi", "ollama", "openai", "openrouter", "codex", "Anthropic Claude"];
  const models = ["m", "m-20251001", "x-free", "y:free", "glm-5", "opencode/glm-5", "claude-haiku-4-5-20251001", "gpt-5", "kimi-k2"];
  const urls = [undefined, "https://opencode.ai/zen/go/v1", "https://opencode.ai/zen/v1", "not a url", "https://x.test/a/go"];
  for (let i = 0; i < 80; i++) {
    const seat = pick(seats);
    const model = pick(models);
    const url = pick(urls);
    const feed = many(3, () => [pick(["claude", "opencode", "opencode-go", "openai"]), pick(models), chance(0.7) ? { inputPricePerMillion: int(9), outputPricePerMillion: int(9) } : {}]);
    const declared = many(3, () => [pick(models), { provider: pick(["claude", "opencode", "openai"]), ...(chance(0.8) ? { inputPricePerMillion: int(9), outputPricePerMillion: int(9) } : {}) }]);
    if (url) recordSeatEndpoint(seat, url);
    out.case(`price ${i}`, "price", { seat, model, ...(url ? { url } : {}), feed, declared }, () => ({
      feed: feedProviderForSeat(seat),
      price: seatPrice(seat, model, { get: (p, m) => feed.find((f) => f[0] === p && f[1] === m)?.[2] as any }, new Map(declared as any)) ?? null,
    }));
  }
}

function trialCases(): void {
  const counter = new TrialCounter();
  for (let i = 0; i < 40; i++) {
    const kind = pick(["planning", "review"] as const);
    out.case(`due ${i}`, "due", { kind }, () => counter.due(kind));
    const verdicts = chance(0.2) ? undefined : { label: pick(["unproven", "mixed", "weak", "good", "strong"]), n: pick([0, 9, 10, 29, 30]), score: pick([0.1, 0.5, 0.9]) };
    const bar = pick([0.2, 0.6]);
    out.case(`still ${i}`, "still", { ...(verdicts ? { verdicts } : {}), bar }, () => stillOnTrial(verdicts as any, bar));
    const side = () => ({ n: int(3), ...(chance(0.7) ? { releaseDate: pick(["", "2026-01-01", "2025-09-30", "a", "B"]) } : {}) });
    const a = side();
    const b = side();
    out.case(`order ${i}`, "order", { a, b }, () => byTrialOrder(a, b));
  }
}

function pinCases(): void {
  for (let i = 0; i < 40; i++) {
    const seats = ["claude", "Anthropic Claude", "opencode", "opencode2", "kimi"];
    const models = ["a", "b", "opencode/a", "claude-x-20251001", "claude-x"];
    const pins = many(4, () => ({ seat: pick(seats), model: pick(models) }));
    const seat = pick(seats);
    const requested = chance(0.2) ? undefined : pick(models);
    const remove = installModelPins(pins);
    out.case(`pin ${i}`, "pin", { pins, seat, ...(requested ? { requested } : {}) }, () => pinFor(seat, requested) ?? null);
    remove();
  }
}

function holdCases(): void {
  for (let i = 0; i < 40; i++) {
    const ops = many(25, () => ({
      op: pick(["choose", "choose", "choose", "failed", "failedHere"]),
      key: pick(["k1", "k2"]), signature: pick(["", "", "s"]),
      baseline: pick(["x", "y"]), pick: pick([null, "a", "b", "x"]),
      stands: chance(0.85), advance: pick([0, 1000, 86_400_000, 86_400_001]),
    }), 3);
    let t = 0;
    const holds = new ConversationHolds<{ seat: string; model: string }>(() => t);
    out.case(`hold ${i}`, "hold", { ops }, () => ops.map((o) => {
      t += o.advance;
      if (o.op === "failed") return void holds.failed(o.key, "s", o.pick ?? "x") ?? null;
      if (o.op === "failedHere") return holds.failedHere(o.key, "s", o.pick ?? "x");
      let failedSeen: string[] | null = null;
      const chosen = holds.choose(o.key, o.signature, `s\u0000${o.baseline}`, (failed) => {
        failedSeen = [...failed].sort();
        return o.pick === null ? undefined : { seat: "s", model: o.pick };
      }, () => o.stands);
      return { chosen: chosen?.model ?? null, failed: failedSeen };
    }));
  }
}

nameCases();
classifyCases();
coolingCases();
await dynamicCases();
priceCases();
trialCases();
pinCases();
holdCases();
for (let i = 0; i < 110; i++) await healthCase(i);
for (let i = 0; i < 260; i++) await chainCase(i);
await timelines();
out.write();
process.exit(0);
