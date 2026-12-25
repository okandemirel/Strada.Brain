// Records what the files of unit W2-NET do in the original. `sb-net/tests/w2_net_replay.rs` runs
// the same cases on the port.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-net/record.ts \
//     rust/fixtures/sb-net/cases.json
//
// SB_SEED draws other random inputs: `heldout.json` was made with one after the port.
// Time is virtual: `setTimeout` and `Date.now` are the script's, `Math.random` is each case's
// own list, `fetch` answers from the case, and `dns.lookup` from a table.
import dnsPromises from "node:dns/promises";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

const seed = Number(process.env.SB_SEED ?? 20261225);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => rand() < p;
const draw = (items: readonly string[], most: number, between = ""): string =>
  Array.from({ length: int(most) + 1 }, () => pick(items)).join(between);

// ── The virtual clock ──────────────────────────────────────────────────────
const realSetImmediate = setImmediate;
const T0 = Date.UTC(2030, 0, 1);
let now = T0;
let serial = 0;
let timers: Array<{ at: number; id: number; fn: () => void }> = [];
(globalThis as any).setTimeout = (fn: () => void, ms?: number) => {
  const after = Number(ms) >= 1 && Number(ms) <= 2147483647 ? Math.trunc(Number(ms)) : 1;
  const timer = { at: now + after, id: ++serial, fn, unref() {}, ref() {} };
  timers.push(timer);
  return timer;
};
(globalThis as any).clearTimeout = (timer: any) => {
  timers = timers.filter((t) => t !== timer);
};
Date.now = () => now;
const tick = () => new Promise<void>((resolve) => realSetImmediate(resolve));
/** Runs timers until `done` says so or nothing is left. */
async function drive(done: () => boolean, limit = 4000): Promise<void> {
  for (let i = 0; i < limit; i++) {
    await tick();
    await tick();
    if (done() || timers.length === 0) return;
    timers.sort((a, b) => a.at - b.at || a.id - b.id);
    const next = timers.shift()!;
    now = Math.max(now, next.at);
    next.fn();
  }
  throw new Error("the case did not end");
}

// ── The stubbed world ──────────────────────────────────────────────────────
let dns: Record<string, Array<{ address: string; family: number }> | { code: string }> = {};
let trace: any[] = [];
(dnsPromises as any).lookup = async (host: string) => {
  trace.push(["lookup", host]);
  const found = dns[host];
  if (!found) throw Object.assign(new Error(`getaddrinfo ENOTFOUND ${host}`), { code: "ENOTFOUND" });
  if (!Array.isArray(found)) {
    throw Object.assign(new Error(`getaddrinfo ${found.code} ${host}`), { code: found.code });
  }
  return found;
};
syncBuiltinESMExports();

const require = createRequire(import.meta.url);
const undici = require("undici");
let pinned: (url: string, init: any) => Promise<any> = async () => {
  throw new Error("no response");
};
class FakeAgent {
  close(): Promise<void> {
    trace.push(["close"]);
    return Promise.resolve();
  }
  destroy(): Promise<void> {
    trace.push(["destroy"]);
    return Promise.resolve();
  }
}
undici.Agent = FakeAgent;
undici.fetch = (url: string, init: any) => pinned(url, init);

const { createLogger, getLogger, getLogRingBuffer } = await import("../../../src/utils/logger.js");
const realWrite = process.stdout.write.bind(process.stdout);
createLogger("debug", path.join(tmpdir(), "sb-net.log"));
const quiet = () => {
  process.stdout.write = (() => true) as any;
};
const loud = () => {
  process.stdout.write = realWrite;
};
let marks = 0;
const mark = (): string => {
  const text = `--- case ${++marks}`;
  getLogger().error(text);
  return text;
};
const logged = (from: string): any[] => {
  const ring = getLogRingBuffer();
  const at = ring.findIndex((entry) => entry.message === from);
  return ring.slice(at + 1).map((e) => [e.level, e.message, e.meta ?? null]);
};

const retry = await import("../../../src/common/fetch-with-retry.js");
const proxy = await import("../../../src/common/env-proxy.js");
const media = await import("../../../src/utils/media-processor.js");

const record = recorder("sb-net/W2-NET");
let n = 0;
const add = (op: string, input: unknown, call: () => unknown): void =>
  record.case(`${op} ${++n}`, op, input, call);
const addAsync = async (op: string, input: unknown, call: () => Promise<unknown>): Promise<void> => {
  quiet();
  try {
    await record.caseAsync(`${op} ${++n}`, op, input, call);
  } finally {
    loud();
  }
};
const json = (value: unknown) => JSON.parse(JSON.stringify(value ?? null));

// ── Reset durations ────────────────────────────────────────────────────────
for (const ms of [0, -1, 1, 499, 500, 59_499, 59_500, 3_599_499, 3_600_000, 5_430_000, 86_400_000,
  137_700_000, 172_799_499, 172_800_000, 604_800_000, 1e15, NaN, Infinity]) {
  add("format", { ms }, () => retry.formatResetDuration(ms));
}
for (let i = 0; i < 40; i++) {
  const ms = rand() * pick([1e3, 1e5, 1e7, 1e9]);
  add("format", { ms }, () => retry.formatResetDuration(ms));
}
for (const text of ["", "(resets in ~1h)", "(RESETS IN ~2D)", "(resets in ~0m)", "(resets in soon)",
  "x (resets in ~12s) y (resets in ~1h)", "(resets in ~١h)", "(reſets in ~1h)", "(resets in ~007m)",
  "(resets in 3h)", `(resets in ~${"9".repeat(400)}d)`]) {
  add("parse_reset", { text }, () => retry.parseResetDurationMs(text));
}

// ── describeThrown ─────────────────────────────────────────────────────────
const scalar = () => pick<any>(["", "x", "é".repeat(200), "[object Object]", 0, -61, 1.5, true, null]);
function drawError(depth: number): any {
  if (chance(0.25)) return { kind: "value", value: chance(0.5) ? scalar() : drawObject(depth) };
  const spec: any = { kind: "error", name: pick(["Error", "TypeError", "AbortError"]), message: pick(["", "fetch failed", "boom ".repeat(70)]) };
  if (chance(0.4)) spec.code = pick(["ECONNREFUSED", 20, ""]);
  if (chance(0.2)) spec.errno = pick([-111, 0]);
  if (chance(0.2)) spec.syscall = pick(["connect", "getaddrinfo"]);
  if (chance(0.2)) spec.hostname = "a.test";
  if (depth < 4 && chance(0.4)) spec.cause = drawError(depth + 1);
  return spec;
}
function drawObject(depth: number): any {
  const out: any = {};
  for (const key of ["code", "errno", "syscall", "hostname", "kind", "cause"]) {
    if (!chance(0.25)) continue;
    out[key] = key === "cause" && depth < 3 ? drawObject(depth + 1) : scalar();
  }
  return out;
}
function makeError(spec: any): any {
  if (spec.kind === "value") return spec.value;
  const e: any = new Error(spec.message, spec.cause ? { cause: makeError(spec.cause) } : undefined);
  Object.defineProperty(e, "name", { value: spec.name, enumerable: false });
  for (const key of ["code", "errno", "syscall", "hostname"]) {
    if (spec[key] !== undefined) Object.defineProperty(e, key, { value: spec[key], enumerable: false });
  }
  return e;
}
for (let i = 0; i < 300; i++) {
  const spec = drawError(0);
  add("describe", spec, () => retry.describeThrown(makeError(spec)));
}
for (const value of [undefined, null, "", 0, {}, [], [1, "a"], { a: 1 }, { blob: "x".repeat(400) }, { cause: null }]) {
  add("describe", { kind: "value", value }, () => retry.describeThrown(value));
}

// ── The retry loop and the limiter ─────────────────────────────────────────
const bodies = () =>
  pick([
    "", "nope", "x".repeat(2000), "é😀".repeat(400), '{"error":{"message":"Weekly usage limit reached. Resets in 3 days"}}',
    '{"type":"usage_limit_reached","resets_in_seconds":5640}', '{"resets_in_seconds": 580320,"limitName":"x"}',
    "insufficient balance\nmore", "\r\n \r\n  quota exceeded  \r\n", '{"message":"   "} quota',
    "﻿quota", "resets_in_seconds", "a".repeat(495) + '"resets_in_seconds":999999',
  ]);
const headersOf = () => {
  const headers: Array<[string, string]> = [];
  if (chance(0.5)) headers.push([pick(["retry-after", "Retry-After"]), pick(["0", "1", "0.5", "2.5s", "60", "181", "279094", "-1", "soon", " 3 ", "1e9", ""])]);
  if (chance(0.3)) headers.push(["x-ratelimit-remaining-requests", "0"]);
  if (chance(0.2)) headers.push(["x-concurrency-limit", "3"]);
  if (chance(0.2)) headers.push(["authorization", "Bearer invented"]);
  if (chance(0.1)) headers.push(["x-ratelimit-reset-tokens", "6m0s"]);
  return headers;
};
const outcome = (): any => {
  const roll = rand();
  if (roll < 0.22) return { kind: "reject", error: pick<any>([
    { kind: "error", name: "TypeError", message: "fetch failed" },
    { kind: "error", name: "TypeError", message: "fetch failed", cause: { kind: "error", name: "Error", message: "connect ECONNREFUSED 127.0.0.1:443", code: "ECONNREFUSED" } },
    { kind: "error", name: "AbortError", message: "gone" },
    { kind: "error", name: "Error", message: "request Aborted by peer" },
    { kind: "error", name: "Error", message: "unaborted" },
    { kind: "value", value: "socket hang up" },
    { kind: "value", value: { code: "EPIPE" } },
  ]) };
  const status = pick([200, 200, 201, 204, 400, 401, 404, 429, 429, 429, 500, 502, 503, 529, 302]);
  const chunks = status === 204 ? null : pick([[], [bodies()], [bodies()], ["ab", "cd"], ["a", "b", "c"]]);
  return { kind: "response", status, headers: headersOf(), chunks, delay: pick([0, 0, 0, 5, 2000]), bodyError: chance(0.05) };
};

function response(spec: any): Response {
  let body: any = null;
  if (spec.chunks !== null) {
    const chunks = [...spec.chunks] as string[];
    body = new ReadableStream<Uint8Array>({
      pull(controller) {
        const next = chunks.shift();
        if (next !== undefined) controller.enqueue(new TextEncoder().encode(next));
        else if (spec.bodyError) controller.error(new TypeError("terminated"));
        else controller.close();
      },
    });
  }
  return new Response(body, { status: spec.status, headers: spec.headers });
}
const thrownOf = (error: any) =>
  error instanceof Error
    ? [error.name, error.message, (error as any).provider ?? null, (error as any).retryAfterMs ?? null]
    : ["value", json(error), null, null];
const reasonOf = (abort: any) => (abort.reason === null ? undefined : abort.reason);

let providers = 0;
async function scenario(spec: any): Promise<unknown> {
  retry.__resetProviderConcurrency();
  now = T0;
  timers = [];
  trace = [];
  if (spec.cap !== undefined) retry.configureProviderConcurrency(spec.cap);
  const from = mark();
  const events: any[] = [];
  const at = () => now - T0;
  let open = 0;
  const bodiesHeld: Response[] = [];
  // One global `fetch` for every call: the URL says whose attempt it is.
  const sends = new Map<string, (url: string, init: RequestInit) => Promise<Response>>();
  (globalThis as any).fetch = (url: string, init: RequestInit) => sends.get(url)!(url, init);
  for (const [id, call] of spec.calls.entries()) {
    const controller = new AbortController();
    const outcomes = [...call.outcomes];
    const randoms = [...call.random];
    let attempts = 0;
    const send = (_url: string, init: RequestInit): Promise<Response> => {
      events.push([at(), id, "send", ++attempts, init.signal ? init.signal.aborted : null]);
      const next = outcomes.shift() ?? { kind: "response", status: 200, headers: [], chunks: ["z"], delay: 0 };
      Math.random = () => randoms.shift() ?? 0.5;
      return new Promise((resolve, reject) => {
        const answer = () =>
          next.kind === "reject" ? reject(makeError(next.error)) : resolve(response(next));
        if (next.delay) setTimeout(answer, next.delay);
        else answer();
      });
    };
    const opts: any = { ...call.opts, callerName: call.provider };
    opts.onBackoff = (info: any) => events.push([at(), id, "backoff", info.status, info.delayMs, json(info.rateLimit)]);
    if (call.retryOn !== undefined) opts.isRetryableStatus = (status: number, headers: Headers) => {
      events.push([at(), id, "ask", status, headers.get("retry-after")]);
      return call.retryOn.includes(status);
    };
    const init: RequestInit = {};
    if (call.signalIn === "opts") opts.signal = controller.signal;
    if (call.signalIn === "init") init.signal = controller.signal;
    if (call.abort) {
      if (call.abort.at === 0) controller.abort(reasonOf(call.abort));
      else setTimeout(() => {
        events.push([at(), id, "abort"]);
        controller.abort(reasonOf(call.abort));
      }, call.abort.at);
    }
    const start = () => {
      let result: Promise<Response>;
      const url = `https://p.test/${id}`;
      sends.set(url, send);
      if (call.attemptsOnly) result = retry.retryHttpAttempts(url, init, send, opts);
      else result = retry.fetchWithRetry(url, init, opts);
      return result.then(
        async (res) => {
          events.push([at(), id, "resolved", res.status, res.ok, res.body !== null]);
          const consume = async () => {
            try {
              if (call.consume === "text") events.push([at(), id, "text", await res.text()]);
              else if (call.consume === "cancel") await res.body?.cancel();
              else if (call.consume === "one") {
                const reader = res.body!.getReader();
                const read = await reader.read();
                events.push([at(), id, "chunk", read.done, read.value ? new TextDecoder().decode(read.value) : null]);
                bodiesHeld.push(res);
              } else bodiesHeld.push(res);
              events.push([at(), id, "consumed"]);
            } catch (error) {
              events.push([at(), id, "consume-failed", ...thrownOf(error)]);
            }
            open--;
          };
          if (call.consumeAfter) setTimeout(consume, call.consumeAfter);
          else await consume();
        },
        (error) => {
          events.push([at(), id, "rejected", ...thrownOf(error)]);
          open--;
        },
      );
    };
    open++;
    if (call.startAt) setTimeout(start, call.startAt);
    else void start();
    await tick();
  }
  await drive(() => open === 0);
  // By time, then call: each call's own order stays. How two calls interleave inside one
  // millisecond counts the ticks of Node's own streams over the stubbed body. The log keeps
  // the whole order.
  events.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  return { events, logs: logged(from) };
}

async function retryCase(spec: any): Promise<void> {
  await addAsync("retry", spec, () => scenario(spec));
}

const oneCall = (): any => {
  const call: any = {
    provider: `P${++providers % 3}`,
    outcomes: Array.from({ length: int(5) }, outcome),
    random: Array.from({ length: 12 }, () => int(1000) / 1000),
    consume: pick(["text", "text", "cancel", "one", "none"]),
    opts: {},
  };
  if (chance(0.3)) call.opts.maxRetries = pick([0, 1, 2, 5, -1, 1.5]);
  if (chance(0.3)) call.opts.networkMaxRetries = pick([0, 1, 3]);
  if (chance(0.2)) call.opts.networkMaxDelayMs = pick([0, 700, 2000]);
  if (chance(0.3)) call.opts.baseDelayMs = pick([0, 1, 100, 1000]);
  if (chance(0.3)) call.opts.maxDelayMs = pick([0, 1000, 5000]);
  if (chance(0.15)) call.opts.returnFinalResponse = true;
  if (chance(0.15)) call.retryOn = pick([[429], [400, 500], []]);
  if (chance(0.35)) {
    call.signalIn = pick(["opts", "init"]);
    if (chance(0.7)) call.abort = { at: pick([0, 3, 300, 800, 1500, 3000]), reason: pick<any>([null, "why", { kind: "user-cancel" }, { kind: "hard-timeout", scope: "task" }]) };
  }
  if (chance(0.15)) call.attemptsOnly = true;
  return call;
};
// One call at a time.
for (let i = 0; i < 350; i++) await retryCase({ calls: [oneCall()] });
// Several calls over one provider: the queue, the hand-over of permits, an abort in the queue.
for (let i = 0; i < 150; i++) {
  const calls = Array.from({ length: 2 + int(4) }, () => {
    const call = oneCall();
    call.provider = pick(["A", "A", "A", "B"]);
    call.consume = pick(["text", "cancel", "text", "one", "none"]);
    call.consumeAfter = pick([0, 0, 50, 1200, 2500]);
    call.startAt = pick([0, 0, 0, 10, 1100]);
    return call;
  });
  await retryCase({ cap: pick([undefined, 1, 1, 2, 0.5, 2.9]), calls });
}
for (const cap of [1, 2]) {
  await retryCase({ cap, calls: [1, 2, 3].map(() => ({
    provider: "Q", outcomes: [{ kind: "response", status: 200, headers: [], chunks: ["a"], delay: 0 }],
    random: [], consume: "text", consumeAfter: 3000, opts: {},
  })) });
}

// ── The proxy environment ──────────────────────────────────────────────────
const NAMES = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "NO_PROXY", "no_proxy", "NODE_USE_ENV_PROXY"];
const PROXIES = ["", "  ", "proxy.corp", "10.0.0.1:3128", "http://p:3128", "https://p", "HTTP://P/", "http://u:p%40ss@p:8080",
  "http://user@", "http://:pw@p", "http://%zz@p", "http://[not-an-address", "socks5://s:1080", "socks://s", "socks4://s",
  "ftp://a", "ws://p", "http://p/path", "http://p/?q=1", "http://p/#f", "http://p?", "socks5://p/x", "http:p", "http:////p",
  "//p", "http://p:65536", "http://a b", "http://[::1]:5", "ſ://x", "a+b.c-d://p"];
const NOPROXY = ["", " ", "*", "corp.local, .internal,localhost", "::1,fd00::5,[fe80::1]:8080", "a.test:80,,b.test", "*.x.test,X.TEST.",
  "127.0.0.1,fe80::1%eth0, ::ffff:1.2.3.4", "a b c", "éxample.test"];
const drawEnv = () => {
  const env: Record<string, string> = {};
  for (const name of NAMES) {
    if (!chance(name === "NODE_USE_ENV_PROXY" ? 0.08 : 0.3)) continue;
    env[name] = name.toLowerCase() === "no_proxy" ? pick(NOPROXY) : name === "NODE_USE_ENV_PROXY" ? pick(["1", " ", ""]) : pick(PROXIES);
  }
  return env;
};
const captured = (run: (logger: any) => void) => {
  const lines: unknown[] = [];
  run({
    info: (message: string, meta: unknown) => lines.push(["info", message, json(meta)]),
    warn: (message: string, meta: unknown) => lines.push(["warn", message, json(meta)]),
  });
  return lines;
};
const http = require("node:http");
const envCase = (env: Record<string, string>): void => {
  add("env", { env }, () => {
    const settings = proxy.envProxySettings(env);
    // Node's own installer decides; undone at once.
    const agents = { http: http.globalAgent };
    const restore = http.setGlobalProxyFromEnv;
    let undo: (() => void) | undefined;
    http.setGlobalProxyFromEnv = (value: any) => (undo = restore(value));
    let installed;
    try {
      installed = proxy.installEnvProxy(env);
    } finally {
      undo?.();
      http.setGlobalProxyFromEnv = restore;
      http.globalAgent = agents.http;
    }
    return { settings: json(settings), installed: json(installed), report: captured((l) => proxy.reportEnvProxy(installed, l)), agent: proxy.envProxyAgent(env) !== undefined };
  });
};
for (let i = 0; i < 500; i++) envCase(drawEnv());
for (const url of [...PROXIES, "http://user:s3cret@proxy.corp:8080/path", "https://p:443", "socks5://u@h:1", "file:///x", "data:x"]) {
  add("describe_proxy", { url }, () => proxy.describeProxy(url));
}
for (const kind of ["installed", "unrouted", "invalid", "none", "node"]) {
  for (const refused of [undefined, { variable: "HTTP_PROXY", proxy: "socks5://user:x@sock:1080", reason: "UND_ERR_INVALID_ARG" }, { variable: "HTTPS_PROXY", proxy: "nope", reason: "URIError" }]) {
    const setup: any = { kind, noProxy: "localhost", httpsProxy: "http://u:p@h:1", reason: "ERR_PROXY_INVALID_CONFIG", ...(refused ? { refused } : {}) };
    add("report", { setup: json(setup) }, () => captured((l) => proxy.reportEnvProxy(setup, l)).map((line: any) => {
      if (line[2]?.node) line[2].node = "v26.15.0";
      return line;
    }));
  }
}

// ── Media ──────────────────────────────────────────────────────────────────
const MIMES = ["image/jpeg", "IMAGE/PNG; charset=x", " image/gif ", "image/webp", "video/mp4", "video/webm", "video/quicktime",
  "audio/mpeg", "audio/ogg", "audio/wav", "audio/webm", "audio/mp4", "application/pdf", "text/plain", "text/csv",
  "text/html", "image/svg+xml", "", " ", ";x", "constructor", "__proto__", "toString", "İMAGE/PNG", "Kmage/x", "﻿image/png "];
const sizes = [0, 1, 10 * 1024 * 1024, 10 * 1024 * 1024 + 1, 20 * 1024 * 1024 + 1, 25 * 1024 * 1024 + 600000, 50 * 1024 * 1024 + 1, 1e12, -1, 1.5];
for (let i = 0; i < 200; i++) {
  const input = { mimeType: chance(0.1) ? undefined : pick(MIMES), size: chance(0.1) ? undefined : pick(sizes), type: pick(["image", "video", "audio", "document", "other"]) };
  add("validate", input, () => media.validateMediaAttachment(input));
}
const BYTES = [[], [0xff, 0xd8, 0xff], [0xff, 0xd8], [0x89, 0x50, 0x4e, 0x47, 1], [0x47, 0x49, 0x46, 0x38], [0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x45, 0x42, 0x50],
  [0x52, 0x49, 0x46, 0x46, 0, 0, 0, 0, 0x57, 0x45, 0x42], [0, 0, 0, 0x20, 0x66, 0x74, 0x79, 0x70], [0x25, 0x50, 0x44, 0x46], [1, 2, 3]];
for (const mime of MIMES) {
  for (let i = 0; i < 3; i++) {
    const data = pick(BYTES);
    add("magic", { data, mime }, () => media.validateMagicBytes(Buffer.from(data), mime));
  }
  add("mime", { mime }, () => ({
    normalized: media.normalizeMimeType(mime) ?? null,
    vision: media.isVisionCompatible(mime),
    kind: media.mimeToAttachmentType(mime),
    source: media.toBase64ImageSource(Buffer.from([1, 2, 255, 0]), mime),
  }));
}

const HOSTS = ["example.com", "EXAMPLE.com.", "localhost", "localhost.", "a.localhost", "metadata.google.internal", "api.telegram.org",
  "files.slack.com", "cdn.discordapp.com", "media.discordapp.net", "8.8.8.8", "127.0.0.1", "2130706433", "0x7f.1", "017700000001", "10.1.2.3",
  "100.64.0.1", "169.254.169.254", "192.0.0.1", "198.18.0.1", "224.0.0.1", "[::1]", "[2606:4700::1111]", "[::ffff:127.0.0.1]", "%31%32%37.0.0.1",
  "ｌｏｃａｌｈｏｓｔ", "127。0。0。1", "xn--nxasmq6b.test", "", "a..b", "1.2.3.4.5", "0.0.0.0", "172.15.0.1", "172.32.0.1", "192.167.1.1", "user@10.0.0.1"];
const drawHost = () => {
  if (chance(0.6)) return pick(HOSTS);
  if (chance(0.5)) return `${int(256)}.${int(256)}.${int(256)}.${int(256)}`;
  return `${draw(["0", "1", "127", "10", "0x", "a", "z", "256"], 3)}.${draw(["0", "1", "test", "local", "8"], 2, ".")}`;
};
const drawUrl = () => `${pick(["https", "https", "https", "http", "ftp", "file", "data"])}://${drawHost()}${pick(["", ":443", ":80", ":99999", ":8443"])}${pick(["/a.jpg", "/bot123:AAx/a.jpg", "/bot/a", "//bot//a", "/x/bot1/bot2/y", "?q", ""])}`;
for (let i = 0; i < 700; i++) {
  const url = chance(0.02) ? pick(["", "not a url", "https://", "/relative"]) : drawUrl();
  add("safe", { url }, () => media.isUrlSafeToFetch(url));
}

const ADDRESSES = ["93.184.216.34", "8.8.4.4", "10.0.0.5", "127.0.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "192.168.1.1",
  "::1", "fe80::1", "fc00::1", "2606:4700::1111", "::ffff:10.0.0.1", "::ffff:8.8.8.8", "64:ff9b::a00:1", "2002:a00:1::", "::", "ff02::1", "not-an-address"];
const drawAnswer = () => {
  if (chance(0.06)) return { code: pick(["ENOTFOUND", "EAI_AGAIN"]) };
  return Array.from({ length: chance(0.05) ? 0 : 1 + int(2) }, () => {
    const address = pick(ADDRESSES);
    return { address, family: address.includes(":") ? 6 : 4 };
  });
};
const bodySpec = () =>
  pick<any>([
    { chunks: [[255, 216, 255]] }, { chunks: [] }, { chunks: [[1], [2, 3]] }, { chunks: null }, { chunks: [[1]], error: "terminated" },
    { chunks: [[1]], stall: true }, { repeat: { size: 1 << 20, times: 50 } }, { repeat: { size: 1 << 20, times: 51 } },
  ]);
async function download(spec: any): Promise<unknown> {
  now = T0;
  timers = [];
  trace = [];
  dns = spec.dns;
  const from = mark();
  pinned = async (url: string, init: any) => {
    trace.push(["fetch", url, init.method, json(init.headers), init.redirect, at()]);
    const reply = spec.reply;
    if (reply.reject) throw makeError(reply.reject);
    if (reply.hang) {
      return new Promise((_, reject) => init.signal.addEventListener("abort", () => reject(init.signal.reason)));
    }
    let body: any = null;
    const source = reply.body;
    const chunks: Uint8Array[] = source.repeat
      ? Array.from({ length: source.repeat.times }, () => new Uint8Array(source.repeat.size))
      : (source.chunks ?? []).map((c: number[]) => new Uint8Array(c));
    if (source.repeat || source.chunks) {
      body = new ReadableStream<Uint8Array>({
        start(controller) {
          init.signal.addEventListener("abort", () => {
            try {
              controller.error(init.signal.reason);
            } catch {
              // Already closed.
            }
          });
        },
        pull(controller) {
          const next = chunks.shift();
          if (next) controller.enqueue(next);
          else if (source.error) controller.error(new TypeError(source.error));
          else if (!source.stall) controller.close();
          else return new Promise<void>(() => undefined);
          return undefined;
        },
      });
    }
    return {
      ok: reply.status >= 200 && reply.status < 300,
      status: reply.status,
      headers: new Headers(reply.headers),
      body,
      arrayBuffer: async () => new ArrayBuffer(0),
    };
  };
  const at = () => now - T0;
  let settled = false;
  let result: any;
  let failure: unknown;
  void media.downloadMedia(spec.url, spec.headers ? { headers: spec.headers } : undefined).then(
    (value) => {
      settled = true;
      result = value === null ? null : [value.mimeType, value.size, value.size < 32 ? [...value.data] : null];
    },
    (error) => {
      settled = true;
      failure = error;
    },
  );
  await drive(() => settled);
  if (failure) throw failure;
  return { result: result ?? null, at: now - T0, trace, logs: logged(from) };
}
const drawDownload = () => {
  const url = chance(0.8) ? `https://${pick(["ok.test", "example.com", "api.telegram.org", "8.8.8.8", "in.test"])}${pick(["/a.jpg", "/bot99:zz/a.jpg"])}` : drawUrl();
  const host = (() => {
    try {
      return new URL(url).hostname;
    } catch {
      return "ok.test";
    }
  })();
  const headers: Array<[string, string]> = [];
  if (chance(0.7)) headers.push(["content-type", pick(["image/jpeg", "image/png; q=1", "", " ;x", "TEXT/Plain ; y", "a, b"])]);
  if (chance(0.3)) headers.push(["content-length", pick(["5", String(60 * 1024 * 1024), "52428800", "52428801", "abc", "-1", "60000000x", " 70000000"])]);
  if (chance(0.2)) headers.push(["location", pick(["https://ok.test/b", "http://127.0.0.1/", "", "http://[", "/rel"])]);
  const reply = chance(0.07)
    ? { reject: { kind: "error", name: "TypeError", message: pick(["fetch failed", "Network error"]) } }
    : chance(0.05)
      ? { hang: true }
      : { status: pick([200, 200, 200, 200, 204, 302, 404, 500, 101]), headers, body: chance(0.05) ? bodySpec() : pick<any>([{ chunks: [[255, 216, 255]] }, { chunks: [] }, { chunks: [[1], [2, 3]] }, { chunks: null }, { chunks: [[1]], error: "terminated" }, { chunks: [[1]], stall: true }]) };
  const spec: any = { url, dns: { [host]: chance(0.7) ? [{ address: "93.184.216.34", family: 4 }] : drawAnswer() }, reply };
  if (chance(0.2)) spec.headers = { Authorization: "Bearer invented", "X-A": "1" };
  return spec;
};
for (let i = 0; i < 500; i++) {
  const spec = drawDownload();
  await addAsync("download", spec, () => download(spec));
}
for (const body of [{ repeat: { size: 1 << 20, times: 50 } }, { repeat: { size: 1 << 20, times: 51 } }]) {
  const spec = { url: "https://ok.test/big", dns: { "ok.test": [{ address: "8.8.8.8", family: 4 }] }, reply: { status: 200, headers: [], body } };
  await addAsync("download", spec, () => download(spec));
}

// ── Values the lists above do not hold; last, so that the cases before keep their draws ────
for (const bad of ["http://p\n:1", "http://p\r:1", "http://p\t:1", "http://p\u2028:1", "http://u\n:p@h:1", "socks5://p/\n?", "ftp://a"]) {
  envCase({ HTTPS_PROXY: bad });
  envCase({ HTTP_PROXY: bad, HTTPS_PROXY: "http://%zz@p" });
  envCase({ HTTP_PROXY: "http://q:1", HTTPS_PROXY: bad });
}
for (const reason of [{ kind: "provider-stall", scope: "call" }, { kind: "budget-exhausted", resource: "cost" }, { kind: "verdict-stop", cause: "health" },
  { kind: "parent-cancelled", rootCause: { kind: "user-cancel" } }, ""]) {
  await retryCase({ calls: [{ provider: "R", outcomes: [{ kind: "response", status: 503, headers: [["retry-after", "20"]], chunks: ["a"], delay: 0 }],
    random: [], consume: "text", opts: {}, signalIn: "opts", abort: { at: 1500, reason } }] });
}

for (const spec of [{ kind: "error", name: "Error", message: "half \ud83d", code: "\ude00" }, { kind: "error", name: "Error", message: "a" + "\u{1F600}".repeat(200) },
  { kind: "value", value: { code: "\ud83d", errno: "\ude00" } }]) {
  add("describe", spec, () => retry.describeThrown(makeError(spec)));
}

record.write();
