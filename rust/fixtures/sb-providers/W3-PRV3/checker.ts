// Records `checker.json`: what the cases of `record.ts` do not reach. Calls of one chain that
// overlap, with the microtask each step lands on; the registry; the model selector; the call
// log; bare providers; images.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/W3-PRV3/checker.ts \
//     rust/fixtures/sb-providers/W3-PRV3/checker.json
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { FallbackChainProvider } from "../../../../src/agents/providers/fallback-chain.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { buildProviderChain, createProvider } from "../../../../src/agents/providers/provider-registry.js";
import { installModelPins } from "../../../../src/agents/providers/selection/model-pins.js";
import { feedProviderForSeat } from "../../../../src/agents/providers/selection/seat-price.js";
import * as selection from "../../../../src/agents/providers/selection/model-selector.js";
import { withSelectionConversation } from "../../../../src/agents/providers/selection/conversation-hold.js";
import { withRunProvenance } from "../../../../src/learning/run-provenance.js";
import { WORKLOAD_TYPES } from "../../../../src/agents/providers/provider-behavioral-profiles.js";
import * as callLog from "../../../../src/agents/providers/provider-call-log.js";
import { isEmptyProviderResponse, recordBareProviderOutcome } from "../../../../src/agents/orchestrator-runtime-utils.js";
import { resolveServedIdentity } from "../../../../src/agents/orchestrator-phase-telemetry.js";
import { QuotaExhaustedError } from "../../../../src/common/fetch-with-retry.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";

/* eslint-disable @typescript-eslint/no-explicit-any */

const work = mkdtempSync(join(tmpdir(), "w3prv3-"));
createLogger("debug", join(work, "record.log"));
const out = recorder("W3-PRV3");
const rand = random(Number(process.env.SB_SEED ?? 41));
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));
const sorted = (o: object): any => Object.fromEntries(Object.entries(o).sort(([a], [b]) => (a < b ? -1 : 1)));
const plain = (v: unknown): any => (v === undefined ? null : JSON.parse(JSON.stringify(v)));

// ── A clock that moves only to the next timer ──────────────────────────────
const START = 1_800_000_000_000;
let now = START;
let nextId = 0;
const timers = new Map<number, { at: number; id: number; delay: number; run: () => void }>();
/** Two timers of different lengths were due at once: Node orders those by its lists, not by age. */
let tied = false;
const realImmediate = setImmediate;
const turnOfLoop = (): Promise<void> => new Promise((resolve) => { realImmediate(() => resolve()); });
Date.now = () => now;
(globalThis as any).setTimeout = (fn: (...a: unknown[]) => void, ms?: number, ...args: unknown[]) => {
  const delay = ms !== undefined && ms >= 1 && ms <= 2147483647 ? Math.trunc(ms) : 1;
  const id = ++nextId;
  timers.set(id, { at: now + delay, id, delay, run: () => fn(...args) });
  return { id, unref() { return this; }, ref() { return this; } };
};
(globalThis as any).clearTimeout = (handle: { id?: number } | undefined) => { if (handle?.id !== undefined) timers.delete(handle.id); };
const nativeTimeout = AbortSignal.timeout.bind(AbortSignal);
AbortSignal.timeout = (ms: number): AbortSignal => {
  nativeTimeout(ms); // refuses what the real one refuses
  const controller = new AbortController();
  setTimeout(() => controller.abort(new DOMException("The operation was aborted due to timeout", "TimeoutError")), ms);
  return controller.signal;
};
/** Fires every timer up to `until`, each at its own time. */
async function runTo(until: number, done: () => boolean = () => false): Promise<void> {
  for (;;) {
    await turnOfLoop();
    const next = [...timers.values()].sort((a, b) => a.at - b.at || a.id - b.id)[0];
    if (done() || !next || next.at > until) break;
    timers.delete(next.id);
    for (const other of timers.values()) if (other.at === next.at && other.delay !== next.delay) tied = true;
    now = next.at;
    next.run();
  }
}

let marks = 0;
async function begin(): Promise<() => unknown[]> {
  // The logger's stream needs the loop to turn.
  await turnOfLoop();
  now = START;
  timers.clear();
  tied = false;
  const name = `-- case ${++marks}`;
  (createLogger("debug", "") as any).info(name);
  return () => {
    const all = getLogRingBuffer() as any[];
    return all.slice(all.map((e) => e.message).lastIndexOf(name) + 1)
      .map((e) => ({ level: e.level, message: e.message, meta: plain(e.meta) }));
  };
}
const fresh = (): ProviderHealthRegistry => {
  ProviderHealthRegistry.resetInstance();
  return ProviderHealthRegistry.getInstance();
};
const entries = (health: ProviderHealthRegistry) => [...health.getAllEntries()].map(([k, v]) => [k, plain(v)]);

type Fault = { message: string; status?: number; retryAfterMs?: number };
const MESSAGES = [
  "boom", "", "HTTP 401 Unauthorized", "API error 403: quota exceeded", "API error 403: quota reached, next billing cycle",
  "API error 503: down", "529 Overloaded", "API error 429: slow down", "Invalid API key", "forbidden 403", "HTTP 403: invalid_token",
  "Provider usage quota exhausted — resets in ~2h", "FreeUsageLimitError: Rate limit exceeded", "The model `q` does not exist",
  "API error 400: malformed json", "HTTP 402: insufficient credits", "insufficient balance", "context length exceeded",
  "API error 401: ModelError: Model q is not supported", "usage limit reached (resets in ~3d)", "reset in 5m", "aborted",
  `long ${"z".repeat(230)}😀`,
];
const fault = (): Fault => ({
  message: pick(MESSAGES),
  ...(chance(0.25) ? { status: pick([400, 401, 402, 403, 404, 429, 500, 503, 529]) } : {}),
  ...(chance(0.06) ? { retryAfterMs: pick([1000, 7_200_000, 9e9]) } : {}),
});
const errorOf = (f: Fault): Error => {
  if (f.retryAfterMs !== undefined) return new QuotaExhaustedError("p", f.retryAfterMs, f.message);
  const error = new Error(f.message);
  if (f.status !== undefined) (error as any).status = f.status;
  return error;
};

// ── Calls that overlap ─────────────────────────────────────────────────────
type Act = { ms: number; chunk?: string; backoff?: number; text?: string; fail?: Fault; hang?: true };

async function overlapCase(name: string, input: any): Promise<void> {
  const logs = await begin();
  const health = fresh();
  for (const [op, seat, error] of input.before) (health as any)[op](seat, error);
  now += input.skip;
  const trace: unknown[] = [];
  let turn = 0;
  let generation = 0;
  // Counts the microtasks since the last step.
  const step = (...what: unknown[]): void => {
    trace.push([now - START, turn, ...what]);
    const mine = ++generation;
    turn = 0;
    void (async () => {
      for (let i = 0; i < 90; i++) {
        await null;
        if (mine !== generation) return;
        turn++;
      }
    })();
  };
  const providers = input.members.map((spec: any): any => {
    let at = 0;
    const run = async (messages: unknown, onChunk: ((c: string) => void) | undefined, options: any): Promise<any> => {
      const act: Act = spec.acts[Math.min(at++, spec.acts.length - 1)];
      step("call", spec.name, onChunk !== undefined, messages);
      if (act.backoff !== undefined) options?.onBackoff?.({ status: act.backoff, delayMs: act.ms });
      if (act.ms > 0) await new Promise((resolve) => setTimeout(resolve, act.ms));
      if (act.chunk !== undefined) onChunk?.(act.chunk);
      if (act.hang) return new Promise(() => undefined);
      step(act.fail ? "throws" : "returns", spec.name, options?.signal?.aborted === true);
      if (act.fail) throw errorOf(act.fail);
      return { text: act.text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 2, totalTokens: 3 } };
    };
    return {
      name: spec.name,
      capabilities: {
        maxTokens: 100, streaming: spec.streaming, structuredStreaming: false, toolCalling: true, vision: spec.vision, systemPrompt: true,
        ...(spec.budget !== undefined ? { firstResponseTimeoutMs: spec.budget } : {}),
      },
      chat: (_s: string, m: unknown, _t: unknown, options: any) => run(m, undefined, options),
      ...(spec.streaming ? { chatStream: (_s: string, m: unknown, _t: unknown, onChunk: any, options: any) => run(m, onChunk, options) } : {}),
    };
  });
  const chain = new FallbackChainProvider(providers, {
    ...(input.timeout !== undefined ? { attemptTimeoutMs: input.timeout } : {}),
    ...(input.meta ? { attemptMeta: input.meta } : {}),
    onModelUnresponsive: (p, m) => step("unresponsive", p, m),
    onModelResponsive: (p, m) => step("responsive", p, m),
    onMemberFailure: (p, m) => step("failure", p, m),
  });
  let open = input.calls.length;
  input.calls.forEach((call: any, i: number) => {
    const caller = new AbortController();
    const stall = new AbortController();
    const start = (): void => {
      step("start", i);
      const options = { externalSignal: caller.signal, signal: AbortSignal.any([caller.signal, stall.signal]) };
      const asked = call.stream
        ? chain.chatStream("s", plain(call.messages), [], (c) => { step("chunk", i, c); }, options)
        : chain.chat("s", plain(call.messages), [], options);
      asked.then(
        (r) => { open--; step("done", i, r.text, r.servedBy ?? null); },
        (e) => { open--; step("failed", i, e.name, e.message); },
      );
    };
    if (call.at > 0) setTimeout(start, call.at); else start();
    if (call.cancelAt !== undefined) setTimeout(() => { step("cancel", i); caller.abort(); }, call.cancelAt);
    if (call.stallAt !== undefined) setTimeout(() => { step("stall", i); stall.abort(); }, call.stallAt);
  });
  // What was left behind goes on for a while after the last call settled.
  await runTo(START + input.skip + 400_000);
  if (tied) return;
  const result = { trace, open, health: entries(health), logs: logs() };
  out.case(name, "overlap", input, () => plain(result));
}

const IMAGE = { type: "image", source: { type: "base64", media_type: "image/png", data: "AA==" } };
const TEXT = (text: string) => ({ type: "text", text });
const RESULT = { type: "tool_result", tool_use_id: "t", content: "r" };
const user = (content: unknown) => ({ role: "user", content });
const TALKS = [
  [user("hi")], [user("hi")], [user("hi")],
  [user([TEXT("see"), IMAGE])],
  [user([IMAGE]), { role: "assistant", content: "a picture" }, user([IMAGE, TEXT("a"), IMAGE, TEXT("b")])],
  [user([RESULT, IMAGE]), user([TEXT("only text")]), user([])],
];
const act = (): Act => {
  const ms = pick([0, 0, 0, 3, 3, 10, 700]);
  if (chance(0.08)) return { ms, hang: true };
  return {
    ms,
    ...(chance(0.2) ? { chunk: pick(["x", ""]) } : {}),
    ...(chance(0.1) ? { backoff: pick([429, 503]) } : {}),
    ...(chance(0.4) ? { fail: fault() } : { text: pick(["ok", "yes", "yes", " "]) }),
  };
};
async function overlaps(): Promise<void> {
  for (let i = 0; i < 170; i++) {
    const members = ["alpha", "beta", "gamma"].slice(0, 1 + int(3)).map((name) => ({
      // A name of its own: some lines are written once a process.
      name: `${name}${i}`, streaming: chance(0.4), vision: chance(0.4),
      ...(chance(0.15) ? { budget: pick([500, 5, 0, -1, NaN, 2 ** 31, 0.5, Infinity]) } : {}),
      acts: many(4, act, 1),
    }));
    await overlapCase(`overlap ${i}`, {
      members,
      ...(chance(0.8) ? { timeout: pick([0, 20, 600, 600, NaN, -5, 2 ** 31, 2.5, 0.5]) } : {}),
      ...(chance(0.6) ? { meta: members.map((m, at) => ({ provider: m.name, model: pick(["m", "", `m${at}`]), ...(chance(0.2) ? { newcomer: true } : {}) })) } : {}),
      before: many(3, () => [pick(["recordOverloaded", "recordQuotaExhausted", "recordFailure"]), pick(members).name, "earlier"]),
      skip: pick([0, 40_000, 301_000, 301_000, 30_000_000]),
      calls: many(4, () => ({
        at: pick([0, 0, 0, 1, 3, 10]), stream: chance(0.4), messages: pick(TALKS),
        ...(chance(0.15) ? { cancelAt: pick([1, 3, 10, 650]) } : {}),
        ...(chance(0.1) ? { stallAt: pick([1, 3, 10, 650]) } : {}),
      }), 2),
    });
  }
  // One probe for all who ask while it runs, whatever comes of it.
  const talk = [user("hi")];
  const cooled = [["recordOverloaded", "alpha", "earlier"]];
  const answers: [string, Act][] = [
    ["answers", { ms: 50, text: "ok" }], ["answers at once", { ms: 0, text: "ok" }],
    ["fails", { ms: 50, fail: { message: "API error 503: down" } }], ["fails at once", { ms: 0, fail: { message: "boom" } }],
    ["is silent", { ms: 0, hang: true }], ["answers nothing", { ms: 5, text: " " }],
  ];
  for (const [what, first] of answers) {
    for (const second of [{ at: 0 }, { at: 10 }, { at: 10, cancelAt: 20 }, { at: 0, stallAt: 50 }, { at: 50 }]) {
      for (const budget of [undefined, 30]) {
        await overlapCase(`probe ${what} ${JSON.stringify(second)} ${budget ?? ""}`, {
          members: [
            { name: "alpha", streaming: false, vision: false, ...(budget ? { budget } : {}), acts: [first, { ms: 1, text: "later" }] },
            { name: "beta", streaming: false, vision: false, acts: [{ ms: 2, text: "spare" }] },
          ],
          timeout: 1000, before: cooled, skip: 301_000,
          calls: [{ at: 0, stream: false, messages: talk }, { stream: false, messages: talk, ...second }, { at: 60, stream: true, messages: talk }],
        });
      }
    }
  }
}

// ── A health file nobody wrote by the book ─────────────────────────────────
const FAR = [9_900_000_000_000, "9900000000000", "2030-01-01", "2030-01-01T00:00:00+02:00", [9_900_000_000_000], ["2030-01-01"], "1e13", " 9900000000000 ", 9_900_000_000_000.5];
const NEAR = ["@+40000", "@+9000", "@+100000"];
const ODD = [null, true, false, 0, "", "abc", {}, [], 1e300, 9e15, -5];
const HELD = [null, 0, "", 5, true, "abc", "\ud83d\ude00", [], [1, 2], {}];
const KNOBS = ["PROVIDER_HEALTH_DEGRADED_THRESHOLD", "PROVIDER_HEALTH_DOWN_THRESHOLD", "PROVIDER_HEALTH_DEGRADED_COOLDOWN_MS", "PROVIDER_HEALTH_DOWN_COOLDOWN_MS", "PROVIDER_HEALTH_MAX_QUOTA_COOLDOWN_MS", "PROVIDER_HEALTH_RECOVERY_WAIT_MS"];
const FILES = ["", "nul", "\ufeff{}", "\u00a0{}", "5", "[]", '"entries"', '{"entries":"ab"}', '{"entries":[null]}', '{"entries":[["kimi"]]}', '{"entries":[[null,{}]]}', '{"entries":[[true,1]]}', '{"entries":[["kimi",{"status":"down","cooldownUntil":9900000000000}],3]}', '{"downEpisodes":[["kimi","2"],["openai",-1],["claude",1.5]]}', '{"thinkingDisabled":{}}', '{"x":"\u0001"}', '{"entries":[["kimi",{"status":'];

async function fileCase(name: string, input: { env: Record<string, string>; stored: string; steps: any[] }): Promise<void> {
  const logs = await begin();
  for (const knob of KNOBS) delete process.env[knob];
  Object.assign(process.env, input.env);
  const health = fresh();
  ProviderHealthRegistry.clearFailureLog();
  const path = join(work, "health.json");
  rmSync(path, { force: true });
  // "@+n" is the time n after the start.
  writeFileSync(path, input.stored.replace(/@\+(\d+)/g, (_, n) => String(START + Number(n))));
  health.load(path);
  let throws: { name: string; message: string } | null = null;
  health.onCredentialBench(() => { if (throws) throw Object.assign(new Error(throws.message), { name: throws.name }); });
  const answers = input.steps.map((step: any): unknown => {
    const { seat, error } = step;
    try {
      switch (step.op) {
        case "failure": return health.recordFailure(seat, error);
        case "quota": return health.recordQuotaExhausted(seat, error);
        case "overloaded": return health.recordOverloaded(seat, error);
        case "credential": throws = step.throws; return health.recordCredentialRejected(seat, error);
        case "identities": return health.reconcileSeatIdentities(new Map([[seat, step.identity]]));
        case "wait": return [health.suggestRecoveryWaitMs(), health.suggestRecoveryWaitMs(now, [seat])];
        case "unavailable": return health.unavailableProviders();
        case "available": return [health.isAvailable(seat), health.areAllUnavailable()];
        case "recovering": return health.isRecovering(seat);
        case "success": return health.recordSuccess(seat);
        case "probe": return health.recordSuccess(seat, "probe");
        default: now += step.ms; return undefined;
      }
    } catch (thrown) { return { threw: (thrown as Error).message }; }
  }).map((a) => plain(a));
  const text = readFileSync(path, "utf8");
  const written = text.startsWith("{\n") ? JSON.parse(text) : null;
  const lines = logs().map((l: any) => (l.meta?.path ? { ...l, meta: { ...l.meta, path: "<file>" } } : l));
  out.case(name, "file", input, () => plain({ answers, health: entries(health), failures: ProviderHealthRegistry.failuresSince(0), written, left: existsSync(`${path}.${process.pid}.tmp`), logs: lines }));
}

async function files(): Promise<void> {
  const seats = ["kimi", "Kimi (Moonshot)", "claude", "0", ""];
  const entry = () => (chance(0.15) ? pick(HELD) : {
    ...(chance(0.2) ? { 7: 1, more: [null] } : {}), status: pick(["down", "down", "degraded", "healthy", "Down", null, ["down"], 5]),
    consecutiveFailures: pick([0, 1, 2, "3", "x", null, [2], {}, 2.5, 1e21]), lastFailureAt: pick([1, null]), lastError: pick(["old", "", null, 7, ["x"]]),
    cooldownUntil: pick(pick([FAR, NEAR, NEAR, ODD])), ...(chance(0.7) ? { identity: pick(["a", "a|b", "", null, 5, ["a"]]) } : {}),
  });
  for (let i = 0; i < 220; i++) {
    const stored = chance(0.12) ? pick(FILES) : JSON.stringify({ entries: many(3, () => [pick(seats), entry()], 1), ...(chance(0.3) ? { downEpisodes: [[pick(seats), pick([1, 2, 1.5, 1100, "2", 0])]] } : {}) });
    const steps = many(9, () => {
      const op = pick(["failure", "failure", "quota", "overloaded", "credential", "credential", "identities", "identities", "wait", "wait", "wait", "unavailable", "unavailable", "available", "recovering", "success", "probe", "advance"]);
      return {
        op, seat: pick(seats), error: pick(MESSAGES),
        ...(op === "credential" ? { throws: pick([null, { name: "Error", message: "" }, { name: "", message: "m" }, { name: "TypeError", message: "m" }]) } : {}),
        ...(op === "identities" ? { identity: pick(["a", "a|b", "a|b|c", "|x", "5|x", "null|x"]) } : {}),
        ...(op === "advance" ? { ms: pick([1, 9000, 40_000]) } : {}),
      };
    }, 3);
    await fileCase(`file ${i}`, { env: Object.fromEntries(KNOBS.filter(() => chance(0.2)).map((k) => [k, pick(["0", "1", "3", "abc", " 2 ", "2.9", "1e3", "0x10", "+4", "100000", "-1"])])), stored, steps });
  }
  // Entries that are no object, and counts that are none.
  const odd = { env: {}, stored: JSON.stringify({ entries: [["kimi", "ab\ud83d\ude00"], ["claude", ["down", { a: 1 }]], ["0", 5], ["1", { status: "down", consecutiveFailures: {} }], ["2", { consecutiveFailures: [2] }], ["3", { consecutiveFailures: "9" }]] }) };
  const each = (op: string, more = {}) => ["kimi", "claude", "0", "1", "2", "3"].map((seat) => ({ op, seat, error: "boom", ...more }));
  await fileCase("file, identities", { ...odd, steps: [...each("identities", { identity: "a" }), ...each("identities", { identity: "b" })] });
  await fileCase("file, identities once", { ...odd, steps: each("identities", { identity: "a" }) });
  await fileCase("file, failures", { ...odd, steps: [...each("failure"), ...each("failure"), ...each("probe")] });
  for (const knob of KNOBS) delete process.env[knob];
}

// ── The registry ───────────────────────────────────────────────────────────
const SEATS = ["claude", "anthropic", "openai", "ollama", "kimi", "deepseek", "qwen", "minimax", "groq", "mistral", "together", "fireworks", "gemini", "opencode", "opencode2", "opencode3", "openrouter", "custom", "nobody", ""];
const written = (seat: string): string => pick([seat, seat, seat.toUpperCase(), `  ${seat} `, `\u00a0${seat}\ufeff`]);
const MODELS = ["m-1", "", "claude-opus-4-1", "opencode/qwen3.6-plus", "openai/gpt-5.2", "gpt-4o", "claude-next-20991231", " m "];
const credential = (): any => pick([
  { apiKey: "invented one" }, { apiKey: "invented one" }, { apiKey: "invented one" }, { apiKey: "clé 😀" }, { apiKey: "" }, {},
  { anthropicAuthMode: "claude-subscription", anthropicAuthToken: "invented token" },
  { anthropicAuthMode: "claude-subscription", anthropicAuthToken: "" },
  { anthropicAuthMode: "claude-subscription", apiKey: "invented one" },
  { anthropicAuthMode: "api-key", anthropicAuthToken: "invented token" },
  { openaiAuthMode: "chatgpt-subscription", openaiSubscriptionAccessToken: "invented token", openaiSubscriptionAccountId: "acct" },
  { openaiAuthMode: "chatgpt-subscription", openaiSubscriptionAccessToken: "invented token" },
  { openaiAuthMode: "chatgpt-subscription", apiKey: "invented one" },
  { openaiAuthMode: "api-key", openaiSubscriptionAccessToken: "invented token" },
]);
const URLS = ["https://h.test/zen/go/v1", "https://h.test/v1/", "", "not a url", "https://openrouter.ai/api/v1"];

async function registry(): Promise<void> {
  const sent: unknown[] = [];
  globalThis.fetch = (async (url: any, init: any) => {
    const headers = Object.fromEntries((init.headers instanceof Headers ? [...init.headers] : Object.entries(init.headers)).map(([k, v]: any) => [k.toLowerCase(), v]));
    sent.push([String(url), JSON.parse(init.body).model, headers.authorization ?? null, headers["x-api-key"] ?? null]);
    return new Response('{"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}');
  }) as any;
  const pins = () => many(2, () => ({ seat: pick(SEATS), model: pick(MODELS) }));
  for (let i = 0; i < 130; i++) {
    const seat = pick([...SEATS, " Kimi", "CLAUDE"]);
    const input = {
      pins: chance(0.2) ? [{ seat, model: pick(MODELS) }] : [], name: seat, credential: credential(),
      ...(chance(0.5) ? { model: pick(MODELS) } : {}), ...(chance(0.4) ? { baseUrl: pick(URLS) } : {}),
      ...(chance(0.2) ? { accountListedModel: chance(0.5) } : {}),
    };
    await begin();
    const remove = installModelPins(input.pins);
    sent.length = 0;
    const { credential: held, pins: _pins, ...rest } = input;
    let provider: any;
    // The subscriptions read files and ask a program for its version.
    const asks = held.openaiAuthMode !== "chatgpt-subscription";
    try {
      provider = createProvider({ ...rest, ...held });
      if (asks) {
        let settled = false;
        provider.chat("s", [user("hi")], []).catch(() => undefined).finally(() => { settled = true; });
        await runTo(now + 1e9, () => settled);
      }
    } catch { /* recorded below */ }
    out.case(`create ${i}`, "create", { ...input, asks }, () => {
      if (!provider) createProvider({ ...rest, ...held });
      return { name: provider.name, capabilities: plain(sorted(provider.capabilities)), sent: plain(sent[0]), feed: feedProviderForSeat(seat) };
    });
    remove();
  }
  for (let i = 0; i < 100; i++) {
    const names = many(5, () => written(pick(SEATS)));
    const keys = [...new Set(many(9, () => pick([...SEATS, "Kimi"])))];
    const some = <T>(make: () => T) => Object.fromEntries([...new Set(many(4, () => pick(SEATS)))].map((seat) => [seat, make()]));
    const input: any = {
      pins: chance(0.3) ? pins() : [], names, credentials: Object.fromEntries(keys.map((k) => [k, credential()])),
      ...(chance(0.6) ? { models: some(() => pick(MODELS)) } : {}), ...(chance(0.6) ? { baseUrls: some(() => pick(URLS)) } : {}),
      ...(chance(0.4) ? { members: many(4, () => ({ seat: written(pick(SEATS)), ...(chance(0.5) ? { model: pick(MODELS) } : {}), ...(chance(0.3) ? { newcomer: chance(0.5) } : {}), ...(chance(0.3) ? { accountListedModel: true } : {}) })) } : {}),
    };
    const logs = await begin();
    fresh();
    const remove = installModelPins(input.pins);
    let answer: any;
    try {
      const chain: any = buildProviderChain(names, input.credentials, { models: input.models, baseUrls: input.baseUrls, members: input.members });
      answer = { name: chain.name, count: chain.providerCount, capabilities: plain(sorted(chain.capabilities)) };
    } catch (error) { answer = { threw: (error as Error).message }; }
    remove();
    const result = { ...answer, logs: logs() };
    out.case(`build ${i}`, "build", input, () => result);
  }
}

// ── The model selector ─────────────────────────────────────────────────────
async function selector(): Promise<void> {
  const models = ["a", "b", "x", "a-20251001", "opencode/a"];
  const seats = ["kimi", "claude", "opencode", ""];
  const choice = () => (chance(0.3) ? null : { seat: pick(seats), model: pick(models), newcomer: chance(0.3), accountListedModel: chance(0.3), why: pick(["better", "cheaper 😀", ""]) });
  for (let i = 0; i < 40; i++) {
    const runs = [{ chatId: "c" }, { chatId: "c", conversationId: "v" }, { chatId: "c", conversationId: "" }, { chatId: "c", taskRunId: "t1" }, { chatId: "c", taskRunId: "t1", delegated: true }, { chatId: "d", taskRunId: "", delegated: false }, null, null];
    const steps = many(30, () => {
      const op = pick(["ask", "ask", "ask", "ask", "failed", "failedHere", "assign", "assignment", "flood", "remove", "install", "members"]);
      const base = { op, run: pick(runs), unattended: chance(0.2), advance: pick([0, 0, 1000, 90_000_000]) };
      if (op === "ask") {
        return {
          ...base,
          request: {
            kind: pick(WORKLOAD_TYPES), seat: pick(seats),
            ...(chance(0.6) ? { model: pick([...models, ""]) } : {}), ...(chance(0.4) ? { role: pick(["worker", "unmeasured"]) } : {}),
            ...(chance(0.4) ? { identityKey: pick(["who", ""]) } : {}), ...(chance(0.2) ? { held: chance(0.5) } : {}),
            ...(chance(0.5) ? { trial: chance(0.9) } : {}), ...(chance(0.2) ? { ownRun: chance(0.7) } : {}),
            ...(chance(0.2) ? { task: { type: "analysis", complexity: "trivial", criticality: "low" } } : {}),
            ...(chance(0.2) ? { tier: pick(["cheap", "premium"]) } : {}), ...(chance(0.2) ? { vision: chance(0.5) } : {}),
          },
          manager: {
            builds: chance(0.93), provider: chance(0.8), ...(chance(0.2) ? { choosesModels: chance(0.5) } : {}),
            ...(chance(0.6) ? { active: pick([{}, { providerName: "kimi" }, { providerName: "kimi", model: "a", selectionMode: "x" }, { selectionMode: "strada-hard-pin" }, "throws"]) } : {}),
            ...(chance(0.6) ? { available: many(3, () => ({ name: pick(seats), ...(chance(0.8) ? { defaultModel: pick(models) } : {}) })) } : {}),
          },
          chooser: { choose: chance(0.05) ? "throws" : choice(), trial: chance(0.5) ? choice() : null, stands: chance(0.8), standing: { label: pick(["good", "unproven"]), n: int(40), price: pick(["unknown", 0, 1.25]) }, recordThrows: chance(0.05) },
          bare: chance(0.5),
        };
      }
      const pickOf = choice() ?? { seat: "kimi", model: "a", newcomer: false, accountListedModel: false, why: "w" };
      return { ...base, seat: pick(seats), model: pick(models), id: pick(["t1", "t2"]), pick: pickOf, seats: many(4, () => pick(seats)) };
    }, 5);
    const logs = await begin();
    let given: any;
    const seen: unknown[] = [];
    const recorded: unknown[] = [];
    const chooser: any = {
      choose: (r: any) => { seen.push(["choose", plain({ ...r, failed: r.failed && [...r.failed].sort(), allows: undefined })]); if (given.choose === "throws") throw new TypeError("no choice"); return given.choose ?? undefined; },
      trial: (r: any) => { seen.push(["trial", r.kind]); return given.trial ?? undefined; },
      standing: (r: any, m: any) => { seen.push(["standing", r.kind, r.role, m.seat, m.model]); return given.standing; },
      stands: (p: any, b: any) => { seen.push(["stands", plain(p), b.seat, b.model]); return given.stands; },
    };
    const make = () => new selection.ModelSelector(chooser, (d) => { recorded.push(plain(d)); if (given.recordThrows) throw new Error("no record"); }, () => now);
    let remove = selection.installModelSelector(make());
    const answers = steps.map((step: any) => {
      now += step.advance;
      const work = (): unknown => {
        switch (step.op) {
          case "ask": {
            given = step.chooser;
            const { manager } = step;
            const providers: any = {
              ...(manager.choosesModels !== undefined ? { choosesModels: manager.choosesModels } : {}),
              ...(manager.active ? { getActiveInfo: () => { if (manager.active === "throws") throw new Error("no info"); return manager.active; } } : {}),
              ...(manager.available ? { listAvailable: () => manager.available } : {}),
              ...(manager.builds ? { buildPickedProvider: (_p: unknown, _b: unknown, order: unknown) => (manager.provider ? { name: `built ${plain(order) ?? "in order"}` } : null) } : {}),
            };
            if (step.bare) return selection.substituteModel(providers, step.request) ?? null;
            const picked: any = selection.pickedProvider(providers, step.request, step.request.vision ? ["o"] : undefined);
            return picked ? { ...picked, provider: picked.provider.name } : null;
          }
          case "failed": return void selection.noteMemberFailed(step.seat, step.model) ?? null;
          case "failedHere": return selection.failedInConversation(step.seat, step.model);
          case "assign": return void selection.assignRun(step.id, { pick: step.pick, baseline: { seat: step.seat, model: step.model } }) ?? null;
          case "assignment": return selection.assignmentOf(step.id) ?? null;
          case "flood": for (let f = 0; f < 999; f++) selection.assignRun(`f${f}`, { pick: step.pick, baseline: { seat: step.seat, model: step.model } }); return null;
          case "remove": remove(); return selection.selectorInstalled();
          case "install": {
            const old = remove;
            remove = selection.installModelSelector(make());
            old();
            return selection.selectorInstalled();
          }
          default: return selection.pickedMembers(step.pick, { seat: step.seat, model: step.model }, step.seats);
        }
      };
      const run = () => withRunProvenance(step.unattended ? { runId: "r", unattended: true } : null, work);
      return plain(step.run ? withSelectionConversation(step.run, run) : run());
    });
    remove();
    const result = { answers, seen, recorded, logs: logs() };
    out.case(`selector ${i}`, "selector", { steps }, () => plain(result));
  }
}

// ── The call log, bare providers, who answered ─────────────────────────────
const TEXTS = ["ok", "", " \n", "\u00a0\ufeff", "\u200b", "<think>only this</think>", "<think>a</think> b", "\u0085", "😀"];
const response = (): any => ({
  text: pick(TEXTS), toolCalls: Array.from({ length: pick([0, 0, 2]) }, (_, i) => ({ id: `t${i}`, name: "n", input: {} })), stopReason: pick(["end_turn", "tool_use", "max_tokens"]),
  ...(chance(0.8) ? { usage: { inputTokens: pick([0, 12, 1e21]), outputTokens: 1.5, totalTokens: 3, ...(chance(0.5) ? { cacheReadInputTokens: pick([0, 7]) } : {}), ...(chance(0.4) ? { cacheReadField: pick(["cached", ""]) } : {}) } } : {}),
  ...(chance(0.4) ? { servedBy: { provider: pick(["kimi", ""]), ...(chance(0.6) ? { model: pick(["m", ""]) } : {}) } } : {}),
  ...(chance(0.2) ? { meta: { empty: chance(0.5) } } : {}),
});
async function replies(): Promise<void> {
  const parts = [undefined, null, "", "a😀", [TEXT("\ud83d")], { b: [1, null, "\n"] }, 5, true, "\ud83d"];
  const thrown = ["text", "", { reason: "gone", at: [1] }, [1, "a"], null, 5, -0, true, {}, "😀".repeat(601), `x${"😀".repeat(601)}`, { long: "é".repeat(1300) }];
  callLog.resetTurnPace();
  for (let i = 0; i < 80; i++) {
    const logs = await begin();
    const ago = pick([0, 1, 5, 17, 900, 0.5, -3]);
    const tools = chance(0.3) ? undefined : many(2, () => ({ name: pick(["t", "é"]), description: "d\n", input_schema: { type: "object" } }));
    const messages = chance(0.2) ? undefined : many(4, () => { const content = pick(parts); return content === undefined ? {} : { content }; });
    const outcome: any = chance(0.6) ? { response: response() } : chance(0.5) ? { error: fault() } : chance(0.9) ? { value: pick(thrown) } : {};
    const request = { ...(chance(0.8) ? { systemPrompt: pick(["", "s😀"]) } : {}), ...(messages ? { messages } : {}), ...(tools ? { tools } : {}), ...(chance(0.4) ? { turnContext: "ctx\ud83d" } : {}) };
    const input = { label: pick(["turn", "turn", "chat"]), provider: pick(["kimi", "Kimi (Moonshot)"]), ago, outcome, request, ...(chance(0.5) ? { extra: { chatId: "c", ms: "mine" } } : {}) };
    callLog.logProviderCall(input.label, { name: input.provider }, now - ago,
      outcome.error ? { error: errorOf(outcome.error) } : "value" in outcome ? { error: outcome.value } : outcome,
      ...(input.extra ? [{ ...callLog.turnRequestFields(request as any), ...input.extra }] : []) as any);
    const result = { fields: callLog.turnRequestFields(request as any), median: callLog.medianTurnMs() ?? null, logs: logs() };
    out.case(`log ${i}`, "log", input, () => plain(result));
  }
  for (let i = 0; i < 100; i++) {
    const logs = await begin();
    const health = fresh();
    const steps = many(5, () => ({ single: chance(0.5), chain: chance(0.05), advance: pick([0, 0, 400_000]), ...(chance(0.6) ? { error: fault() } : { response: response() }) }), 1);
    for (const step of steps as any[]) {
      now += step.advance;
      recordBareProviderOutcome(health, { name: "Kimi (Moonshot)", ...(step.chain ? { providerCount: 1 } : {}) } as any,
        step.error ? { error: errorOf(step.error) } : { response: step.response }, { isSingleProvider: step.single });
    }
    const result = { empty: (steps as any[]).map((s) => (s.response ? isEmptyProviderResponse(s.response) : null)), health: entries(health), episodes: health.getDownEpisodes("kimi"), logs: logs() };
    out.case(`outcome ${i}`, "outcome", { steps }, () => plain(result));
  }
  let at = 0;
  for (const modelId of [undefined, "", "m"]) for (const served of [undefined, { provider: "p" }, { provider: "p", model: "" }, { provider: "q" }, { provider: "q", model: "n" }, { provider: "" }]) {
    out.case(`served ${at++}`, "served", { providerName: "p", ...(modelId !== undefined ? { modelId } : {}), ...(served ? { served } : {}) }, () => plain(resolveServedIdentity({ providerName: "p", modelId }, served)));
  }
}

await overlaps();
await files();
await registry();
await selector();
await replies();
out.write();
process.exit(0);
