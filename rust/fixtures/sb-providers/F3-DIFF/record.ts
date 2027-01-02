// Records F3-DIFF item 1: what every vendor client makes of a tool call that has no `id` (or one
// that is no string) and of arguments that are no object, and the request bodies it sends back.
// `rust/crates/sb-providers/tests/f3_diff_tool_calls.rs` runs the same cases on the port.
//
// It listens, so it is not run through `record.mjs`. Run with an empty environment, from the
// repository root:
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-providers/F3-DIFF/record.ts \
//     rust/fixtures/sb-providers/F3-DIFF/cases.json
import { chmodSync, mkdtempSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

const work = mkdtempSync(join(tmpdir(), "f3diff-"));
// The ChatGPT backend client asks the installed codex for its version.
writeFileSync(join(work, "codex"), "#!/bin/sh\necho 'codex-cli 0.150.0'\n");
chmodSync(join(work, "codex"), 0o755);
process.env.PATH = `${work}${delimiter}${process.env.PATH}`;
process.env.CODEX_HOME = work;

interface Reply { headers: Record<string, string>; body: string }
let reply: Reply;
let bodies: string[] = [];

const server = http.createServer((request, response) => {
  const chunks: Buffer[] = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", () => {
    bodies.push(Buffer.concat(chunks).toString("utf8"));
    response.writeHead(200, reply.headers);
    response.end(reply.body);
  });
});
const listen = server.listen.bind(server);
const port: number = await new Promise((resolve) => listen(0, "127.0.0.1", () => resolve((server.address() as any).port)));
const origin = `http://127.0.0.1:${port}`;
fence((what: string) => new Error(`sb-replay: no network while recording (${what})`), ({ host }: { host?: string }) => host === "127.0.0.1");

const realFetch = globalThis.fetch;
globalThis.fetch = ((input: any, init?: any) =>
  realFetch(String(input).replace(/^https:\/\/(chatgpt\.com|auth\.openai\.com)/u, origin), init)) as typeof fetch;
process.env.ANTHROPIC_BASE_URL = origin;

const src = "../../../../src";
const providers = `${src}/agents/providers`;
const { createLogger } = await import(`${src}/utils/logger.js`);
createLogger("error", join(work, "record.log"));
const load = async (file: string, name: string): Promise<any> => (await import(`${providers}/${file}.js`))[name];

const kinds: Array<[kind: string, file: string, name: string, model: string]> = [
  ["claude", "claude", "ClaudeProvider", "claude-sonnet-5"],
  ["openai", "openai", "OpenAIProvider", "gpt-4o"],
  ["openai-subscription", "openai", "OpenAIProvider", "gpt-5.2-codex"],
  ["gemini", "gemini", "GeminiProvider", "gemini-2.5-pro"],
  ["deepseek", "deepseek", "DeepSeekProvider", "deepseek-chat"],
  ["kimi", "kimi", "KimiProvider", "kimi-for-coding"],
  ["minimax", "minimax", "MiniMaxProvider", "MiniMax-M2.7"],
  ["ollama", "ollama", "OllamaProvider", "llama3.3"],
  ["groq", "groq", "GroqProvider", "llama-3.3-70b-versatile"],
  ["mistral", "mistral", "MistralProvider", "mistral-large-latest"],
  ["together", "together", "TogetherProvider", "deepseek-ai/DeepSeek-R1"],
  ["fireworks", "fireworks", "FireworksProvider", "accounts/fireworks/models/llama4-maverick-instruct-basic"],
  ["openrouter", "openrouter", "OpenRouterProvider", "openai/gpt-5.2"],
  ["opencode", "opencode", "OpencodeProvider", "glm-5"],
  ["qwen", "qwen", "QwenProvider", "qwen-max"],
];
const bases: Record<string, string> = { gemini: "/v1beta/openai", kimi: "/coding/v1", ollama: "", claude: "" };

const classes: Record<string, any> = {};
for (const [kind, file, name] of kinds) classes[kind] = await load(file, name);

function make(kind: string, model: string): any {
  const base = `${origin}/base${bases[kind] ?? "/v1"}`;
  const Class = classes[kind];
  if (kind === "ollama") return new Class(model, base);
  if (kind === "claude") return new Class({ mode: "api-key", apiKey: "key-1" }, model);
  if (kind === "openai-subscription") return new Class({ mode: "chatgpt-subscription", accessToken: "tok-chatgpt", accountId: "acct-1", authFile: join(work, "auth.json") }, model, base);
  return new Class("key-1", model, base);
}

// ── Histories ──────────────────────────────────────────────────────────────
// A property that is `undefined` is left out of the JSON: that is how a missing `id` is written.
const ids: Array<[string, unknown]> = [["no id", undefined], ["a null id", null], ["a number id", 7], ["an empty id", ""]];
const inputs: Array<[string, unknown]> = [["a list", [1, "é"]], ["a number", 5], ["null", null], ["a string", "s \"q\""], ["a boolean", false], ["an empty object", {}], ["no input", undefined]];

const call = (id: unknown, input: unknown, extra: object = {}): any => ({ ...(id === undefined ? {} : { id }), name: "read_file", ...(input === undefined ? {} : { input }), ...extra });
const result = (id: unknown, content: string): any => ({ type: "tool_result", ...(id === undefined ? {} : { tool_use_id: id }), content });
const turn = (calls: any[], results: any[]): any[] => [
  { role: "user", content: "go" },
  { role: "assistant", content: "ok", tool_calls: calls },
  ...(results.length > 0 ? [{ role: "user", content: results }] : []),
];

const histories: Array<[string, any[]]> = [];
for (const [what, id] of ids) {
  histories.push([`${what}, answered`, turn([call(id, { a: 1 })], [result(id, "done")])]);
  histories.push([`${what}, unanswered`, turn([call(id, { a: 1 })], [])]);
  histories.push([`${what}, a stray result`, turn([call("call_1", {})], [result("call_1", "done"), result(id, "stray")])]);
  histories.push([`${what}, a result with no turn`, [{ role: "user", content: [result(id, "lost")] }]]);
  histories.push([`${what}, two of them answered once`, turn([call(id, {}), call(id, { b: 2 })], [result(id, "one"), result(id, "two")])]);
}
for (const [what, input] of inputs) histories.push([`arguments are ${what}`, turn([call("call_1", input)], [result("call_1", "done")])]);
histories.push(["reasoning kept on a call with no id", turn([call(undefined, [1], { providerMetadata: { reasoning_content: "why", thought_signature: "c2ln" } })], [])]);

// A call without a name, or with one that is no string.
const names: Array<[string, object]> = [["no name", {}], ["a null name", { name: null }], ["a number name", { name: 7 }], ["an empty name", { name: "" }]];
for (const [what, name] of names) {
  const unnamed = { id: "call_1", input: {}, ...name };
  histories.push([`${what}, answered`, turn([unnamed], [result("call_1", "done")])]);
  histories.push([`${what}, unanswered`, turn([unnamed], [])]);
}

// ── Replies ────────────────────────────────────────────────────────────────
const json = (value: unknown): Reply => ({ headers: { "content-type": "application/json" }, body: JSON.stringify(value) });
const sse = (lines: string[]): Reply => ({ headers: { "content-type": "text/event-stream" }, body: lines.join("") });
const data = (value: unknown): string => `data: ${JSON.stringify(value)}\n\n`;

// The `arguments` text of a chat-completions call; `undefined` leaves the field out.
const argumentTexts: Array<[string, unknown]> = [["a list", "[1,\"é\"]"], ["a number", "5"], ["null", "null"], ["a string", "\"s\""], ["a boolean", "true"], ["not JSON", "{\"a"], ["empty", ""], ["absent", undefined], ["an object, not text", { a: 1 }]];
// The `arguments` or `input` value of a vendor that sends the value itself.
const values: Array<[string, unknown]> = [["a list", [1, "é"]], ["a number", 5], ["null", null], ["a string", "s"], ["a boolean", false], ["an object", { a: 1 }], ["absent", undefined]];

const replies = (kind: string): Array<[string, Reply]> => {
  const out: Array<[string, Reply]> = [];
  const variants: Array<[string, unknown, unknown, object?]> = [
    ...names.map(([what, name]): [string, unknown, unknown, object] => [what, "call_9", undefined, name]),
    ...ids.map(([what, id]): [string, unknown, unknown] => [what, id, undefined]),
    ...(kind === "claude" || kind === "ollama" ? values : argumentTexts).map(([what, args]): [string, unknown, unknown] => [`arguments ${what}`, "call_9", args]),
  ];
  for (const [what, id, args, named = { name: "read_file" }] of variants) {
    const byId = !what.startsWith("arguments ");
    if (kind === "claude") {
      const block = { type: "tool_use", ...(id === undefined ? {} : { id }), ...named, ...(byId ? { input: { a: 1 } } : args === undefined ? {} : { input: args }) };
      out.push([what, json({ id: "m", type: "message", role: "assistant", model: "m", content: [block], stop_reason: "tool_use", usage: { input_tokens: 1, output_tokens: 1 } })]);
    } else if (kind === "ollama") {
      const fn = { ...named, ...(byId ? { arguments: { a: 1 } } : args === undefined ? {} : { arguments: args }) };
      out.push([what, json({ model: "m", message: { role: "assistant", content: "", tool_calls: [{ ...(id === undefined ? {} : { id }), function: fn }] }, done: true })]);
    } else if (kind === "openai-subscription") {
      const item = { type: "function_call", id: "fc_0", ...(id === undefined ? {} : { call_id: id }), ...named, ...(byId ? { arguments: "{}" } : args === undefined ? {} : { arguments: args }) };
      const { id: _itemId, ...bare } = item;
      for (const [suffix, sent] of [["", item], [", no item id", bare]] as const) {
        out.push([`${what}${suffix}`, sse([
          `event: response.output_item.done\n${data({ type: "response.output_item.done", output_index: 0, item: sent })}`,
          `event: response.completed\n${data({ type: "response.completed", response: { status: "completed", output: [sent], usage: { input_tokens: 1, output_tokens: 1 } } })}`,
        ])]);
      }
    } else {
      const fn = { ...named, ...(byId ? { arguments: "{}" } : args === undefined ? {} : { arguments: args }) };
      const toolCall = { ...(id === undefined ? {} : { id }), type: "function", function: fn };
      out.push([what, json({ choices: [{ index: 0, message: { role: "assistant", content: "", reasoning_content: "why", tool_calls: [toolCall, { ...toolCall, id: "call_2" }] }, finish_reason: "tool_calls" }] })]);
    }
  }
  return out;
};

const streamed = (kind: string): Array<[string, Reply]> => {
  if (kind === "claude") {
    const event = (name: string, v: object): string => `event: ${name}\n${data({ type: name, ...v })}`;
    return ([["no id", undefined, "{}"], ["arguments a list", "toolu_1", "[1]"], ["arguments a number", "toolu_1", "5"], ["arguments null", "toolu_1", "null"], ...names.map(([what, name]) => [what, "toolu_1", "{}", name] as const)] as const).map(([what, id, whole, named = { name: "read_file" }]: any) => [what, sse([
      event("message_start", { message: { id: "m", type: "message", role: "assistant", model: "m", content: [], stop_reason: null, usage: { input_tokens: 1, output_tokens: 1 } } }),
      event("content_block_start", { index: 0, content_block: { type: "tool_use", ...(id === undefined ? {} : { id }), ...named, input: {} } }),
      event("content_block_delta", { index: 0, delta: { type: "input_json_delta", partial_json: whole } }),
      event("content_block_stop", { index: 0 }),
      event("message_delta", { delta: { stop_reason: "tool_use" }, usage: { output_tokens: 1 } }),
      event("message_stop", {}),
    ])]);
  }
  if (kind === "openai-subscription" || kind === "ollama") return [];
  return ([["no id", undefined, "{}"], ["a number id", 7, "{}"], ["arguments a list", "call_1", "[1]"], ["arguments a number", "call_1", "5"], ["arguments null", "call_1", "null"], ...names.map(([what, name]) => [what, "call_1", "{}", name] as const)] as const).map(([what, id, args, named = { name: "read_file" }]: any) => [what, sse([
    data({ choices: [{ index: 0, delta: { tool_calls: [{ index: 0, ...(id === undefined ? {} : { id }), type: "function", function: { ...named, arguments: args } }] } }] }),
    data({ choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] }),
    "data: [DONE]\n\n",
  ])]);
};

// ── Run ────────────────────────────────────────────────────────────────────
const cases: string[] = [];
const plain = (value: unknown): unknown => JSON.parse(JSON.stringify(value));
const failure = (error: any): object => ({ name: String(error?.name), message: String(error?.message) });

async function ask(provider: any, messages: any[], stream = false): Promise<{ body?: string; ok?: any; err?: object; value?: any }> {
  bodies = [];
  try {
    const value = stream ? await provider.chatStream("sys", messages, [], () => {}) : await provider.chat("sys", messages, []);
    return { body: bodies[0], value, ok: plain(value) };
  } catch (error) {
    return { body: bodies[0], err: failure(error) };
  }
}

const good = (kind: string): Reply => {
  if (kind === "claude") return json({ id: "m", type: "message", role: "assistant", model: "m", content: [{ type: "text", text: "hi" }], stop_reason: "end_turn", usage: { input_tokens: 1, output_tokens: 1 } });
  if (kind === "ollama") return json({ model: "m", message: { role: "assistant", content: "hi" }, done: true });
  if (kind === "openai-subscription") return sse([`event: response.completed\n${data({ type: "response.completed", response: { status: "completed", output: [], usage: { input_tokens: 1, output_tokens: 1 } } })}`]);
  return json({ choices: [{ index: 0, message: { role: "assistant", content: "hi" }, finish_reason: "stop" }] });
};

for (const [kind, , , model] of kinds) {
  for (const [what, messages] of histories) {
    reply = good(kind);
    const { body, err } = await ask(make(kind, model), messages);
    cases.push(JSON.stringify({ name: `${kind}: ${what}`, kind, model, type: "history", messages, body, err }));
  }
  const streams = typeof classes[kind].prototype.chatStream === "function";
  for (const stream of [false, true]) {
    if (stream && !streams) continue;
    // The ChatGPT subscription path streams both ways.
    for (const [what, answer] of stream ? streamed(kind) : replies(kind)) {
      reply = answer;
      const first = await ask(make(kind, model), [{ role: "user", content: "go" }], stream);
      const out: any = { name: `${kind}: ${stream ? "streamed, " : ""}reply with ${what}`, kind, model, type: "reply", stream, reply: answer, ok: first.ok, err: first.err };
      if (first.value?.toolCalls?.length) {
        const calls = first.value.toolCalls;
        const messages = [
          { role: "user", content: "go" },
          { role: "assistant", content: first.value.text, tool_calls: calls },
          { role: "user", content: calls.map((c: any) => ({ type: "tool_result", tool_use_id: c.id, content: "done" })) },
        ];
        // The same calls go back to the client that read them, and to one of each other wire.
        out.back = [];
        for (const [to, , , toModel] of kinds.filter(([k]) => k === kind || ["claude", "openai", "openai-subscription", "ollama", "mistral"].includes(k))) {
          reply = good(to);
          const { body, err } = await ask(make(to, toModel), messages);
          // Ollama makes up ids of its own.
          out.back.push({ kind: to, model: toModel, body, err });
        }
      }
      cases.push(JSON.stringify(out));
    }
  }
}

server.close();
server.closeAllConnections();
const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/gu;
writeFileSync(process.argv[2]!, `{"unit":"sb-providers/F3-DIFF","cases":[\n${cases.join(",\n").replace(uuid, "00000000-0000-4000-8000-000000000000")}\n]}\n`);
console.log(`${cases.length} cases -> ${process.argv[2]}`);
process.exit(0);
