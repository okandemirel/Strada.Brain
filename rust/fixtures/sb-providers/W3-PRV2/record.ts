// Records unit W3-PRV2: for every vendor client, the bytes it puts on the wire, what it makes of
// the answers, the chunks it reports, its log lines and its backoffs. The server is on 127.0.0.1;
// `rust/crates/sb-providers/tests/w3_prv2_wire.rs` runs the same cases on the port.
//
// It listens, so it is not run through `record.mjs`, which refuses that. It cuts the network off
// itself, down to the loopback. Run with an empty environment, from the repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-providers/W3-PRV2/record.ts \
//     rust/fixtures/sb-providers/W3-PRV2/cases.json
//
// SB_SET=checks runs the hand-written cases of `checks.ts` in their place (`checks.json`).
// SB_SEED draws other scenarios; `heldout.json` was made with one after the port.
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { random } from "../../../crates/sb-replay/node/recorder.mjs";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";
import { checks, type Piece, type Reply } from "./checks.js";

/* eslint-disable @typescript-eslint/no-explicit-any */

const work = mkdtempSync(join(tmpdir(), "w3prv2-"));
// The ChatGPT backend client asks the installed codex for its version.
writeFileSync(join(work, "codex"), "#!/bin/sh\necho 'codex-cli 0.150.0'\n");
chmodSync(join(work, "codex"), 0o755);
process.env.PATH = `${work}${delimiter}${process.env.PATH}`;
process.env.CODEX_HOME = work;

const seed = Number(process.env.SB_SEED ?? 20261225);
const rand = random(seed);
const int = (n: number): number => Math.floor(rand() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number): boolean => rand() < p;
const many = <T>(max: number, make: (i: number) => T, min = 0): T[] => Array.from({ length: min + int(max - min + 1) }, (_, i) => make(i));

// ── The server ─────────────────────────────────────────────────────────────
let replies: Reply[] = [];
let served = 0;
let seen: Array<{ method: string; target: string; headers: Array<[string, string]>; body: string }> = [];

const bytesOf = (piece: Exclude<Piece, { waitMs: number }>): Buffer =>
  typeof piece === "string" ? Buffer.from(piece, "utf8")
  : "hex" in piece ? Buffer.from(piece.hex, "hex")
  : Buffer.from(piece.fill.repeat(piece.times), "utf8");

const server = http.createServer((request, response) => {
  const body: Buffer[] = [];
  request.on("data", (chunk) => body.push(chunk));
  request.on("end", async () => {
    const headers: Array<[string, string]> = [];
    for (let i = 0; i < request.rawHeaders.length; i += 2) headers.push([request.rawHeaders[i]!.toLowerCase(), request.rawHeaders[i + 1]!]);
    seen.push({ method: request.method!, target: request.url!, headers, body: Buffer.concat(body).toString("utf8") });
    const reply = replies[Math.min(served++, replies.length - 1)]!;
    if (reply.delayMs) await new Promise((resolve) => setTimeout(resolve, reply.delayMs));
    if (response.destroyed) return;
    if (reply.nothing) return void request.socket.destroy();
    response.writeHead(reply.status ?? 200, reply.headers ?? { "content-type": "application/json" });
    response.flushHeaders();
    for (const chunk of reply.chunks) {
      if (typeof chunk === "object" && "waitMs" in chunk) {
        await new Promise((resolve) => setTimeout(resolve, chunk.waitMs));
        continue;
      }
      response.write(bytesOf(chunk));
      await new Promise((resolve) => setTimeout(resolve, 3));
    }
    if (reply.broken) response.socket!.destroy();
    else response.end();
  });
});
const listen = server.listen.bind(server);
const port: number = await new Promise((resolve) => listen(0, "127.0.0.1", () => resolve((server.address() as any).port)));
const origin = `http://127.0.0.1:${port}`;
fence((what: string) => new Error(`sb-replay: no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");

// The hosts the originals name for themselves go to the server too.
const realFetch = globalThis.fetch;
globalThis.fetch = ((input: any, init?: any) =>
  realFetch(String(input).replace(/^https:\/\/(chatgpt\.com|auth\.openai\.com)/u, origin), init)) as typeof fetch;
process.env.ANTHROPIC_BASE_URL = origin;

const src = "../../../../src";
const providers = `${src}/agents/providers`;
const { createLogger } = await import(`${src}/utils/logger.js`);
const logger = createLogger("debug", join(work, "record.log"));
let logs: unknown[] = [];
for (const level of ["error", "warn", "info", "debug"] as const) {
  (logger as any)[level] = (message: string, meta?: object) => {
    logs.push([level, message, meta === undefined ? null : JSON.parse(JSON.stringify(meta))]);
  };
}
const { withChatScope } = await import(`${providers}/chat-scope.js`);
const load = async (file: string, name: string): Promise<any> => (await import(`${providers}/${file}.js`))[name];
const classes: Record<string, any> = {
  claude: await load("claude", "ClaudeProvider"),
  openai: await load("openai", "OpenAIProvider"),
  gemini: await load("gemini", "GeminiProvider"),
  deepseek: await load("deepseek", "DeepSeekProvider"),
  kimi: await load("kimi", "KimiProvider"),
  minimax: await load("minimax", "MiniMaxProvider"),
  ollama: await load("ollama", "OllamaProvider"),
  groq: await load("groq", "GroqProvider"),
  mistral: await load("mistral", "MistralProvider"),
  together: await load("together", "TogetherProvider"),
  fireworks: await load("fireworks", "FireworksProvider"),
  openrouter: await load("openrouter", "OpenRouterProvider"),
  opencode: await load("opencode", "OpencodeProvider"),
  qwen: await load("qwen", "QwenProvider"),
};

const models: Record<string, string[]> = {
  claude: ["claude-sonnet-5", "claude-opus-5", "claude-haiku-4-5", "claude-opus-4-1", "claude-opus-4-0", "claude-unheard-of"],
  openai: ["gpt-5.2", "gpt-5.2-codex", "gpt-4o", "o4-mini", "gpt-4.1", "local-model"],
  gemini: ["gemini-3-flash-preview", "gemini-2.5-pro", "gemini-2.0-flash"],
  deepseek: ["deepseek-chat", "deepseek-reasoner", "deepseek-v4-pro"],
  kimi: ["kimi-for-coding", "kimi-k2.5", "kimi-latest"],
  minimax: ["MiniMax-M2.7", "MiniMax-M2.5", "MiniMax-Text-01"],
  ollama: ["llama3.3", "qwen3:8b"],
  groq: ["openai/gpt-oss-120b", "llama-3.3-70b-versatile"],
  mistral: ["mistral-large-latest", "magistral-medium"],
  together: ["meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8", "deepseek-ai/DeepSeek-R1"],
  fireworks: ["accounts/fireworks/models/llama4-maverick-instruct-basic"],
  openrouter: ["openai/gpt-5.2", "anthropic/claude-sonnet-5"],
  opencode: ["qwen3.6-plus", "opencode/deepseek-v4-pro", "kimi-k2.5", "glm-5"],
  qwen: ["qwen-max", "qwen3-coder-plus"],
};
const bases: Record<string, string> = { gemini: "/v1beta/openai", kimi: "/coding/v1", ollama: "", claude: "" };

// ── Inputs ─────────────────────────────────────────────────────────────────
const words = ["hello", "ünïcode", "naïve", "漢字", "a \"quote\"", "line\nbreak", "tab\t", "emoji 🎉", "back\\slash", "</tag>", "  ", "<think>", "x".repeat(40)];
const text = (min = 1): string => many(4, () => pick(words), min).join(" ");
const callId = (): string => pick([`call_${int(1e6)}`, `toolu_${int(1e6)}`, `functions.read_file:${int(9)}`, `id with space ${int(9)}`, `ollama-${int(99)}`, `é${int(9)}`]);
const toolName = (): string => pick(["read_file", "write_file", "shell_exec", "search"]);
const args = (): Record<string, unknown> => pick([{}, { path: "src/a.ts" }, { n: int(100), deep: { list: [1, "two", null, true] } }, { text: text() }]);
const tool = (): object => ({
  name: toolName(),
  description: text(),
  input_schema: pick([{ type: "object", properties: {} }, { type: "object", properties: { path: { type: "string", description: text() } }, required: ["path"], additionalProperties: false }]),
});
const image = (): object => ({
  type: "image",
  source: chance(0.6) ? { type: "base64", media_type: pick(["image/png", "image/jpeg"]), data: "iVBORw0KGgo=" } : { type: "url", url: "https://example.invalid/a.png" },
});
function history(): object[] {
  const out: object[] = [];
  const turns = 1 + int(3);
  for (let turn = 0; turn < turns; turn++) {
    out.push({ role: "user", content: chance(0.6) ? text() : [{ type: "text", text: text() }, ...(chance(0.4) ? [image()] : [])] });
    if (chance(0.6)) {
      const calls = many(3, () => ({ id: callId(), name: toolName(), input: args(), ...(chance(0.15) ? { providerMetadata: { thought_signature: "sig==", reasoning_content: text() } } : {}) }), 1);
      out.push({ role: "assistant", content: chance(0.5) ? text() : "", tool_calls: calls });
      // A result now and then goes missing, and a stray one turns up.
      const results = calls.filter(() => chance(0.85)).map((c) => ({ type: "tool_result", tool_use_id: c.id, content: text(0), ...(chance(0.3) ? { is_error: chance(0.5) } : {}) }));
      if (chance(0.1)) results.push({ type: "tool_result", tool_use_id: callId(), content: text() });
      if (results.length > 0) out.push({ role: "user", content: [...results, ...(chance(0.2) ? [{ type: "text", text: text() }] : []), ...(chance(0.15) ? [image()] : [])] });
    }
    if (chance(0.5)) out.push({ role: "assistant", content: text(0) });
  }
  return out;
}

// ── Answers ────────────────────────────────────────────────────────────────
const json = (value: unknown, status = 200, headers: Record<string, string> = {}): Reply => ({ status, headers: { "content-type": "application/json", ...headers }, chunks: [JSON.stringify(value)] });
/** A text cut into chunks at arbitrary bytes that stay whole characters. */
function cut(whole: string): string[] {
  const chars = Array.from(whole);
  const out: string[] = [];
  let at = 0;
  while (at < chars.length) {
    const size = 1 + int(chance(0.5) ? 40 : 400);
    out.push(chars.slice(at, at + size).join(""));
    at += size;
  }
  return out;
}
const events = (lines: string[], broken = false): Reply => {
  const eol = chance(0.15) ? "\r\n" : "\n";
  return { headers: { "content-type": "text/event-stream" }, chunks: cut(lines.map((l) => l.replaceAll("\n", eol)).join("")), broken };
};
const usage = (): object =>
  pick([
    { prompt_tokens: int(900), completion_tokens: int(90), total_tokens: int(999) },
    { prompt_tokens: int(900), completion_tokens: int(90), total_tokens: int(999), prompt_tokens_details: { cached_tokens: int(100) } },
    { prompt_tokens: int(900), completion_tokens: int(90), prompt_cache_hit_tokens: int(100), prompt_cache_miss_tokens: int(100) },
    { prompt_tokens: int(900), completion_tokens: int(90), total_tokens: 1000, cached_tokens: int(10), cache_creation_input_tokens: int(5) },
  ]);
const callArgs = (): string => pick([JSON.stringify(args()), JSON.stringify(args()), "", "{\"path\": \"a", "not json"]);
const openaiCall = (i: number): any => ({ index: i, id: callId(), type: "function", function: { name: toolName(), arguments: callArgs() }, ...(chance(0.15) ? { extra_content: { google: { thought_signature: "c2ln" } } } : {}) });
const finish = (): string => pick(["stop", "tool_calls", "length", "content_filter", "end_turn", "max_tokens", "function_call"]);
function completion(): object {
  const message: any = { role: "assistant", content: chance(0.1) ? null : text(0) };
  if (chance(0.25)) message.reasoning_content = text();
  if (chance(0.1)) message.reasoning = text();
  if (chance(0.1)) message.reasoning_details = [{ type: "reasoning.text", text: text() }];
  if (chance(0.1)) message.content = `<think>${text()}</think>${text()}`;
  if (chance(0.45)) message.tool_calls = many(2, openaiCall, 1);
  return { id: "c1", model: "m", choices: [{ index: 0, message, finish_reason: finish() }], ...(chance(0.85) ? { usage: usage() } : {}) };
}
function chunks(): string[] {
  const data = (v: unknown): string => `data: ${JSON.stringify(v)}\n\n`;
  const delta = (d: object, extra: object = {}): string => data({ choices: [{ index: 0, delta: d }], ...extra });
  const out: string[] = [delta({ role: "assistant", content: "" })];
  if (chance(0.3)) out.push(...many(3, () => delta({ reasoning_content: text() }), 1));
  if (chance(0.1)) out.push(delta({ reasoning: text() }));
  if (chance(0.1)) out.push(delta({ content: "<think>" }), delta({ content: text() }), delta({ content: "</think>" }));
  out.push(...many(4, () => delta({ content: text() })));
  if (chance(0.15)) out.push(": keep-alive\n\n");
  if (chance(0.1)) out.push("data: {broken\n\n");
  if (chance(0.45)) {
    for (let i = 0, n = 1 + int(2); i < n; i++) {
      const call = openaiCall(i);
      const whole: string = call.function.arguments;
      const half = int(whole.length + 1);
      out.push(delta({ tool_calls: [{ ...call, function: { name: call.function.name, arguments: whole.slice(0, half) } }] }));
      out.push(delta({ tool_calls: [{ index: i, function: { arguments: whole.slice(half) } }] }));
    }
  }
  out.push(data({ choices: [{ index: 0, delta: {}, finish_reason: finish() }], ...(chance(0.4) ? { usage: usage() } : {}) }));
  if (chance(0.5)) out.push(data({ choices: [], usage: usage() }));
  if (chance(0.85)) out.push("data: [DONE]\n\n");
  return out;
}

const claudeUsage = (): object => ({
  input_tokens: int(500), output_tokens: int(90),
  ...(chance(0.5) ? { cache_creation_input_tokens: int(3) * 100 } : {}),
  ...(chance(0.5) ? { cache_read_input_tokens: chance(0.3) ? 0 : int(900) } : {}),
});
const claudeBlock = (): any => (chance(0.5) ? { type: "text", text: text(0) } : chance(0.7) ? { type: "tool_use", id: `toolu_${int(1e6)}`, name: toolName(), input: args() } : { type: "thinking", thinking: text(), signature: "c2ln" });
const claudeStop = (): string => pick(["end_turn", "tool_use", "max_tokens", "stop_sequence", "refusal"]);
const claudeMessage = (): object => ({ id: "msg_1", type: "message", role: "assistant", model: "m", content: many(3, claudeBlock), stop_reason: claudeStop(), stop_sequence: null, usage: claudeUsage() });
function claudeEvents(): string[] {
  const event = (name: string, v: object): string => `event: ${name}\ndata: ${JSON.stringify({ type: name, ...v })}\n\n`;
  const out = [event("message_start", { message: { id: "msg_1", type: "message", role: "assistant", model: "m", content: [], stop_reason: null, usage: claudeUsage() } })];
  if (chance(0.3)) out.push("event: ping\ndata: {\"type\": \"ping\"}\n\n");
  many(3, claudeBlock).forEach((block, index) => {
    const start = block.type === "text" ? { type: "text", text: "" } : block.type === "tool_use" ? { ...block, input: {} } : { type: "thinking", thinking: "", signature: "" };
    out.push(event("content_block_start", { index, content_block: start }));
    const delta = (d: object): string => event("content_block_delta", { index, delta: d });
    if (block.type === "text") out.push(...many(3, () => delta({ type: "text_delta", text: text() })));
    else if (block.type === "thinking") out.push(delta({ type: "thinking_delta", thinking: block.thinking }), delta({ type: "signature_delta", signature: "c2ln" }));
    else {
      const whole = chance(0.15) ? pick(["{\"a\": 1, \"b", "{\"a\": [1, 2", "{\"a\": tru", "{\"n\": 1.", "[1,"]) : JSON.stringify(block.input);
      for (const piece of cut(whole)) out.push(delta({ type: "input_json_delta", partial_json: piece }));
    }
    out.push(event("content_block_stop", { index }));
  });
  out.push(event("message_delta", { delta: { stop_reason: claudeStop(), stop_sequence: null }, usage: { output_tokens: int(90), ...(chance(0.3) ? { input_tokens: int(99), cache_read_input_tokens: int(99) } : {}) } }));
  if (chance(0.92)) out.push(event("message_stop", {}));
  if (chance(0.08)) out.splice(1 + int(out.length - 1), 0, `event: error\ndata: ${pick([JSON.stringify({ type: "error", error: { type: "overloaded_error", message: "Overloaded" } }), "plain words", ""])}\n\n`);
  if (chance(0.05)) out.splice(int(out.length), 0, out[0]!);
  if (chance(0.05)) out.shift();
  return out;
}

const ollamaReply = (): object => ({
  model: "m",
  message: { role: "assistant", content: text(0), ...(chance(0.5) ? { tool_calls: many(2, () => ({ function: { name: toolName(), arguments: args() } }), 1) } : {}) },
  done: true,
  ...(chance(0.7) ? { prompt_eval_count: int(500), eval_count: int(90) } : {}),
});

function responsesEvents(): string[] {
  const event = (v: any): string => `event: ${v.type}\ndata: ${JSON.stringify(v)}\n\n`;
  const out: string[] = [event({ type: "response.created", response: { id: "r1" } })];
  if (chance(0.3)) out.push(event({ type: "response.reasoning_summary_text.delta", delta: text() }));
  out.push(...many(4, () => event({ type: "response.output_text.delta", delta: text() })));
  const output: object[] = [];
  if (chance(0.45)) {
    for (let i = 0, n = 1 + int(2); i < n; i++) {
      const item = { type: "function_call", id: `fc_${i}`, call_id: callId(), name: toolName(), arguments: callArgs() };
      output.push(item);
      out.push(event({ type: "response.output_item.added", output_index: i, item: { ...item, arguments: "" } }));
      out.push(event({ type: "response.function_call_arguments.delta", output_index: i, item_id: item.id, delta: item.arguments }));
      out.push(event({ type: "response.output_item.done", output_index: i, item }));
    }
  }
  if (chance(0.4)) output.push({ type: "message", content: [{ type: "output_text", text: text() }] });
  const last = chance(0.85) ? "response.completed" : pick(["response.failed", "response.incomplete", "error"]);
  if (chance(0.95)) {
    out.push(event(last === "error" ? { type: "error", message: text(), code: "server_error" } : {
      type: last,
      response: {
        status: last.slice(9), output,
        ...(last === "response.failed" ? { error: { message: text(), code: "x" } } : {}),
        ...(last === "response.incomplete" ? { incomplete_details: { reason: "max_output_tokens" } } : {}),
        usage: { input_tokens: int(500), output_tokens: int(90), total_tokens: int(600), ...(chance(0.5) ? { input_tokens_details: { cached_tokens: int(50) } } : {}) },
      },
    }));
  }
  return out;
}

const failure = (): Reply => {
  const message = pick([text(), "Invalid API key", "This model does not support reasoning_effort 'low'. Supported values are: 'medium', 'high'.", "response_format is not supported", "The reasoning_content must be passed back", "model not found"]);
  const status = pick([400, 401, 403, 404, 422, 529]);
  return chance(0.8) ? json({ error: { message, type: "invalid_request_error" } }, status, chance(0.1) ? { "x-should-retry": "false" } : {}) : { status, headers: { "content-type": "text/plain" }, chunks: [chance(0.8) ? message.repeat(1 + int(20)) : ""] };
};
const busy = (): Reply => json({ error: { message: pick(["slow down", "overloaded"]), type: "rate_limit_error" } }, pick([429, 429, 500, 503]), { "retry-after": "0.01" });

function answers(vendor: string, method: string, subscription: boolean): Reply[] {
  if (method === "chat" || method === "chatStream") {
    const good = (): Reply => {
      if (vendor === "claude") return method === "chat" ? (chance(0.08) ? pick([{ headers: { "content-type": "text/plain" }, chunks: ["hi"] }, json({}), { chunks: ["{"] }]) : json(claudeMessage())) : events(claudeEvents(), chance(0.06));
      if (vendor === "ollama") return chance(0.08) ? pick([json({}), { chunks: ["{"] }, json({ message: null })]) : json(ollamaReply());
      if (subscription) return events(responsesEvents(), chance(0.06));
      if (method === "chat") return chance(0.06) ? pick([json({ choices: [] }), { chunks: ["{"] }, json({ error: { message: "upstream" } })]) : json(completion());
      return events(chunks(), chance(0.06));
    };
    const roll = rand();
    if (roll < 0.1) return [failure()];
    if (roll < 0.2) return [busy(), chance(0.8) ? good() : failure()];
    if (roll < 0.22) return [json({ error: { message: "quota", type: "usage_limit_reached", resets_in_seconds: 500000 } }, 429, { "retry-after": "279000" })];
    return [good()];
  }
  if (chance(0.2)) return [failure()];
  if (chance(0.1)) return [busy(), json({ data: [] })];
  if (vendor === "claude") {
    const page = (ids: string[], more: boolean): Reply => json({ data: ids.map((id) => ({ type: "model", id, display_name: id, created_at: "2026-02-01T00:00:00Z", max_input_tokens: 200000, max_tokens: 64000 })), has_more: more, first_id: ids[0] ?? null, last_id: ids.at(-1) ?? null });
    return method === "listServedModels" || method === "listModels"
      ? (chance(0.5) ? [page(["claude-b", "claude a&b"], true), page(["claude-a"], false)] : [pick([page(["claude-z", "claude-a"], false), page([], false), json({}), { chunks: ["{"] }])])
      : [page(["claude-a"], true)];
  }
  if (vendor === "ollama") return [pick([json({ models: [{ name: "llama3.3:latest" }, { name: "b:1", model: "b:1" }] }), json({ models: [] }), json({}), { chunks: ["{"] }])];
  if (subscription) return [pick([json({ models: [{ slug: "gpt-5.2-codex", context_window: 272000 }, { slug: "gpt-5.2", visibility: "list" }] }), json({ models: [] }), events(responsesEvents())])];
  const rows = [{ id: "z-model", object: "model", context_length: 1000 }, { id: "a-model", created: 1700000000, context_window: 2000, max_completion_tokens: 10 }, { id: "gpt-5.2" }, { id: "kimi-for-coding", context_length: 262144, supports_reasoning: true }, { name: "models/gemini-3-pro" }];
  return [pick([json({ object: "list", data: rows }), json({ data: [] }), json(rows), json({}), { chunks: ["{"] }, json({ choices: [{ message: { content: "ok" }, finish_reason: "stop" }] })])];
}

// ── One case ───────────────────────────────────────────────────────────────
const vendors = Object.keys(classes);
const perVendor = Number(process.env.SB_PER_VENDOR ?? 22);
const cases: string[] = [];
if (process.env.SB_SET === "checks") {
  for (const { name, ...input } of checks) await runCase(name, input);
  writeAll();
}
for (const vendor of vendors) {
  for (let n = 0; n < (vendor === "openai" || vendor === "claude" ? perVendor * 2 : perVendor); n++) {
    const subscription = vendor === "openai" && n % 3 === 2;
    const model = chance(0.02) ? "" : pick(models[vendor]!);
    const methods = ["chat", "chat", "chat", ...(classes[vendor].prototype.chatStream ? ["chatStream", "chatStream", "chatStream"] : []), "healthCheck", "listModels", "listServedModels"];
    let method = pick(methods);
    const probe = new classes[vendor](...(vendor === "ollama" ? [] : ["k"]));
    if (typeof probe[method] !== "function") method = "chat";
    const auth: any =
      vendor === "claude" ? (chance(0.3) ? { mode: "claude-subscription", authToken: "tok-oat" } : { mode: "api-key", apiKey: "key-1" })
      : subscription ? { mode: "chatgpt-subscription", accessToken: "tok-chatgpt", accountId: "acct-1", authFile: join(work, "auth.json") }
      : "key-1";
    const talk = method === "chat" || method === "chatStream";
    const input: any = {
      vendor, method, model, auth: vendor === "ollama" ? null : auth,
      ...(talk ? {
        system: chance(0.15) ? "" : text(),
        messages: history(),
        tools: chance(0.5) ? many(3, tool, 1) : [],
        options: {
          ...(chance(0.25) ? { maxTokens: pick([0, 64, 1234.7, 500000]) } : {}),
          ...(chance(0.2) ? { responseSchema: { name: "verdict", schema: { type: "object", properties: { ok: { type: "boolean" } }, required: ["ok"], additionalProperties: false } } } : {}),
        },
      } : {}),
      replies: answers(vendor, method, subscription),
      random: int(1e9),
    };

    await runCase(`${vendor} ${n} ${method}${subscription ? " subscription" : ""}`, input);
  }
}

// ── A timeout, an abort, a cut stream and a 429, for every vendor ──────────
for (const vendor of vendors) {
  const streams = Boolean(classes[vendor].prototype.chatStream);
  const good = (method: string): Reply => {
    if (vendor === "claude") return method === "chat" ? json(claudeMessage()) : events(claudeEvents());
    if (vendor === "ollama") return json(ollamaReply());
    return method === "chat" ? json(completion()) : events(chunks());
  };
  const faults: Array<[string, string, Reply[], object]> = [
    ["already aborted", "chat", [good("chat")], { preAborted: true }],
    ["timed out", "chat", [{ ...good("chat"), delayMs: 600 }], { timeoutMs: 150 }],
    ["429 with Retry-After", "chat", [json({ error: { message: "slow down" } }, 429, { "retry-after": "0.05" }), good("chat")], {}],
  ];
  if (streams) {
    const whole = (): Reply => ({ ...good("chatStream"), chunks: [good("chatStream").chunks.join("")] });
    faults.push(
      ["aborted while streaming", "chatStream", [whole()], { abortOnText: true }],
      ["stream cut", "chatStream", [{ ...whole(), chunks: [whole().chunks[0]!.slice(0, 90)], broken: true }], {}],
      ["stream timed out", "chatStream", [{ ...good("chatStream"), delayMs: 600 }], { timeoutMs: 150 }],
    );
  }
  for (const [what, method, answersGiven, options] of faults) {
    const auth: any = vendor === "claude" ? { mode: "api-key", apiKey: "key-1" } : "key-1";
    await runCase(`${vendor} ${what}`, {
      vendor, method, model: models[vendor]![0], auth: vendor === "ollama" ? null : auth,
      system: text(), messages: [{ role: "user", content: text() }], tools: [], options,
      replies: answersGiven, random: int(1e9),
    });
  }
}

async function runCase(name: string, input: any): Promise<void> {
  const { vendor, method, model, auth } = input;
  const base = `/base${bases[vendor] ?? "/v1"}`;
  const talk = method === "chat" || method === "chatStream";
    replies = input.replies;
    served = 0;
    seen = [];
    logs = [];
    Math.random = random(input.random);
    const here = (s: string): string => s.replaceAll("{ORIGIN}", origin).replaceAll("{WORK}", work);
    for (const [key, value] of Object.entries<string>(input.env ?? {})) process.env[key] = here(value);
    for (const [file, content] of Object.entries<string>(input.files ?? {})) writeFileSync(join(work, file), here(content));
    const authHere = auth?.authFile ? { ...auth, authFile: here(auth.authFile) } : auth;
    const baseHere = input.base === undefined ? `${origin}${base}` : here(input.base);
    const args_ = vendor === "ollama" ? [model, baseHere]
      : vendor === "claude" ? [auth, model]
      : [authHere, model, baseHere];
    const provider = new classes[vendor](...args_);
    if (input.disableThinking) provider.disableThinking = true;
    const chunksSeen: string[] = [];
    const backoffs: unknown[] = [];
    const controller = new AbortController();
    if (input.options?.preAborted) controller.abort();
    const signal = input.options?.timeoutMs ? AbortSignal.timeout(input.options.timeoutMs) : controller.signal;
    const onText = (c: string): void => {
      chunksSeen.push(c);
      if (input.options?.abortOnText && c !== "") controller.abort();
    };
    const options = talk ? { ...input.options, signal, onBackoff: (info: any) => backoffs.push({ status: info.status, delayMs: Math.round(info.delayMs) }) } : undefined;
    if (input.options?.abortAfterMs) setTimeout(() => controller.abort(), input.options.abortAfterMs);
    const once = async (): Promise<any> => {
    const outcome: any = {};
    try {
      const value =
        method === "chat" ? await provider.chat(input.system, input.messages, input.tools, options)
        : method === "chatStream" ? await provider.chatStream(input.system, input.messages, input.tools, onText, options)
        : await provider[method]();
      outcome.ok = value === undefined ? null : JSON.parse(JSON.stringify(value));
    } catch (error: any) {
      outcome.err = { name: String(error?.name), message: String(error?.message) };
    }
    return outcome;
    };
    const scoped = (): Promise<any> => (input.chatId === undefined ? once() : withChatScope(input.chatId, once));
    let outcome = await scoped();
    // The same provider is asked again: what the first call taught it holds.
    if (input.again) outcome = { ok: [outcome, await scoped()] };
    if (input.files) {
      outcome.files = {};
      for (const file of Object.keys(input.files)) {
        const at = join(work, file);
        if (existsSync(at)) outcome.files[file] = readFileSync(at, "utf8").replace(/"last_refresh": "[^"]*"/u, '"last_refresh": "{NOW}"');
        rmSync(at, { force: true });
      }
    }
    if (input.env) {
      for (const key of Object.keys(input.env)) delete process.env[key];
      process.env.ANTHROPIC_BASE_URL = origin;
      process.env.CODEX_HOME = work;
    }
    // A request cut short is still on its way to the server.
    await new Promise((resolve) => setTimeout(resolve, 15));
    // Ports and random ids differ from run to run.
    const mask = (s: string): string =>
      s.replaceAll(work, "{WORK}").replaceAll(origin, "{ORIGIN}").replaceAll(`127.0.0.1:${port}`, "{HOST}").replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/gu, "{UUID}");
    const line = JSON.stringify({
      name,
      in: input,
      requests: seen,
      ...outcome,
      chunks: chunksSeen,
      logs,
      backoffs,
      capabilities: JSON.parse(JSON.stringify(provider.capabilities)),
      providerName: provider.name,
    });
    cases.push(mask(line));
}
writeAll();

function writeAll(): never {
  server.close();
  server.closeAllConnections();
  writeFileSync(process.argv[2]!, `{"unit":"sb-providers/W3-PRV2","cases":[\n${cases.join(",\n")}\n]}\n`);
  console.log(`${cases.length} cases -> ${process.argv[2]}`);
  process.exit(0);
}
