// Records unit W3-PRV1 at its public surface: results, thrown messages, log lines, and every call
// into a collaborator (fetch, spawn, spawnSync, the lookups, the database), in order.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-providers/W3-PRV1/record.ts \
//     rust/fixtures/sb-providers/W3-PRV1/cases.json
//
// `SB_SEED` draws other scenarios; `heldout.json` was made with one after the port.
import { createRequire, syncBuiltinESMExports } from "node:module";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const require = createRequire(import.meta.url);
const cp = require("node:child_process");
let syncScript: (command: string, args: string[], options: any) => any = () => ({ status: 1 });
cp.spawnSync = (command: string, args: string[], options: any) => syncScript(command, args, options);
syncBuiltinESMExports();

const Database = (await import("better-sqlite3")).default;
const src = "../../../../src";
const chat = await import(`${src}/agents/providers/chat-scope.js`);
const status = await import(`${src}/agents/providers/provider-error-status.js`);
const codex = await import(`${src}/agents/providers/codex-model-rejection.js`);
const effort = await import(`${src}/agents/providers/reasoning-effort-rejection.js`);
const pairing = await import(`${src}/agents/providers/tool-pairing.js`);
const catalog = await import(`${src}/agents/providers/claude-model-catalog.js`);
const facts = await import(`${src}/agents/providers/selection/model-facts.js`);
const shape = await import(`${src}/agents/providers/selection/model-shape.js`);
const served = await import(`${src}/agents/providers/selection/served-list.js`);
const credential = await import(`${src}/agents/providers/subscription-credential.js`);
const models = await import(`${src}/agents/providers/chatgpt-subscription-models.js`);
const openai = await import(`${src}/common/openai-subscription-auth.js`);
const claudeAuth = await import(`${src}/common/claude-subscription-auth.js`);
const claudeLogin = await import(`${src}/common/claude-cli-login.js`);
const codexLogin = await import(`${src}/common/openai-codex-login.js`);
const { createLogger } = await import(`${src}/utils/logger.js`);

const seed = Number(process.env.SB_SEED ?? 20260301);
const next = random(seed);
const int = (n: number): number => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => next() < p;
const some = <T>(items: readonly T[], max: number): T[] => Array.from({ length: int(max + 1) }, () => pick(items));
const out = recorder("sb-providers/W3-PRV1");

const T0 = 1_800_000_000_000;
let now = T0;
Date.now = () => now;

let trace: unknown[] = [];
const logger = createLogger("debug", join(tmpdir(), "record.log"));
for (const level of ["error", "warn", "info", "debug"] as const) {
  (logger as any)[level] = (message: string, meta?: object) => {
    trace.push(["log", level, message, meta === undefined ? undefined : JSON.parse(JSON.stringify(meta))]);
  };
}

const work = realpathSync(mkdtempSync(join(tmpdir(), "w3prv1-")));
let dirs = 0;
const freshDir = (): string => {
  const dir = join(work, `d${dirs++}`);
  mkdirSync(dir);
  return dir;
};
/** Folders of the recording machine never reach a case. */
const mask = <T>(value: T, dir: string): T => {
  if (typeof value === "string") return value.split(dir).join("<DIR>") as T;
  if (Array.isArray(value)) return value.map((v) => mask(v, dir)) as T;
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, mask(v, dir)])) as T;
  }
  return value;
};
// Not by way of JSON: a `NaN` among the inputs has to reach the original as one.
const unmask = (value: any, dir: string): any => {
  if (typeof value === "string") return value.split("<DIR>").join(dir);
  if (Array.isArray(value)) return value.map((item) => unmask(item, dir));
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, unmask(item, dir)]));
};
const attempt = (run: () => unknown): unknown => {
  try {
    return { ok: run() };
  } catch (error) {
    return { err: [(error as Error).name, (error as Error).message] };
  }
};
const settle = async (): Promise<void> => {
  for (let i = 0; i < 60; i++) await null;
};

// ─── pure leaves ─────────────────────────────────────────────────────────────

const messages = [
  "API error 400: model 'x' is not supported", "OpenCode API error 401: {\"error\":{\"type\":\"ModelError\"}}",
  "401 model foo does not exist", "(HTTP 404) no such model", "HTTP 529 overloaded", "400 bad request: reasoning_effort",
  "messages[503] is invalid", "API error 429: reasoning effort must be one of low, high", "UNSUPPORTED MODEL",
  "Bad Request: thinking is on and cannot be turned off; please use low, high, or max", "status 500 upstream",
  "API error 400: supported values are: 'high', 'medium'. retry", "API error 400: must be one of minimal;low",
  "400 The 'x' model is not supported when using Codex with a ChatGPT account.", "404: is not a valid model ID",
  "400 response_format is not supported by this model", "400 Invalid schema for response_format: additionalProperties",
  "API error 400: unknown parameter: output_config", "API error 400: structured outputs are unavailable", "",
  "4001 nothing", "error 40", "API error 4040", "model\nnot\nfound", "Error: ModelErrör", "ｍodel not supported",
  "API error 400: reasoning_effort: please  use MEDIUM or Low", "400 bad request thinking. cannot be disabled",
  "API error 400: json_schema must be one of json_object", "the model is not accepted by the CHATGPT/Codex subscription",
];
const names = ["claude", "anthropic", "openai", "deepseek", "Claude", ""];
const modelIds = [
  "claude-opus-5", "claude-sonnet-5-20260101", "claude-haiku-4-5", "claude-haiku-4-5-2025010", "claude-x",
  "claude-opus-4-8-12345678", "claude-opus-4-6-１2345678", "opencode/seed", "seed-free", "seed:FREE", "-20260101", "",
];
const providersNames = ["opencode", "opencode-go", "ollama", "LMStudio", "claude", "openai", "vllm", "İ"];

function pure(fn: string, args: unknown[]): void {
  const table: Record<string, () => unknown> = {
    httpStatus: () => status.httpStatusOf(args[0] === null ? new Error() : { status: args[0] }, args[1] as string),
    reports: () => status.reportsHttpStatus(args[0] === null ? "x" : { status: args[0] }, args[1] as string, args[2] as number[]),
    unsupported: () => status.MODEL_UNSUPPORTED_RE.test(args[0] as string),
    rejection: () => codex.codexModelRejectionMessage(args[0] as string, { status: args[1] as number | undefined, backendDetail: args[2] as string | undefined }),
    probeFailure: () => codex.codexSubscriptionProbeFailureMessage(),
    codexUnsupported: () => codex.CODEX_MODEL_UNSUPPORTED_RE.test(args[0] as string),
    rawCodex: () => codex.isRawCodexModelRejection(args[0] as string),
    isEffort: () => effort.isReasoningEffortRejection(args[0] as string),
    recover: () => effort.recoverReasoningEffort(args[0] as string, args[1] as any),
    listed: () => [catalog.isListedClaudeModel(args[0] as string), catalog.claudeMaxOutputTokens(args[0] as string)],
    constants: () => [catalog.CLAUDE_NONSTREAMING_MAX_TOKENS, catalog.CLAUDE_MODEL_CATALOG, codexLogin.CODEX_CLI_FALLBACK_VERSION, codex.RECOMMENDED_CODEX_MODEL, openai.OPENAI_CHATGPT_AUTH_DEFAULT_FILE, [...facts.LOCAL_PROVIDERS]],
    price: () => facts.evidencedPrice(args[0] as number | null | undefined, args[1] as string, args[2] as string),
    feedId: () => facts.feedModelId(args[0] as string, args[1] as string),
    sessionId: () => chat.chatSessionId(args[0] as string),
    modelList: () => served.parseModelList(args[0]),
    claudeModel: () => served.claudeServedModel(args[0]),
    hasOpenAi: () => credential.hasOpenAISubscriptionCredential(args[0] as any),
    hasClaude: () => credential.hasAnthropicSubscriptionCredential(args[0] as any),
    claims: () => openai.decodeJwtClaims(args[0] as string | null | undefined),
    expiry: () => openai.decodeJwtExpiryMs(args[0] as string),
    hints: () => [claudeLogin.getClaudeInstallHint(args[0] as any), codexLogin.getCodexInstallHint(args[0] as any)],
    names: () => [status.httpStatusOf(undefined, args[0] as string), shape.namesResponseFormat({ status: args[1], message: args[0] }), shape.namesResponseFormat(new Error(args[0] as string)), shape.isResponseFormatRejection(new Error(args[0] as string))],
  };
  out.case(`${fn}-${cases++}`, fn, args, table[fn]!);
}
let cases = 0;

pure("constants", []);
pure("probeFailure", []);
for (const platform of ["darwin", "linux", "win32"]) pure("hints", [platform]);
for (const m of messages) {
  pure("unsupported", [m]);
  pure("codexUnsupported", [m]);
  pure("rawCodex", [m]);
  pure("isEffort", [m]);
  pure("recover", [m, pick(["minimal", "low", "medium", "high"])]);
  pure("httpStatus", [pick([null, 0, 400, "400"]), m]);
  pure("names", [m, pick([undefined, 400, 500])]);
  pure("reports", [pick([null, null, 503, NaN]), m, pick([[503], [400, 401], [NaN], [], [500, 529]])]);
}
for (let i = 0; i < 12; i++) {
  pure("rejection", [pick(modelIds), pick([undefined, 400, 404]), pick([undefined, "", "Backend said no.", "x"])]);
  pure("price", [pick([undefined, null, 0, 3, -1, NaN]), pick(providersNames), pick(modelIds)]);
  pure("feedId", [pick(providersNames), pick(modelIds)]);
}
for (const id of modelIds) pure("listed", [id]);
for (const id of ["chat-a", "telegram-12345", "", "ü\ud800x", "a\u0000b", "🧪"]) pure("sessionId", [id]);

const junk = (): unknown => pick([undefined, null, 0, -1, 1, 7, 1e21, "", "x", "7", true, [], {}, [1, 2], NaN, Infinity]);
const obj = (keys: string[], value: () => unknown): Record<string, unknown> =>
  Object.fromEntries(keys.filter(() => chance(0.6)).map((k) => [k, value()]));
for (let i = 0; i < 60; i++) {
  const row = () => chance(0.15) ? junk() : obj(["id", "type", "created", "context_length", "context_window", "max_completion_tokens", "max_output_tokens", "status"], () => pick([junk(), "m-1", 5, 100_000, 1.5]));
  const rows = some([0, 1, 2], 3).map(row);
  pure("modelList", [pick([rows, { data: rows }, { data: junk() }, junk(), { object: "list" }])]);
  pure("claudeModel", [chance(0.1) ? junk() : obj(["id", "created_at", "max_input_tokens", "max_tokens", "lifecycle"], () => pick([junk(), "claude-new", "2026-01-01T00:00:00Z", "1970-01-01T00:00:00Z", "2026-05-01", "March 7, 2026", 200_000, "active", "deprecated", { toString: 1 }]))]);
}

const b64 = (value: string): string => Buffer.from(value).toString("base64url");
const claimValue = (): unknown => pick([-300, 30, 61, 3600, 1e12, 9e300, "soon", null]);
function jwt(expIn: unknown, extra: Record<string, unknown> = {}): string {
  const exp = typeof expIn === "number" ? Math.floor(now / 1000) + expIn : expIn;
  return `${b64('{"alg":"none"}')}.${b64(JSON.stringify(expIn === undefined ? extra : { exp, ...extra }))}.sig`;
}
for (let i = 0; i < 40; i++) {
  const good = jwt(claimValue(), pick([{}, { iss: "a" }, { sub: "🧪" }]));
  const [h, p, s] = good.split(".") as [string, string, string];
  const token = pick([
    good, `${h}.${p}`, `${h}.${p}==.${s}`, `${h}.${p.slice(0, 6)} \n!${p.slice(6)}.${s}`, `${h}.ł${p}.${s}`, `${h}.${p}=junk.${s}`,
    `${h}.${p.slice(0, -1)}.${s}`, "", "a", "a..b", ".e30", "x.W10.y", "x.MQ.y", "x.bnVsbA.y", `x.${b64('{"exp":1e400}')}.y`,
    `x.${Buffer.from('\ufeff{"exp":1}').toString("base64")}.y`, `x.${Buffer.from([0x7b, 0x22, 0xff, 0x22, 0x3a, 0x31, 0x7d]).toString("base64")}.y`,
    jwt(undefined, { a: 1 }),
  ]);
  pure("claims", [token]);
  pure("expiry", [token]);
}
pure("claims", [null]);
pure("claims", [undefined]);

for (let i = 0; i < 30; i++) {
  const config = obj(["apiKey", "anthropicAuthMode", "anthropicAuthToken", "openaiAuthMode", "openaiChatgptAuthFile", "openaiSubscriptionAccessToken", "openaiSubscriptionAccountId"],
    () => pick(["", "v", "claude-subscription", "chatgpt-subscription", "api-key", undefined]));
  pure("hasOpenAi", [config]);
  pure("hasClaude", [config]);
}

// ─── tool pairing ────────────────────────────────────────────────────────────

for (let i = 0; i < 80; i++) {
  const id = () => pick(["a", "b", "c"]);
  const block = () => pick([
    () => ({ type: "tool_result", tool_use_id: id(), content: pick(["ok", "", "found 3", "é\ud800"]), ...(chance(0.3) ? { is_error: chance(0.5) } : {}) }),
    () => ({ type: "text", text: pick(["note", ""]) }),
  ])();
  const history = Array.from({ length: int(7) }, () =>
    chance(0.45)
      ? { role: "assistant", content: pick(["", "hm"]), ...(chance(0.7) ? { tool_calls: some([0], 3).map(() => ({ id: id(), name: "file_read", input: { path: "a.cs" } })) } : {}) }
      : { role: "user", content: chance(0.4) ? pick(["", "go"]) : some([0], 4).map(block) });
  out.case(`pairing-${i}`, "pairing", history, () => pairing.repairConversationToolPairing(history as any));
}

// ─── claude auth status ──────────────────────────────────────────────────────

for (let i = 0; i < 60; i++) {
  const stdout = () => pick([
    "", "null", "7", "[]", "\"x\"", "not json", "{}", JSON.stringify({ loggedIn: pick([true, false, "true", 1]), authMethod: pick(["claude.ai", "api", 7, null]), subscriptionType: pick(["max", "pro", 3, undefined]) }),
  ]);
  const spawn = pick([
    { status: 0, stdout: stdout() }, { status: 0, stdout: stdout() }, { status: 1, stdout: "" },
    { status: null, stdout: "", error: { code: "ETIMEDOUT", message: "spawnSync claude ETIMEDOUT" } },
    { status: null, stdout: null, error: { code: "ENOENT", message: "spawnSync claude ENOENT" } },
  ]);
  const input = {
    authToken: pick([undefined, undefined, undefined, "", "  ", " tok-1\n", "\u00a0t\ufeff"]),
    env: pick([{}, {}, { ANTHROPIC_AUTH_TOKEN: " env-tok " }, { ANTHROPIC_AUTH_TOKEN: "  " }]),
    platform: pick(["linux", "darwin", "win32"]),
    spawn,
  };
  out.case(`claudeAuth-${i}`, "claudeAuth", input, () => {
    const calls: unknown[] = [];
    syncScript = (command, args, options) => {
      calls.push([command, args, options]);
      return spawn;
    };
    return { result: attempt(() => claudeAuth.inspectClaudeSubscriptionAuth({ authToken: input.authToken, env: input.env, platform: input.platform as any })), calls };
  });
}

// ─── CLI availability and version ────────────────────────────────────────────

for (let i = 0; i < 16; i++) {
  const input = { platform: pick(["linux", "win32", "darwin"]), result: pick([{ status: 0 }, { status: 1 }, { status: null }, "throws"]) };
  out.case(`available-${i}`, "available", input, () => {
    const calls: unknown[] = [];
    const fake = (command: string, args: string[], options: any) => {
      calls.push([command, args, options]);
      if (input.result === "throws") throw new Error("ENOENT");
      return input.result;
    };
    return [claudeLogin.isClaudeCliAvailable(fake as never, input.platform as any), codexLogin.isCodexCliAvailable(fake as never, input.platform as any), calls];
  });
}

for (let i = 0; i < 40; i++) {
  const dir = freshDir();
  const depth = int(9);
  const nest = Array.from({ length: depth }, (_, at) => `n${at}`);
  mkdirSync(join(dir, ...nest), { recursive: true });
  const bin = [...nest, "codex"].join("/");
  writeFileSync(join(dir, bin), "");
  const link = chance(0.3);
  if (link) symlinkSync(join(dir, bin), join(dir, "shim"));
  const packages = chance(0.85)
    ? [{ up: int(Math.min(depth, 7) + 1), text: pick(['{"version":"1.2.3"}', '{"version":""}', '{"version":7}', "{}", "null", "[]", "bad", '{"version":"0.9.0-β"}']) }]
    : [];
  for (const p of packages) writeFileSync(join(dir, ...nest.slice(0, depth - Math.min(p.up, depth)), "package.json"), p.text);
  const path = join(dir, link ? "shim" : bin);
  const located = pick([
    { status: 0, stdout: `${path}\n` }, { status: 0, stdout: `  ${path}  \r\n/other\n` }, { status: 0, stdout: path }, { status: 1, stdout: "" },
    { status: 0, stdout: "" }, { status: 0, stdout: "\n/x" }, { status: 0, stdout: `${dir}/missing\n` }, { status: 0 },
  ]);
  const input = { depth, link, packages, located: mask(located, dir), again: chance(0.3), force: chance(0.5) };
  out.case(`cliVersion-${i}`, "cliVersion", input, () => {
    const calls: unknown[] = [];
    const fake = (command: string, args: string[], options: any) => {
      calls.push([command, args, options]);
      return located;
    };
    const first = codexLogin.resolveCodexCliVersion(fake as never, true);
    const second = input.again ? codexLogin.resolveCodexCliVersion((() => ({ status: 1 })) as never, input.force) : null;
    return mask([first, second, calls], dir);
  });
}

// ─── the CLI logins ──────────────────────────────────────────────────────────

const realSetTimeout = globalThis.setTimeout;
const realClearTimeout = globalThis.clearTimeout;
const authUrl = "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455";
const outputs = [
  "Starting local login server on http://localhost:1455.\n", "navigate to:\n\n", `${authUrl}\n`, `${authUrl}).`, "https://claude.ai/oauth?code=abc", " \"https://claude.ai/x\" ",
  "http://127.0.0.1:1/cb ", "http://[::1]:5/ ", "http://0.0.0.0/ ", "http://0x7f.1/ ", "HTTP://LOCALHOST/ ", "http://ex ample", "http:// ", "https://[bad ",
  "see <https://example.org/a.>; ok", "Error: Address already in use (os error 48)\n", "é🧪 ", "\n", "   ", "https://example.com:99999/ ", "https://xn--/ ",
  "x*8000", "🧪*9000", "y*16370",
];
/** `c*n` stands for `c` repeated, so that a long chunk stays short in the fixture. */
const long = (text: string): string => text.replace(/^(.+)\*(\d+)$/u, (_, c, n) => c.repeat(Number(n)));
async function login(name: string, which: "claude" | "codex", steps: any[]): Promise<void> {
  await out.caseAsync(name, "login", { which, steps }, async () => {
    const events: unknown[] = [];
    const timers: { at: number; fn: () => void; id: number; live: boolean }[] = [];
    let clock = 0;
    globalThis.setTimeout = ((fn: () => void, ms: number) => {
      const timer = { at: clock + ms, fn, id: timers.length, live: true, unref: () => undefined };
      timers.push(timer);
      return timer;
    }) as never;
    globalThis.clearTimeout = ((timer: any) => {
      if (timer) timer.live = false;
    }) as never;
    (which === "claude" ? claudeLogin.__resetClaudeLoginState : codexLogin.__resetCodexLoginState)();
    const children: { emit: (event: string, ...args: any[]) => void }[] = [];
    const spawnFn = (throws: boolean) => (command: string, args: string[], options: any) => {
      events.push(["spawn", command, args, options]);
      if (throws) throw new Error("spawn EACCES");
      const listeners: Record<string, ((...a: any[]) => void)[]> = {};
      const n = children.length;
      const on = (key: string) => (event: string, fn: (...a: any[]) => void) => (listeners[`${key}${event}`] ??= []).push(fn);
      const stream = (key: string) => ({
        on: on(key),
        removeAllListeners: (event: string) => {
          events.push(["remove", n, key, event]);
          delete listeners[`${key}${event}`];
        },
      });
      children.push({ emit: (event, ...a) => [...(listeners[event] ?? [])].forEach((fn) => fn(...a)) });
      return { stdout: stream("stdout"), stderr: stream("stderr"), on: on(""), unref: () => events.push(["unref", n]) };
    };
    try {
      let starts = 0;
      for (const step of steps) {
        if (step.op === "start") {
          const n = starts++;
          const start = which === "claude" ? claudeLogin.startClaudeLogin : codexLogin.startCodexLogin;
          void start({
            spawnFn: spawnFn(step.throws) as never,
            isAvailable: () => (events.push(["available"]), step.available),
            graceMs: step.graceMs,
            nowMs: step.nowMs,
            platform: step.platform,
          }).then((result) => events.push(["resolved", n, result]));
        } else if (step.op === "data") {
          children[step.child]?.emit(`${step.stream}data`, Buffer.from(long(step.text)).subarray(step.from, step.to));
        } else if (step.op === "exit") {
          children[step.child]?.emit("exit", step.code, null);
        } else if (step.op === "error") {
          children[step.child]?.emit("error", new Error(step.message));
        } else if (step.op === "advance") {
          clock += step.ms;
          for (const timer of [...timers].sort((a, b) => a.at - b.at || a.id - b.id)) {
            if (timer.live && timer.at <= clock) {
              timer.live = false;
              timer.fn();
              await settle();
            }
          }
        }
        await settle();
      }
    } finally {
      globalThis.setTimeout = realSetTimeout;
      globalThis.clearTimeout = realClearTimeout;
    }
    return events;
  });
}
const data = (child: number, stream: string, text: string, cut: number) => {
  const length = Buffer.byteLength(long(text));
  const at = int(length + 1);
  return { op: "data", child, stream, text, from: cut === 2 ? at : 0, to: cut === 1 ? at : length };
};
for (let i = 0; i < 160; i++) {
  const which = pick(["claude", "codex"] as const);
  const platform = pick(["linux", "darwin", "win32"]);
  const start = () => ({ op: "start", available: chance(0.9), throws: chance(0.08), graceMs: pick([50, 4000]), nowMs: pick([1000, 2000, 301_000, 700_000]), platform });
  const steps: any[] = [start()];
  const length = 1 + int(9);
  for (let s = 0; s < length; s++) {
    const child = int(2);
    steps.push(pick([
      () => data(child, pick(["stdout", "stderr"]), pick(outputs), pick([0, 1, 2])),
      () => data(child, "stderr", pick(outputs.slice(0, 16)), 0),
      () => data(child, "stdout", pick(outputs.slice(0, 16)), 0),
      () => ({ op: "exit", child, code: pick([0, 1, 2, null]) }),
      () => ({ op: "error", child, message: "spawn claude ENOENT" }),
      () => ({ op: "advance", ms: pick([10, 60, 5000]) }),
      start,
    ])());
  }
  await login(`login-${i}`, which, steps);
}

// ─── the ChatGPT auth file ───────────────────────────────────────────────────

const issuers = [undefined, "", "https://auth.openai.com", "https://auth.openai.com///", "HTTPS://AUTH0.OpenAI.com/", "http://attacker.invalid", 7, "https://auth.openai.com.evil", "https://auth.openaİ.com"];
const audiences = [undefined, null, "app_a", "other", ["x", "app_b", "app_c"], [1, "app_d"], [], 5, ""];
const claims = () => ({ iss: pick(issuers), client_id: pick([undefined, "", "app_c1", 9]), aud: pick(audiences) });
const fileText = (): string | null => {
  if (chance(0.06)) return null;
  if (chance(0.14)) return pick(["", "{ bad", "null", "7", "\"s\"", "[]", "{}", '{"tokens":null}', '{"tokens":[]}', '{"tokens":"x"}', "\ufeff{}"]);
  const tokens: Record<string, unknown> = {};
  if (chance(0.92)) tokens["access_token"] = chance(0.9) ? jwt(pick([-300, -300, -300, 30, 3600, undefined, 1e12]), claims()) : pick(["", "opaque", 7, ["a"], {}, null, true]);
  if (chance(0.5)) tokens["id_token"] = chance(0.9) ? jwt(10, claims()) : pick(["", 3]);
  if (chance(0.92)) tokens["account_id"] = chance(0.85) ? "acct" : pick(["", null, 0, 12, { a: 1 }, ["p", null, "q"], true, { toString: "x" }]);
  if (chance(0.85)) tokens["refresh_token"] = chance(0.92) ? "rt_1" : pick(["", 5, null]);
  const body: Record<string, unknown> = chance(0.5) ? { OPENAI_API_KEY: null, tokens, last_refresh: "2026-01-01T00:00:00.000Z" } : { "2": 1, tokens, extra: [1.5, "é\ud800"] };
  return JSON.stringify(body, null, pick([0, 2]));
};
const reply = () => pick<any>([
  { status: 200, ok: true, json: { access_token: jwt(3600, claims()) } },
  { status: 200, ok: true, json: { access_token: jwt(3600), refresh_token: "rt_2", id_token: "id_2" } },
  { status: 200, ok: true, json: { access_token: jwt(3600), refresh_token: "rt_1", id_token: "" } },
  { status: 200, ok: true, json: { access_token: jwt(-900) } },
  { status: 200, ok: true, json: pick([null, 5, {}, { access_token: "" }, { access_token: 5, refresh_token: 6, id_token: {} }, []]) },
  { status: 200, ok: true, jsonThrows: "Unexpected token" },
  { status: pick([400, 401, 500]), ok: false, json: {} },
  { throws: "getaddrinfo ENOTFOUND auth.openai.com" },
]);

async function openaiCase(name: string, input: any): Promise<void> {
  const dir = freshDir();
  const concrete = unmask(input, dir);
  const file = join(dir, "auth.json");
  const state = () => {
    const entries = readdirSync(dir).sort();
    return entries.map((entry) => {
      const info = statSync(join(dir, entry));
      return info.isDirectory() ? [entry, "dir"] : [entry, (info.mode & 0o777).toString(8), [...readFileSync(join(dir, entry))].length, readFileSync(join(dir, entry), "utf8")];
    });
  };
  await out.caseAsync(name, "openai", input, async () => {
    const events: unknown[] = [];
    now = T0;
    if (concrete.file !== null) writeFileSync(file, concrete.file, { mode: 0o644 });
    if (concrete.tmpIsDir) mkdirSync(`${file}.strada-refresh-tmp`);
    if (concrete.fileIsDir) mkdirSync(file);
    const waiting: (() => void)[] = [];
    const replies = [...concrete.replies];
    const fetchImpl = (url: string, init: any) => {
      events.push(["fetch", url, init.method, Object.entries(init.headers), init.body]);
      const r = replies.length > 1 ? replies.shift() : replies[0];
      return new Promise((resolve, reject) => {
        waiting.push(() => {
          if (r.throws) return reject(new Error(r.throws));
          resolve({ ok: r.ok, status: r.status, json: async () => {
            events.push(["json"]);
            if (r.jsonThrows) throw new SyntaxError(r.jsonThrows);
            return r.json;
          } });
        });
      });
    };
    const done = (tag: string) => [
      (value: any) => events.push([tag, "ok", value]),
      (error: any) => events.push([tag, "err", error.name, error.message]),
    ] as const;
    let call = 0;
    let written = "";
    /** The folder, when it changed. */
    const files = () => {
      const held = state();
      if (JSON.stringify(held) !== written) events.push(["files", held]);
      written = JSON.stringify(held);
    };
    for (const step of concrete.steps) {
      const options = { ...step.options };
      const tag = `${step.op}${call++}`;
      if (step.op === "inspect") events.push([tag, attempt(() => openai.inspectOpenAiSubscriptionAuth(options))]);
      else if (step.op === "ensure") void openai.ensureOpenAiSubscriptionAuth({ ...options, fetchImpl: fetchImpl as never }).then(...done(tag));
      else if (step.op === "refresh") void openai.refreshOpenAiSubscriptionToken({ ...options, fetchImpl: fetchImpl as never }).then(...done(tag));
      else if (step.op === "answer") waiting.shift()?.();
      else if (step.op === "secret") events.push([tag, attempt(() => credential.seatCredentialSecret(step.name, step.credential, step.apiKey))]);
      await settle();
      files();
    }
    while (waiting.length > 0) {
      waiting.shift()!();
      await settle();
    }
    files();
    return mask(events, dir);
  });
}

const env = { HOME: "<DIR>" };
for (let i = 0; i < 160; i++) {
  const options = () => ({
    authFile: pick(["<DIR>/auth.json", "<DIR>/auth.json", "<DIR>/auth.json", "~/auth.json", "<DIR>/none.json"]),
    env,
    ...(chance(0.8) ? { nowMs: pick([T0, T0, T0 + 4_000_000, 8.7e15]) } : {}),
    ...(chance(0.2) ? { graceMs: pick([0, 3_600_000, NaN, -1e9]) } : {}),
    ...(chance(0.12) ? { accessToken: pick(["", jwt(-300), jwt(3600), "opaque"]) } : {}),
    ...(chance(0.12) ? { accountId: pick(["", "acct-given"]) } : {}),
  });
  const steps = Array.from({ length: 1 + int(5) }, () => pick<() => any>([
    () => ({ op: "inspect", options: options() }),
    () => ({ op: "ensure", options: options() }),
    () => ({ op: "ensure", options: options() }),
    () => ({ op: "refresh", options: options() }),
    () => ({ op: "answer" }),
  ])());
  if (chance(0.25)) steps.push({ op: "ensure", options: { authFile: "<DIR>/auth.json", env } }, { op: "ensure", options: { authFile: "<DIR>/auth.json", env } }, { op: "answer" }, { op: "refresh", options: { authFile: "<DIR>/auth.json", env } });
  await openaiCase(`openai-${i}`, { file: fileText(), replies: [reply(), reply()], steps, tmpIsDir: chance(0.05), fileIsDir: false });
}
await openaiCase("openai-directory", { file: null, fileIsDir: true, replies: [reply()], steps: [{ op: "inspect", options: { authFile: "<DIR>/auth.json", env } }, { op: "refresh", options: { authFile: "<DIR>/auth.json", env } }] });

// The seat secret reads the default auth file of the process: its home is the recording's.
for (let i = 0; i < 40; i++) {
  const credentials = obj(["apiKey", "anthropicAuthMode", "anthropicAuthToken", "openaiAuthMode", "openaiSubscriptionAccessToken", "openaiSubscriptionAccountId"],
    () => pick(["", "v", "claude-subscription", "chatgpt-subscription", jwt(3600), jwt(-9)]));
  credentials["openaiChatgptAuthFile"] = "<DIR>/auth.json";
  await openaiCase(`secret-${i}`, {
    file: fileText(), replies: [reply()],
    steps: [{ op: "secret", name: pick(names), credential: chance(0.9) ? credentials : undefined, apiKey: pick([undefined, "", "sk-1"]) }],
  });
}

// ─── the models cache ────────────────────────────────────────────────────────

for (let i = 0; i < 40; i++) {
  const content = pick<string | null>([
    null, "{ bad", "null", "7", "[]", "{}", '{"models":null}', '{"models":{}}', '{"models":"ab"}', '{"models":[]}', '{"models":[null,1,"s",{}]}',
    JSON.stringify({ models: some([{ slug: "b" }, { slug: "a" }, { slug: "" }, { slug: 3 }, { slug: "é\ud800" }, null], 6) }),
    JSON.stringify({ models: some([{ slug: "codex-a" }, { slug: "codex-b" }], 4) }),
  ]);
  const dir = freshDir();
  if (content !== null) writeFileSync(join(dir, "models_cache.json"), content);
  out.case(`models-${i}`, "models", { content }, () => mask(attempt(() => models.readCodexCacheModels(join(dir, "auth.json"))), dir));
}

// ─── model facts ─────────────────────────────────────────────────────────────

const factModels = ["m1", "m2", "opencode/m1", "m\u0000x"];
const factProviders = ["claude", "opencode", "openai"];
const fact = () => obj(["contextWindow", "maxOutputTokens", "inputPricePerMillion", "outputPricePerMillion", "supportsVision", "supportsToolCalling", "supportsThinking", "reasoningEfforts", "releaseDate", "status"], () => undefined);
const factValue: Record<string, () => unknown> = {
  contextWindow: () => pick([8000, 200_000, 1.5]), maxOutputTokens: () => pick([0, 4096]), inputPricePerMillion: () => pick([0, 0.25, 3]), outputPricePerMillion: () => pick([0, 15]),
  supportsVision: () => chance(0.5), supportsToolCalling: () => chance(0.5), supportsThinking: () => chance(0.5), reasoningEfforts: () => pick([[], ["low", "high"]]),
  releaseDate: () => pick(["2026-01-01", ""]), status: () => pick(["beta", "deprecated"]),
};
const factRow = () => {
  const row: any = { feedProvider: pick(factProviders), model: pick(factModels) };
  for (const key of Object.keys(fact())) row[key] = factValue[key]!();
  return row;
};
const corrupt = [
  "INSERT INTO model_facts (source, feed_provider, model, reasoning_efforts) VALUES ('litellm','claude','m1','nope')",
  "INSERT INTO model_facts (source, feed_provider, model, reasoning_efforts, context_window) VALUES ('other','claude','m1','[]',5)",
  "INSERT INTO model_facts (source, feed_provider, model, supports_vision, reasoning_efforts) VALUES ('models.dev','openai','m2',7,'\"low\"')",
  "INSERT INTO model_facts (source, feed_provider, model, context_window, max_output_tokens) VALUES ('litellm','openai','m2',100,'lots')",
  "DELETE FROM model_facts",
  "CREATE TRIGGER refuse BEFORE INSERT ON model_facts WHEN NEW.model = 'm2' BEGIN SELECT RAISE(ABORT, 'refused row'); END",
  "DROP TRIGGER IF EXISTS refuse",
];
for (let i = 0; i < 60; i++) {
  const steps = Array.from({ length: 2 + int(10) }, () => pick<() => any>([
    () => ({ op: "attach" }),
    () => ({ op: "attach" }),
    () => ({ op: "replace", source: pick(["models.dev", "litellm"]), rows: some([0], 4).map(factRow) }),
    () => ({ op: "replace", source: pick(["models.dev", "litellm"]), rows: some([0], 4).map(factRow) }),
    () => ({ op: "get", provider: pick(factProviders), model: pick(factModels) }),
    () => ({ op: "get", provider: pick(factProviders), model: pick(factModels) }),
    () => ({ op: "sql", sql: pick(corrupt) }),
    () => ({ op: "detach" }),
    () => ({ op: "reopen" }),
  ])());
  const dir = freshDir();
  out.case(`facts-${i}`, "facts", steps, () => {
    const db = new Database(join(dir, "f.db"));
    let store = new facts.ModelFactsStore();
    const events: unknown[] = [];
    trace = events;
    for (const step of steps) {
      if (step.op === "attach") events.push(attempt(() => store.attach(db)));
      else if (step.op === "replace") events.push(attempt(() => store.replace(step.source, step.rows)));
      else if (step.op === "get") events.push(["get", store.get(step.provider, step.model) ?? null]);
      else if (step.op === "sql") events.push(attempt(() => void db.exec(step.sql)));
      else if (step.op === "detach") store.detach();
      else if (step.op === "reopen") store = new facts.ModelFactsStore();
      events.push(["state", store.isEmpty, attempt(() => db.prepare("SELECT * FROM model_facts").all())]);
    }
    db.close();
    trace = [];
    return events;
  });
}

// ─── model shape ─────────────────────────────────────────────────────────────

const efforts = [undefined, [], ["low"], ["high", "minimal"], "low-high", "", null, 0];
const shapeFacts = () => chance(0.3) ? undefined : obj(["contextWindow", "maxOutputTokens", "supportsVision", "reasoningEfforts", "releaseDate", "structuredOutput"], () => undefined);
const stated = () => {
  const value = shapeFacts() as any;
  if (value === undefined) return undefined;
  for (const key of Object.keys(value)) {
    value[key] = key === "reasoningEfforts" ? pick(efforts) : key === "supportsVision" || key === "structuredOutput" ? chance(0.5) : key === "releaseDate" ? "2026-01-01" : pick([1, 4000, 64_000, 2_000_000, NaN]);
  }
  return value;
};
const caps = () => ({
  maxTokens: pick([4096, 8192, NaN]), streaming: chance(0.5), structuredStreaming: chance(0.5), toolCalling: chance(0.7), vision: chance(0.6), systemPrompt: chance(0.8),
  ...(chance(0.6) ? { contextWindow: pick([0, 32_000, 1_000_000]) } : {}),
  ...(chance(0.5) ? { thinkingSupported: chance(0.5) } : {}),
  ...(chance(0.5) ? { structuredOutput: chance(0.5) } : {}),
  ...(chance(0.6) ? { reasoningEffort: pick(["minimal", "low", "high"]) } : {}),
  ...(chance(0.4) ? { specialFeatures: some(["a", "b", "c"], 3) } : {}),
});
for (let i = 0; i < 150; i++) {
  const seats = ["s1", "s2"];
  const step = () => pick<() => any>([
    () => ({ op: "lookup", table: Object.fromEntries(seats.map((s) => [s, stated()]).filter(([, v]) => v !== undefined)) }),
    () => ({ op: "limits", table: Object.fromEntries(seats.map((s) => [s, stated()]).filter(([, v]) => v !== undefined)) }),
    () => ({ op: "probed", table: Object.fromEntries(seats.map((s) => [s, pick([true, false, undefined])]).filter(([, v]) => v !== undefined)) }),
    () => ({ op: "remove", which: int(6) }),
    () => ({ op: "provider", declared: caps() }),
    () => ({ op: "overlay", provider: int(3), seat: pick(seats), capFromFacts: chance(0.4) }),
    () => ({ op: "overlay", provider: int(3), seat: pick(seats), capFromFacts: chance(0.4) }),
    () => ({ op: "assign", provider: int(3), declared: caps() }),
    () => ({ op: "force", provider: int(3) }),
    () => ({ op: "refused", provider: int(3) }),
    () => ({ op: "chain", provider: int(3), members: some([0, 1, 2], 3) }),
    () => ({ op: "read", provider: int(3) }),
    () => ({ op: "shape", declared: caps(), facts: stated() ?? null, capFromFacts: chance(0.5), probed: pick([true, false, null]) }),
  ])();
  const steps = [...Array.from({ length: 3 }, () => ({ op: "provider", declared: caps() })), ...Array.from({ length: 4 + int(14) }, step)];
  // NaN and the like must reach the replay as they were drawn.
  out.case(`shape-${i}`, "shape", steps, () => {
    const events: unknown[] = [];
    const providers: any[] = [];
    const removers: (() => void)[] = [];
    removers.push(shape.installModelShapeLookup(() => undefined), shape.installServedLimits(() => undefined), shape.installProbedShape(() => undefined, () => undefined));
    for (const remove of removers.splice(0)) remove();
    for (const s of steps) {
      events.push(attempt(() => {
        const provider = providers[s.provider];
        switch (s.op) {
          case "lookup": removers.push(shape.installModelShapeLookup((seat, model) => (events.push(["lookup", seat, model]), s.table[seat]))); return;
          case "limits": removers.push(shape.installServedLimits((seat, model) => (events.push(["limits", seat, model]), s.table[seat]))); return;
          case "probed": removers.push(shape.installProbedShape((seat, model) => (events.push(["probed", seat, model]), s.table[seat]), (seat, model) => events.push(["onRefused", seat, model]))); return;
          case "remove": removers[s.which]?.(); return;
          case "provider": providers.push({ capabilities: s.declared }); return;
          case "overlay": if (provider) shape.overlayModelShape(provider, s.seat, `${s.seat}-model`, s.capFromFacts); return;
          case "assign": if (provider) provider.capabilities = s.declared; return;
          case "force": if (provider) shape.forceResponseFormat(provider); return;
          case "refused": if (provider) { events.push(["was", shape.wasResponseFormatRefused(provider)]); shape.noteResponseFormatRefused(provider); events.push(["was", shape.wasResponseFormatRefused(provider)]); } return;
          // A chain is not its own member here: it would read itself for ever.
          case "chain": if (provider) { const chainObject = { capabilities: provider.capabilities }; shape.chainCapabilities(chainObject, s.members.map((m: number) => providers[m])); providers[s.provider] = chainObject; } return;
          case "read": return provider?.capabilities;
          case "shape": return shape.shapeCapabilities(s.declared, s.facts ?? undefined, s.capFromFacts, s.probed ?? undefined);
          default: return;
        }
      }));
    }
    for (const remove of removers) remove();
    return events;
  });
}

// ─── served lists ────────────────────────────────────────────────────────────

for (let i = 0; i < 80; i++) {
  const seats = ["a", "b", "c", "d"].slice(0, int(5));
  const plan = Object.fromEntries(seats.map((seat) => [seat, {
    due: chance(0.85),
    provider: pick(["ok", "ok", "ok", "ok", "none", "noList", "throws"]),
    result: pick<any>([{ models: ["m1", "m2"] }, { models: [] }, { fail: "503 down" }, { models: ["z"] }]),
    ticks: int(5),
  }]));
  await out.caseAsync(`served-${i}`, "served", { seats, plan }, async () => {
    const events: unknown[] = [];
    trace = events;
    const result = await served.loadServedLists(
      seats,
      (seat) => {
        events.push(["providerFor", seat]);
        const p = plan[seat]!;
        if (p.provider === "throws") throw new Error(`no seat ${seat}`);
        if (p.provider === "none") return null;
        if (p.provider === "noList") return {};
        return {
          listServedModels: async () => {
            events.push(["list", seat]);
            for (let t = 0; t < p.ticks; t++) await null;
            events.push(["listed", seat]);
            if (p.result.fail) throw new Error(p.result.fail);
            return p.result.models.map((id: string) => ({ id }));
          },
        };
      },
      (seat) => (events.push(["isDue", seat]), plan[seat]!.due),
    );
    trace = [];
    return [events, result];
  });
}

// ─── chat scope ──────────────────────────────────────────────────────────────

const storages = [new chat.ChatScopedStorage<any>(), new chat.ChatScopedStorage<any>()];
for (let i = 0; i < 30; i++) {
  const node = (depth: number): any => ({
    kind: pick(["scope", "scope", "store0", "store1"]),
    chat: pick(["a", "b", ""]),
    inner: depth < 3 ? some([0], 2).map(() => node(depth + 1)) : [],
  });
  const tree = [node(0), node(0)];
  out.case(`chatScope-${i}`, "chatScope", tree, () => {
    const events: unknown[] = [];
    const look = () => events.push([chat.currentChatId() ?? null, storages[0]!.getStore()?.chatId ?? null, storages[1]!.getStore()?.chatId ?? null]);
    const walk = (n: any) => {
      const inside = () => {
        look();
        n.inner.forEach(walk);
        look();
      };
      if (n.kind === "scope") chat.withChatScope(n.chat, inside);
      else storages[n.kind === "store0" ? 0 : 1]!.run({ chatId: n.chat }, inside);
    };
    tree.forEach(walk);
    look();
    return events;
  });
}

out.write();
