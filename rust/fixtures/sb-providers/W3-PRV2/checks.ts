// The hand-written cases of `record.ts` (SB_SET=checks): what its random draw does not reach. Odd
// shapes of answers, framing, split characters, corrections of a refused parameter, the ChatGPT
// auth file, environment variables, and aborts at different moments.

import { gzipSync } from "node:zlib";

/** A piece of a body: text, bytes, a long run of one text, or a silence before the next piece. */
export type Piece = string | { hex: string } | { fill: string; times: number } | { waitMs: number };
export type Reply = { status?: number; headers?: Record<string, string>; chunks: any[]; broken?: boolean; delayMs?: number; nothing?: boolean };
type Case = { name: string } & Record<string, any>;

export const checks: Case[] = [];

const json = (value: unknown, status = 200, headers: Record<string, string> = {}): Reply => ({ status, headers: { "content-type": "application/json", ...headers }, chunks: [JSON.stringify(value)] });
const raw = (body: string, status = 200, type = "text/plain"): Reply => ({ status, headers: { "content-type": type }, chunks: body === "" ? [] : [body] });
const refused = (message: string, status = 400): Reply => json({ error: { message } }, status);
const sse = (chunks: Piece[], extra: object = {}): Reply => ({ headers: { "content-type": "text/event-stream" }, chunks, ...extra });
const nothing: Reply = { chunks: [], nothing: true };

const add = (vendor: string, method: string, name: string, replies: Reply[], extra: Record<string, any> = {}): void => {
  const talk = method === "chat" || method === "chatStream";
  checks.push({
    name: `${vendor} ${method}: ${name}`,
    vendor, method, model: "m-1",
    auth: vendor === "claude" ? { mode: "api-key", apiKey: "key-1" } : vendor === "ollama" ? null : "key-1",
    ...(talk ? { system: "Be brief.", messages: [{ role: "user", content: "Hi" }], tools: [], options: {} } : {}),
    replies, random: 7,
    ...extra,
  });
};
const call = (args: unknown, extra: object = {}): object => ({ id: "call_1", type: "function", function: { name: "read_file", arguments: args }, ...extra });
const message = (m: unknown, extra: object = {}): object => ({ choices: [{ message: m, finish_reason: "stop" }], ...extra });
const usage = (u: unknown): object => message({ content: "ok" }, { usage: u });
const good = json(message({ content: "fine" }, { usage: { prompt_tokens: 3, completion_tokens: 2 } }));
const schema = { responseSchema: { name: "verdict", schema: { type: "object", properties: {}, required: [], additionalProperties: false } } };

// ── Completions of an odd shape ────────────────────────────────────────────
const bodies: Record<string, unknown> = {
  "null": null, "an array": [], "a string": "text", "a number": 5,
  "choices null": { choices: null }, "choices an object": { choices: {} }, "choices a string": { choices: "x" },
  "choices keyed 0": { choices: { 0: { message: { content: "zero" } } } },
  "a null choice": { choices: [null] }, "a choice without message": { choices: [{}] }, "message null": message(null), "message empty": message({}),
  "tool_calls an object": message({ content: "", tool_calls: {} }), "tool_calls a string": message({ content: "", tool_calls: "x" }),
  "a null call": message({ tool_calls: [null] }), "a call without function": message({ tool_calls: [{ id: "a" }] }), "function null": message({ tool_calls: [{ id: "a", function: null }] }),
  "arguments an object": message({ tool_calls: [call({ a: 1 })] }),
  "arguments padded": message({ tool_calls: [call(" {\"a\": 1} \n"), call("{\"a\":1}x")] }), "arguments with a lone surrogate": message({ tool_calls: [call("{\"a\":\"\\ud83c\"}")] }),
  "extra keys of a call": message({ tool_calls: [call("{}", { index: 0, extra_content: null })] }),
  "finish_reason null": { choices: [{ message: { content: "a" }, finish_reason: null }] }, "finish_reason length with calls": { choices: [{ message: { content: "a", tool_calls: [call("{}")] }, finish_reason: "length" }] },
  "reasoning": message({ content: "a", reasoning_content: "why", reasoning_details: "how", tool_calls: [call("{}"), call("{}")] }),
  "reasoning of other types": message({ content: null, reasoning_content: { a: 1 }, reasoning_details: [{ text: "x" }] }), "reasoning empty": message({ content: "a", reasoning_content: "", reasoning_details: "" }),
  "usage null": usage(null), "usage empty": usage({}), "usage a string": usage("many"),
  "usage of nulls": usage({ prompt_tokens: null, completion_tokens: null, total_tokens: null, prompt_tokens_details: null, prompt_cache_hit_tokens: null }),
  "usage total 0": usage({ prompt_tokens: 5, completion_tokens: 6, total_tokens: 0 }), "usage total null": usage({ prompt_tokens: 5, completion_tokens: 6, total_tokens: null }),
  "cached 0 beside a hit": usage({ prompt_tokens: 5, completion_tokens: 6, prompt_tokens_details: { cached_tokens: 0 }, prompt_cache_hit_tokens: 4 }),
  "cached negative": usage({ prompt_tokens: 5, completion_tokens: 6, prompt_tokens_details: { cached_tokens: -1 }, prompt_cache_hit_tokens: 0 }),
  "cached a string": usage({ prompt_tokens: 5, completion_tokens: 6, prompt_tokens_details: { cached_tokens: "4" }, prompt_cache_hit_tokens: "4", completion_tokens_details: { reasoning_tokens: 3 } }),
  "hit with misses": usage({ prompt_tokens: 5.5, completion_tokens: 6, prompt_cache_hit_tokens: 4, prompt_cache_miss_tokens: null, completion_tokens_details: { reasoning_tokens: 3 } }),
  "x_groq": { x_groq: { id: "req-1" }, ...message({ content: "a" }) }, "x_groq null": { x_groq: null, ...message({ content: "a" }) }, "x_groq id a number": { x_groq: { id: 7 }, ...message({ content: "a" }) },
};
for (const vendor of ["openai", "gemini", "deepseek", "kimi", "minimax", "together", "groq"]) {
  for (const [name, body] of Object.entries(bodies)) {
    if (name.startsWith("x_groq") && vendor !== "groq") continue;
    add(vendor, "chat", name, [json(body)]);
  }
}
for (const vendor of ["openai", "ollama", "claude"]) {
  add(vendor, "chat", "no content", [{ status: 204, chunks: [] }]);
  add(vendor, "chat", "an empty body", [raw("", 200, "application/json")]);
  add(vendor, "chat", "a byte order mark and split characters", [{ chunks: [{ hex: "efbbbf" }, "{\"x\": \"", { hex: "f09f" }, { hex: "8e89" }, "\""] }]);
  add(vendor, "chat", "the body is cut", [{ chunks: ["{\"choices\": ["], broken: true }]);
}

// ── Chat-completions streams ───────────────────────────────────────────────
const data = (v: unknown): string => `data: ${JSON.stringify(v)}\n\n`;
const delta = (d: unknown, extra: object = {}): string => data({ choices: [{ index: 0, delta: d }], ...extra });
const done = "data: [DONE]\n\n";
const a = delta({ content: "a" });
const z = delta({ content: "z" });
const toolDelta = (tc: unknown): string => delta({ tool_calls: tc });
const party = Buffer.from(delta({ content: "né 🎉!" }), "utf8").toString("hex");
const streams: Record<string, Piece[]> = {
  "no space, two spaces, other fields": [`data:${JSON.stringify({ choices: [{ delta: { content: "1" } }] })}\n`, `data:   ${JSON.stringify({ choices: [{ delta: { content: "2" } }] })}  \r\n`, ` data: ${JSON.stringify({ choices: [{ delta: { content: "3" } }] })}\n`, "event: x\nid: 4\nDATA: {}\ndata\ndata:\n", z, done],
  "after [DONE]": [a, done, z], "[DONE] without a space": [a, "data:[DONE]\n", z],
  "the last line has no end": [a, z.trimEnd()],
  "a byte order mark": [{ hex: "efbbbf" }, a, z], "a byte order mark in parts": [{ hex: "ef" }, { hex: "bb" }, { hex: "bf" }, a, z],
  "every byte a chunk": (party.match(/../gu) ?? []).map((hex) => ({ hex })),
  "bytes that are not UTF-8": ["data: {\"choices\":[{\"delta\":{\"content\":\"a", { hex: "f09f" }, "b", { hex: "ff" }, { hex: "e0a0" }, { hex: "c3" }, "\"}}]}\n\n", a],
  "a character cut at the end": [a, { hex: "f09f" }],
  "lone surrogates": [delta({ content: "\ud83c" }), delta({ content: "\udf89" }), delta({ reasoning_content: "\ud83c" }), delta({ reasoning_content: "\udf89" })],
  "chunks that are no object": ["data: 5\n", "data: []\n", "data: \"x\"\n", "data: true\n", a], "a null chunk": [a, "data: null\n", z],
  "error a string": [a, data({ error: "boom" }), z], "error empty": [a, data({ error: {} }), z], "error with a number code": [a, data({ error: { code: 502, message: null } }), z],
  "error odd": [a, data({ error: { code: null, message: { why: 1 } } })], "error false": [a, data({ error: false, choices: [{ delta: { content: "z" } }] })], "error 0 and finish_reason error": [a, data({ error: 0, choices: [{ delta: {}, finish_reason: "error" }] }), z],
  "choices null, empty, strange": [data({ choices: null }), data({ choices: [] }), data({ choices: [null] }), data({ choices: "abc" }), data({ choices: { 0: { delta: { content: "k" } } } }), data({}), a],
  "delta null or text": [delta(null), delta("abc"), delta([]), a],
  "content of other types": [delta({ content: 0 }), delta({ content: false }), delta({ content: null }), delta({ content: "" }), a],
  "reasoning fields": [delta({ reasoning_content: "" }), delta({ reasoning_content: "", reasoning: "no" }), delta({ reasoning_content: null, reasoning: "yes" }), delta({ reasoning_content: 5, reasoning: "no" }), delta({ reasoning_content: "both", content: "text" }), delta({ reasoning_details: "det", content: "more" })],
  "tool_calls empty or null": [toolDelta(null), toolDelta([]), toolDelta({}), a],
  "tool_calls with a null": [toolDelta([{ index: 0, id: "c1", function: { name: "n", arguments: "{" } }, null, { index: 1, id: "c2" }]), toolDelta([{ index: 0, function: { arguments: "}" } }]), a],
  "tool_calls after a null, same chunk": [delta({ content: "t", tool_calls: [null] }, { usage: { prompt_tokens: 9 } }), a],
  "indexes": [toolDelta([{ id: "c1", function: { name: "n", arguments: "{" } }]), toolDelta([{ index: null, function: { arguments: "\"a\":1}" } }]), toolDelta([{ index: "0", id: "c2", function: { name: "s" } }]), toolDelta([{ index: 1.5, id: "c3", type: "function", extra_content: { a: 1 } }]), toolDelta([{ index: -1, id: "c4", function: null }]), toolDelta([{ index: "0", function: { arguments: "[1" } }])],
  "a call without id": [toolDelta([{ index: 0, function: { name: "n", arguments: "{}" } }]), toolDelta([{ index: 1, id: "c2", function: { name: "m", arguments: "{}" } }]), delta({ reasoning_content: "why" })],
  "id and name change": [toolDelta([{ index: 0, id: "c1", function: { name: "n" } }]), toolDelta([{ index: 0, id: "", function: { name: "" } }]), toolDelta([{ index: 0, id: "c9", function: { name: "last" }, thought: 1 }]), toolDelta([{ index: 0, thought: 2, more: null }])],
  "arguments of other types": [toolDelta([{ index: 0, id: "c1", function: { name: "n", arguments: { a: 1 } } }]), toolDelta([{ index: 1, id: "c2", function: { name: "n", arguments: 5 } }])],
  "finish_reason": [data({ choices: [{ delta: {}, finish_reason: "length" }] }), data({ choices: [{ delta: {}, finish_reason: null }] }), data({ choices: [{ delta: {}, finish_reason: "" }] })],
  "usage": [data({ usage: { prompt_tokens: 9, completion_tokens: 8, prompt_tokens_details: { cached_tokens: 4 } } }), data({ usage: null }), data({ usage: { completion_tokens: 3 } })], "usage last wins": [data({ usage: {} }), data({ usage: { prompt_tokens: 7, completion_tokens: null, prompt_cache_hit_tokens: 2 } })],
  "nothing": [], "only blank lines": ["\n\n", "\r\n", ": hi\n"],
  "too long a line": [a, { fill: "x", times: 1_100_000 }],
};
for (const vendor of ["openai", "gemini", "kimi", "minimax", "deepseek"]) {
  for (const [name, chunks] of Object.entries(streams)) {
    if (name === "too long a line" && vendor !== "openai" && vendor !== "gemini") continue;
    add(vendor, "chatStream", name, [sse(chunks)]);
  }
}
for (const vendor of ["openai", "gemini", "claude"]) {
  add(vendor, "chatStream", "no content", [{ status: 204, chunks: [] }]);
  add(vendor, "chatStream", "cut inside a chunk", [sse([a, "data: {\"cho"], { broken: true })]);
}
const think = (...parts: string[]): Piece[] => parts.map((content) => delta({ content }));
for (const [name, chunks] of Object.entries<Piece[]>({
  "over deltas": think("<think>a", "b", "c</think> seen ", "more"), "whole in one": think("<think>a</think>seen", "x"), "never opened": think("a</think>b", "c"),
  "closed and opened again": think("<think>a</think>b<think>c", "d", "</think>"), "two blocks": think("<think>a</think>b<think>c</think>d"), "never closed": think("<think>a", "b"),
  "closed with nothing after": think("<think>", "a</think>  \n", "b"), "with details": [delta({ content: "<think>x", reasoning_details: "det" }), delta({ content: "y", reasoning_details: [1] }), delta({ content: "</think>z" })],
  "opened after text": think("text <think>a", "b</think>"), "marker in parts": think("<thi", "nk>a", "</think>b"),
})) add("minimax", "chatStream", `think ${name}`, [sse(chunks)]);

// ── Refusals, and what the endpoint corrects ───────────────────────────────
const low = { vendor: "opencode" };
const twice = { again: true };
for (const method of ["chat", "chatStream"]) {
  const ok = method === "chat" ? good : sse([a, done]);
  add("opencode", method, "effort corrected", [refused("reasoning_effort 'low' is wrong. Supported values are: 'high', 'medium'."), ok], { ...low, ...twice });
  add("opencode", method, "effort left out", [refused("Unknown reasoning effort"), ok], { ...low, ...twice });
  add("opencode", method, "effort refused again", [refused("bad reasoning_effort, please use low or high"), refused("bad reasoning_effort, please use medium"), ok], { ...low, ...twice });
  add("openai", method, "response_format dropped", [refused("response_format is not supported"), ok], { options: schema, ...twice });
}
add("opencode", "chat", "thinking cannot be disabled", [refused("Thinking for this model cannot be turned off"), good], twice);
add("opencode", "chat", "effort refused with a 422", [refused("reasoning_effort must be one of high", 422)]);
add("opencode", "chat", "effort and cap in one message", [refused("max_tokens: use max_completion_tokens; reasoning_effort must be high"), refused("reasoning_effort must be high"), good], twice);
add("opencode", "chat", "no effort was sent", [refused("reasoning_effort must be one of low, high"), good], { ...twice, env: { OPENCODE_REASONING_EFFORT: "" } });
add("opencode", "chat", "an effort of its own refused", [refused("reasoning_effort must be one of low, high"), good], { ...twice, env: { OPENCODE_REASONING_EFFORT: "max" } });
add("opencode", "chat", "an effort of its own, nothing listed", [refused("reasoning_effort?"), good], { ...twice, env: { OPENCODE_REASONING_EFFORT: "none" } });
add("openai", "chat", "response_format, then the cap", [refused("json_schema unsupported; max_tokens, max_completion_tokens"), refused("max_tokens is gone: max_completion_tokens"), good], { options: schema, ...twice });
add("openai", "chat", "the schema is at fault", [refused("Invalid schema for response_format: unsupported")], { options: schema });
add("openai", "chat", "response_format refused with a 422", [refused("response_format is not supported", 422)], { options: schema });
add("openai", "chat", "response_format refused but not sent", [refused("response_format is not supported")]);
add("groq", "chat", "a schema this class does not send", [refused("response_format is not supported")], { options: schema });
add("minimax", "chat", "thinking off and another cap name", [refused("max_tokens: use max_completion_tokens"), good], { ...twice, disableThinking: true });
add("minimax", "chatStream", "thinking off, small cap", [sse([a])], { disableThinking: true, options: { maxTokens: 100 } });
const long = "max_tokens max_completion_tokens ";
add("openai", "chat", "a long refusal cut inside a character", [raw(`${long}${"y".repeat(200 - 22 - long.length - 1)}🎉${"z".repeat(2000)}`, 400), good]);
add("openai", "chat", "a long error cut inside a character", [raw(`${"y".repeat(1499)}🎉tail`, 404)]);
add("openai", "chat", "a long error, a character at the cut", [raw(`${"y".repeat(1498)}🎉tail`, 404)]);
add("openai", "chat", "an error with a key in it", [refused(`Incorrect API key provided: ${"sk-pr" + "oj-"}${"Ab1".repeat(16)}.`, 401)]);
add("openai", "chat", "an empty error", [raw("", 403)]);
add("openai", "chat", "an error body that is cut", [{ status: 400, chunks: ["{\"err"], broken: true }]);
add("openai", "chat", "a dropped connection", [nothing, good]);
add("openai", "chat", "a redirect", [{ status: 307, headers: { location: "/elsewhere?x=1" }, chunks: [] }, good]);
add("openai", "chat", "500 three times", [raw("oops", 500), raw("oops", 502), good]);

// ── Caps ───────────────────────────────────────────────────────────────────
for (const vendor of ["openai", "ollama", "claude"]) {
  for (const maxTokens of [0.5, -1, 4096.5, 1e9]) add(vendor, "chat", `a cap of ${maxTokens}`, [vendor === "claude" ? json({ content: [], usage: { input_tokens: 1, output_tokens: 2 } }) : vendor === "ollama" ? json({ message: {} }) : good], { options: { maxTokens } });
}

// ── The history on the wire ────────────────────────────────────────────────
const tc = (id: string, input: object, providerMetadata?: object): object => ({ id, name: "read_file", input, ...(providerMetadata ? { providerMetadata } : {}) });
const result = (id: string, content: string, extra: object = {}): object => ({ type: "tool_result", tool_use_id: id, content, ...extra });
const turns: Record<string, object[]> = {
  "reasoning in the text": [{ role: "user", content: "q" }, { role: "assistant", content: "<reasoning>\nwhy\n</reasoning>\n\nAnswer <reasoning>two</reasoning> end", tool_calls: [tc("abc123XYZ", { a: 1 })] }, { role: "user", content: [result("abc123XYZ", "r")] }, { role: "assistant", content: "<reasoning>\n  \n</reasoning>\n" }, { role: "assistant", content: "<reasoning>a</reasoning>\n<reasoning>\nb\n</reasoning>\n\n" }, { role: "user", content: "next" }],
  "reasoning in the metadata": [{ role: "user", content: "q" }, { role: "assistant", content: "", tool_calls: [tc("c1", {}, { reasoning_content: "" }), tc("c2", {}, { reasoning_content: "second", extra_content: null }), tc("c3", {}, { reasoning_content: 5, id: "own", type: "other" })] }, { role: "user", content: [result("c3", ""), result("c1", "1"), result("c2", "2")] }],
  "reasoning blank": [{ role: "user", content: "q" }, { role: "assistant", content: "<reasoning>\n \n</reasoning>", tool_calls: [tc("c1", {})] }, { role: "user", content: [result("c1", "x"), { type: "text", text: "and" }] }],
  "odd ids": [{ role: "user", content: "q" }, { role: "assistant", content: "x", tool_calls: [tc("a🎉b", {}), tc("é", {}), tc("a b", {}), tc("a_b", {}), tc("ABCdef123", {})] }, { role: "user", content: [result("a🎉b", "1"), result("é", "2"), result("a b", "3"), result("a_b", "4"), result("ABCdef123", "5")] }],
  "strays and repeats": [{ role: "user", content: [result("zz", "early")] }, { role: "assistant", content: "x", tool_calls: [tc("c1", {}), tc("c1", { b: 2 }), tc("c2", {})] }, { role: "user", content: [result("c1", "1"), result("c1", "again"), result("", "no id"), { type: "text", text: "t1" }, { type: "text", text: "t2" }] }, { role: "user", content: [] }, { role: "assistant", content: "" }],
  "lone surrogates and controls": [{ role: "user", content: "\ud83c x \udf89 \u0000 \u2028 \u007f" }, { role: "assistant", content: "\udf89", tool_calls: [tc("c1", { "\ud83c": "\udf89", 2: "two", 1: "one", n: 1e21, z: -0 })] }, { role: "user", content: [result("c1", "\ud83c")] }],
};
for (const vendor of ["openai", "gemini", "deepseek", "kimi", "minimax", "mistral", "opencode", "ollama", "claude"]) {
  for (const [name, messages] of Object.entries(turns)) add(vendor, "chat", name, [json({ message: {}, content: [], usage: { input_tokens: 1, output_tokens: 2 }, choices: [{ message: {} }] })], { messages, ...(vendor === "deepseek" ? { model: "DeepSeek-Reasoner" } : {}) });
}
add("openai", "chat", "history on /responses", [sse([])], { messages: turns["strays and repeats"], auth: { mode: "chatgpt-subscription", accessToken: "tok", accountId: "acct" } });
add("openai", "chat", "text and surrogates on /responses", [sse([])], { messages: turns["lone surrogates and controls"], options: schema, tools: [{ name: "t", description: "d", input_schema: { type: "object" } }], auth: { mode: "chatgpt-subscription", accessToken: "tok", accountId: "acct" } });

// ── Lists and health checks ────────────────────────────────────────────────
for (const [name, replies] of Object.entries<Reply[]>({
  "one model": [json({ data: [{ id: "models/only" }] })], "ids sorted by code unit": [json({ data: [{ id: "models/b" }, { id: "models/models/c" }, { id: "Z" }, { id: "é" }, { id: "\uff5e" }, { id: "🎉" }] })],
  "odd rows": [json({ data: [null, 5, { id: "" }, { id: 7 }, { id: "a", type: "", created: -1, context_length: "9", context_window: 8, status: "x" }] })], "no row with an id": [json({ data: [{}, null] })],
  "data null": [json({ data: null })], "null": [json(null)], "refused": [raw("no", 401)], "refused oddly": [raw("no", 599)], "not JSON": [raw("<html>")], "cut": [{ chunks: ["{"], broken: true }], "dropped": [nothing], "no content": [{ status: 204, chunks: [] }],
})) {
  for (const vendor of ["openai", "gemini", "ollama"]) for (const method of ["listServedModels", "listModels"]) {
    add(vendor, method, name, vendor === "ollama" ? replies.map((r) => ({ ...r, chunks: r.chunks.map((c) => String(c).replaceAll("\"data\"", "\"models\"").replaceAll("\"id\"", "\"name\"")) })) : replies);
  }
}
for (const [name, replies] of Object.entries<Reply[]>({ "busy, then well": [raw("", 429), json({})], "busy twice": [raw("", 429)], "refused": [raw("no", 401)], "dropped, then refused": [nothing, raw("", 500)], "dropped twice": [nothing] })) {
  for (const vendor of ["openai", "minimax", "ollama"]) add(vendor, "healthCheck", name, replies);
}
add("openai", "listServedModels", "a key no header can hold", [json({ data: [] })], { auth: "k\u6f22" });
add("openai", "listServedModels", "a key with a line end after it", [json({ data: [] })], { auth: "k\u00e9y\n" });
add("openai", "listServedModels", "a key with a line end inside", [json({ data: [] })], { auth: "k\ny" });
add("openai", "listServedModels", "an address that is none", [json({ data: [] })], { base: "no address" });
add("openai", "listServedModels", "an address ending in a slash", [json({ data: [] })], { base: "{ORIGIN}/v1/" });
add("openai", "listServedModels", "an address with a query", [json({ data: [] })], { base: "{ORIGIN}/v1?a=b#c" });
add("openai", "healthCheck", "an address that is none", [json({ data: [] })], { base: "no address" });
add("ollama", "healthCheck", "an address that is none", [json({ data: [] })], { base: "no address" });
add("minimax", "healthCheck", "a key no header can hold", [json({})], { auth: "k\u6f22" });

// ── Ollama ─────────────────────────────────────────────────────────────────
for (const [name, body] of Object.entries<unknown>({
  "null": null, "message a string": { message: "x" }, "message empty": { message: {} },
  "tool_calls an object": { message: { content: "", tool_calls: {} } }, "a null call": { message: { content: "", tool_calls: [null] } }, "a call without function": { message: { content: "", tool_calls: [{}] } },
  "cut at the cap": { message: { content: "a" }, done_reason: "length", prompt_eval_count: null, eval_count: 4 }, "cut at the cap with calls": { message: { content: "a", tool_calls: [{ function: { name: "n", arguments: {} } }] }, done_reason: "length" },
})) add("ollama", "chat", name, [json(body)]);
add("ollama", "chat", "a long error cut inside a character", [raw(`${"y".repeat(199)}🎉tail`, 500)]);
add("ollama", "chat", "an error body that is cut", [{ status: 500, chunks: ["abc"], broken: true }]);
add("ollama", "chat", "dropped", [nothing]);

// ── OpenCode's environment, its model ids and its session ──────────────────
for (const env of [{ OPENCODE_REASONING_EFFORT: "high", OPENCODE_FIRST_RESPONSE_TIMEOUT_MS: " 1200.5 " }, { OPENCODE_FIRST_RESPONSE_TIMEOUT_MS: "0x10" }, { OPENCODE_FIRST_RESPONSE_TIMEOUT_MS: "-5" }, { OPENCODE_FIRST_RESPONSE_TIMEOUT_MS: "  " }, { OPENCODE_FIRST_RESPONSE_TIMEOUT_MS: "Infinity" }, { OPENCODE_FIRST_RESPONSE_TIMEOUT_MS: "10s" }]) {
  add("opencode", "chat", `environment ${JSON.stringify(env)}`, [good], { env, model: "opencode/opencode/x" });
}
add("opencode", "chat", "a chat of its own", [good], { chatId: "chat-1" });
add("opencode", "chatStream", "a chat of its own", [sse([a])], { chatId: "chat-1" });
add("opencode", "listServedModels", "an empty chat id", [json({ data: [] })], { chatId: "" });

// ── The ChatGPT subscription ───────────────────────────────────────────────
const token = (claims: object): string => ["h", Buffer.from(JSON.stringify(claims)).toString("base64url"), "s"].join(".");
const stale = token({ exp: 1000, client_id: "app_x" });
const fresh = token({ exp: 32503680000 });
const held = { mode: "chatgpt-subscription", accessToken: "tok", accountId: "acct" };
const filed = { mode: "chatgpt-subscription", authFile: "{WORK}/chk-auth.json" };
const authFile = (tokens: unknown, more: object = {}): object => ({ auth: filed, files: { "chk-auth.json": JSON.stringify({ tokens, ...more }) } });
const signedIn = authFile({ access_token: fresh, account_id: "acct-9", refresh_token: "rt-1", id_token: token({ aud: ["x", "app_y"] }) }, { OPENAI_API_KEY: null });
const event = (type: string, v: unknown): string => `event: ${type}\ndata: ${JSON.stringify(v)}\n\n`;
const said = event("response.output_text.delta", { delta: "hello" });
const ended = event("response.completed", { response: { usage: { input_tokens: 4, output_tokens: 5, total_tokens: 9 }, output: [] } });
const renewed = json({ access_token: token({ exp: 32503680001 }), refresh_token: "rt-2" });

for (const [method, ok] of [["chat", sse([said, ended])], ["chatStream", sse([said, ended])], ["healthCheck", sse([said])]] as Array<[string, Reply]>) {
  add("openai", method, "no auth file", [ok], { auth: { ...filed, authFile: "{WORK}/chk-missing.json" } });
  add("openai", method, "an auth file that is not JSON", [ok], { auth: filed, files: { "chk-auth.json": "{\"tokens\": " } });
  add("openai", method, "an auth file that is null", [ok], { auth: filed, files: { "chk-auth.json": "null" } });
  add("openai", method, "an auth file without tokens", [ok], authFile(null));
  add("openai", method, "tokens without an account", [ok], authFile({ access_token: "opaque" }));
  add("openai", method, "a token without an account beside it", [ok], { ...authFile({ access_token: "from-file", account_id: "acct-file" }), auth: { ...filed, accessToken: "own" } });
  add("openai", method, "an account without a token beside it", [ok], { ...authFile({ access_token: "from-file", account_id: "acct-file" }), auth: { ...filed, accountId: "own" } });
  add("openai", method, "expired, renewed", [renewed, ok], authFile({ access_token: stale, account_id: "acct-9", refresh_token: "rt-1" }));
  add("openai", method, "expired, renewal refused", [raw("no", 400), ok], authFile({ access_token: stale, account_id: "acct-9", refresh_token: "rt-1" }));
  add("openai", method, "expired, nothing to renew with", [ok], authFile({ access_token: stale, account_id: "acct-9" }));
  add("openai", method, "expired, the held token", [ok], { auth: { ...held, accessToken: stale } });
  add("openai", method, "401, renewed", [refused("token", 401), renewed, ok], signedIn);
  add("openai", method, "403, renewed, 401", [json({ detail: "first" }, 403), renewed, json({ detail: "second" }, 401)], signedIn);
  add("openai", method, "401, the renewal unreadable", [refused("token", 401), raw("<"), ok], signedIn);
  add("openai", method, "401, the renewal null", [refused("token", 401), json(null), ok], signedIn);
  add("openai", method, "401, the renewal empty", [refused("token", 401), json({ access_token: "" }), ok], signedIn);
  add("openai", method, "401, the renewal dropped", [refused("token", 401), nothing, ok], signedIn);
  add("openai", method, "401, no refresh token", [refused("token", 401), ok], authFile({ access_token: fresh, account_id: "acct-9" }));
  add("openai", method, "401 for a held token", [refused("token", 401), ok], { auth: held });
  add("openai", method, "a model it does not serve", [json({ detail: "The 'm-1' model is not supported when using Codex with a ChatGPT account." }, 400)], { auth: held });
  add("openai", method, "an unsupported model, 404", [refused("Unsupported model", 404)], { auth: held });
  add("openai", method, "another 400", [refused("context too long")], { auth: held });
  for (const [name, reply] of Object.entries<Reply>({
    "a long text cut inside a character": raw(`${" ".repeat(3)}${"y".repeat(196)}🎉tail`, 400), "null": json(null, 400), "a number": json(5, 402), "detail an object": json({ detail: { a: 1 }, error: { message: "m" } }, 404), "error null": json({ error: null }, 410), "nothing": raw("", 401), "cut": { status: 403, chunks: ["abc"], broken: true },
  })) add("openai", method, `refused with ${name}`, [reply], { auth: held });
}
add("openai", "healthCheck", "a subscription answer dropped", [nothing], { auth: held });
add("openai", "healthCheck", "a subscription that is busy", [raw("slow", 429)], { auth: held });
for (const [name, extra] of Object.entries<Record<string, any>>({
  "the configured model": { env: { OPENAI_MODEL: "  gpt-pinned " } }, "a blank configured model": { env: { OPENAI_MODEL: "  " } }, "an account's own model": { env: { OPENAI_MODEL: "gpt-pinned" }, auth: { ...held, accountListedModel: true } },
})) {
  add("openai", "chat", name, [sse([said, ended])], { auth: held, ...extra });
  add("openai", "healthCheck", name, [json({ detail: "x" }, 400)], { auth: held, ...extra });
}
add("openai", "chat", "the default auth file of CODEX_HOME", [sse([said, ended])], { auth: { mode: "chatgpt-subscription" }, env: { CODEX_HOME: "{WORK}/." }, files: { "auth.json": JSON.stringify({ tokens: { access_token: "opaque", account_id: 7 } }) } });

const item = (v: object): object => ({ item: { type: "function_call", id: "fc_1", call_id: "c1", name: "n", arguments: "{}", ...v } });
const frames: Record<string, Piece[]> = {
  "CRLF": [(said + ended).replaceAll("\n", "\r\n")], "one CRLF frame": [said.replaceAll("\n", "\r\n")],
  "the last frame has no end": [said, ended.trimEnd()], "a blank rest": [said, "\n \n"], "no event name": ["data: {\"delta\":\"x\"}\n\n", said], "no data": ["event: keepalive\n\n", said],
  "tight and split": ["event:response.output_text.delta\ndata:{\"delta\":\n", "data: \"two lines\"}\n\n", "\n\n\n", said], "two names": ["event: keepalive\nevent: response.output_text.delta\ndata: {\"delta\":\"n\"}\n\n"], "not JSON": ["event: response.output_text.delta\ndata: {\n\n", said],
  "heartbeats": [event("keepalive", {}), event("keepalive", null), event("response.reasoning_summary_text.delta", { delta: "why" }), said],
  "split characters": (Buffer.from(event("response.output_text.delta", { delta: "é🎉" })).toString("hex").match(/../gu) ?? []).map((hex) => ({ hex })),
  "a null delta": [event("response.output_text.delta", null)], "a delta that is no text": [event("response.output_text.delta", { delta: 5 }), said],
  "failed": [said, event("response.failed", { response: { error: { code: "ctx", message: "too long" } } })], "failed without error": [event("response.failed", { response: { error: null } })], "failed with text": [event("response.failed", { response: { error: "boom" } })],
  "failed with null": [event("response.failed", null)], "error": [event("error", { code: null, message: "m" })], "error with a number": [event("error", 5)], "error with a code of its own": [event("error", { code: 500, message: 7, response: {} })],
  "an item of null": [event("response.output_item.added", { item: null }), event("response.output_item.done", null)],
  "items": [event("response.output_item.added", item({ arguments: "" })), event("response.function_call_arguments.delta", { item_id: "fc_1", delta: "{\"a\"" }), event("response.function_call_arguments.delta", { item_id: "fc_1", delta: ":1}" }), event("response.output_item.added", item({ id: "fc_2", call_id: null, name: null })), event("response.output_item.done", item({ id: "fc_2", call_id: null, name: "late", arguments: null })), event("response.function_call_arguments.delta", { item_id: "fc_3", delta: "{}" }), event("response.function_call_arguments.delta", { item_id: 4, delta: "{}" })],
  "items without id": [event("response.output_item.done", { item: { type: "function_call", name: "n" } }), event("response.output_item.done", { item: { type: "function_call", call_id: "c", name: "n" } }), event("response.output_item.done", { item: { type: "message" } })],
  "arguments of an object, then text": [event("response.output_item.added", item({ arguments: { a: 1 } })), event("response.function_call_arguments.delta", { item_id: "fc_1", delta: "x" })],
  "completed null": [event("response.completed", { response: null }), event("response.completed", null)], "completed empty": [event("response.completed", { response: {} })],
  "completed output an object": [said, event("response.completed", { response: { output: {} } })], "completed output an object, no text": [event("response.completed", { response: { output: {} } })], "completed output 0": [event("response.completed", { response: { output: 0 } })], "completed output a string": [event("response.completed", { response: { output: "abc" } })],
  "completed output with a null": [event("response.completed", { response: { output: [null] } })], "completed with text and a null": [said, event("response.completed", { response: { output: [null] } })],
  "completed messages": [event("response.completed", { response: { output: [{ type: "message", content: null }, { type: "message", content: [{ type: "output_text", text: "a" }, { type: "output_text", text: 5 }, { type: "refusal", text: "b" }] }, { type: "message", content: "xy" }] } })],
  "completed content an object": [event("response.completed", { response: { output: [{ type: "message", content: {} }] } })], "completed content with a null": [event("response.completed", { response: { output: [{ type: "message", content: [null] }] } })],
  "completed calls": [event("response.output_item.done", item({})), event("response.completed", { response: { output: [{ type: "function_call", id: "fc_1", call_id: "c9", name: "m", arguments: null }, { type: "function_call", id: "fc_2", name: "m" }, { type: "function_call", id: "fc_3", call_id: "c3", name: "m", arguments: "[1" }] } })],
  "usage odd": [event("response.completed", { response: { usage: { input_tokens: null, output_tokens: 3, input_tokens_details: { cached_tokens: "5" } } } })], "usage cached 0": [event("response.completed", { response: { usage: { total_tokens: 3, input_tokens_details: { cached_tokens: 0 } } } })], "usage null": [event("response.completed", { response: { usage: null } })],
  "incomplete at the cap with calls": [said, event("response.output_item.done", item({ arguments: "{\"a" })), event("response.incomplete", { response: { incomplete_details: { reason: "max_output_tokens" } } })], "incomplete, null details": [said, event("response.incomplete", { response: { incomplete_details: null } })], "incomplete, then completed": [event("response.incomplete", { response: { incomplete_details: { reason: "max_output_tokens" } } }), ended],
  "nothing": [], "too long a frame": [said, { fill: "x", times: 1_100_000 }],
};
for (const [name, chunks] of Object.entries(frames)) {
  add("openai", "chatStream", `/responses ${name}`, [sse(chunks)], { auth: held });
  if (name.startsWith("completed") || name === "heartbeats") add("openai", "chat", `/responses ${name}`, [sse(chunks)], { auth: held });
}
add("openai", "chatStream", "/responses cut", [sse([said, "event: x"], { broken: true })], { auth: held });
add("openai", "chatStream", "/responses no content", [{ status: 204, chunks: [] }], { auth: held });

for (const [name, files] of Object.entries<Record<string, string>>({
  "a cache": { "models_cache.json": JSON.stringify({ models: [{ slug: "b" }, null, { slug: "" }, { slug: 5 }, { slug: "m-1" }, { slug: "b" }, { slug: "a" }] }) }, "no cache": {}, "a cache of null": { "models_cache.json": "null" }, "a cache without models": { "models_cache.json": "{}" }, "a cache with an object": { "models_cache.json": "{\"models\":{}}" }, "a cache that is not JSON": { "models_cache.json": "{" },
})) for (const method of ["listModels", "listServedModels"]) add("openai", method, name, [], { auth: filed, files });

// ── Aborts and timeouts at different moments ───────────────────────────────
const pause: Piece = { waitMs: 1200 };
const start = `event: message_start\ndata: ${JSON.stringify({ type: "message_start", message: { content: [], usage: { input_tokens: 1, output_tokens: 1 } } })}\n\n`;
const ev = (type: string, v: object = {}): string => `event: ${type}\ndata: ${JSON.stringify({ type, ...v })}\n\n`;
const block = (index: number, content_block: unknown): string => ev("content_block_start", { index, content_block });
const change = (index: unknown, d: unknown): string => ev("content_block_delta", { index, delta: d });
const words = start + block(0, { type: "text", text: "" }) + change(0, { type: "text_delta", text: "one" });
const slow: Array<[string, string, Piece[], object]> = [
  ["openai", "", [a, pause, z], {}], ["gemini", "", [a, pause, z], {}], ["claude", "", [words, pause, change(0, { type: "text_delta", text: "two" })], {}],
  ["openai", "/responses ", [said, pause, ended], { auth: held }], ["openai", "/responses, a frame waiting, ", [said, event("response.output_text.delta", { delta: "late" }).trimEnd(), pause, ended], { auth: held }],
];
for (const [vendor, what, chunks, extra] of slow) {
  add(vendor, "chatStream", `${what}aborted while it waits`, [sse(chunks)], { options: { abortAfterMs: 300 }, ...extra });
  add(vendor, "chatStream", `${what}timed out while it waits`, [sse(chunks)], { options: { timeoutMs: 300 }, ...extra });
  add(vendor, "chatStream", `${what}aborted by its reader`, [sse(chunks)], { options: { abortOnText: true }, ...extra });
  add(vendor, "chatStream", `${what}aborted before`, [sse(chunks)], { options: { preAborted: true }, ...extra });
  add(vendor, "chat", `${what}aborted before the answer`, [{ ...sse(chunks), delayMs: 1200 }], { options: { abortAfterMs: 300 }, ...extra });
  add(vendor, "chat", `${what}aborted in the body`, [sse(["{", pause, "}"])], { options: { abortAfterMs: 300 }, ...extra });
  add(vendor, "chat", `${what}timed out in the body`, [sse(["{", pause, "}"])], { options: { timeoutMs: 300 }, ...extra });
  for (const method of ["chat", "chatStream"]) {
    add(vendor, method, `${what}aborted in a backoff`, [json({ error: { message: "busy" } }, 429, { "retry-after": "2" }), good], { options: { abortAfterMs: 300 }, ...extra });
    add(vendor, method, `${what}timed out in a backoff`, [json({ error: { message: "busy" } }, 503, { "retry-after": "2" }), good], { options: { timeoutMs: 300 }, ...extra });
  }
}
add("openai", "chat", "/responses aborted in an error body", [{ status: 401, chunks: ["{", pause, "}"] }], { options: { abortAfterMs: 300 }, auth: held });
add("claude", "chat", "aborted in an error body", [{ status: 401, chunks: ["{", pause, "}"] }], { options: { abortAfterMs: 300 } });
add("ollama", "chat", "aborted in the body", [{ chunks: ["{", pause, "}"] }], { options: { abortAfterMs: 300 } });
add("ollama", "chat", "aborted in an error body", [{ status: 500, chunks: ["{", pause, "}"] }], { options: { abortAfterMs: 300 } });

// ── Claude: the client ─────────────────────────────────────────────────────
const empty = json({ content: [], usage: { input_tokens: 1, output_tokens: 2 } });
for (const [name, extra] of Object.entries<Record<string, any>>({
  "the base URL with a slash": { env: { ANTHROPIC_BASE_URL: " {ORIGIN}/p/ " } }, "the base URL with a query": { env: { ANTHROPIC_BASE_URL: "{ORIGIN}/p?x=a b" } }, "a base URL that is none": { env: { ANTHROPIC_BASE_URL: "no address" } },
  "custom headers": { env: { ANTHROPIC_CUSTOM_HEADERS: "X-One: 1\nno colon\nx-one:2\n X-Two :  a:b \nUser-Agent: mine\ncontent-type: text/x\nX-Empty:" } }, "a custom header that is none": { env: { ANTHROPIC_CUSTOM_HEADERS: "bad name: 1" } }, "a custom header value that is none": { env: { ANTHROPIC_CUSTOM_HEADERS: "x-a: \u6f22" } }, "a custom credential": { env: { ANTHROPIC_CUSTOM_HEADERS: "x-api-key: other\nAuthorization: Bearer other" } }, "a custom beta": { auth: { mode: "claude-subscription", authToken: "tok" }, env: { ANTHROPIC_CUSTOM_HEADERS: "anthropic-beta: mine" } },
  "a custom header given twice": { auth: { mode: "claude-subscription", authToken: "tok" }, env: { ANTHROPIC_CUSTOM_HEADERS: "x-a: 1\nanthropic-beta: mine\nx-b: 2\nx-a: 3" } }, "credentials of the environment": { env: { ANTHROPIC_API_KEY: "env-key", ANTHROPIC_AUTH_TOKEN: "env-token" } }, "no key": { auth: { mode: "api-key", apiKey: "" } }, "no key but a custom one": { auth: { mode: "api-key", apiKey: "" }, env: { ANTHROPIC_CUSTOM_HEADERS: "x-api-key: other" } }, "no token": { auth: { mode: "claude-subscription", authToken: "" } },
  "a key no header can hold": { auth: { mode: "api-key", apiKey: "k\u6f22" } }, "a key with a line end inside": { auth: { mode: "api-key", apiKey: "k\ny" } }, "a key with a line end after it": { auth: { mode: "api-key", apiKey: "k\u00e9y \n" } }, "a token no header can hold": { auth: { mode: "claude-subscription", authToken: "k\u0001" } },
})) {
  add("claude", "chat", name, [empty], extra);
  add("claude", "chatStream", name, [sse([words + ev("message_stop")])], extra);
  add("claude", "listServedModels", name, [json({ data: [] })], extra);
  add("claude", "healthCheck", name, [json({ data: [] })], extra);
}
const page = (v: object): Reply => json({ data: [{ id: "x" }], ...v });
for (const [name, replies] of Object.entries<Reply[]>({
  "a body of null": [json(null)], "no length": [{ headers: { "content-type": "application/json", "content-length": "0" }, chunks: [] }], "no content": [{ status: 204, chunks: [] }], "text": [raw("hi")], "a number": [json(5)], "an array": [json([1])],
  "no has_more": [page({ last_id: "x" }), page({})], "has_more null": [page({ last_id: "x", has_more: null }), page({})], "has_more a word": [page({ last_id: "x y&z", has_more: "yes" }), page({})], "has_more, no last_id": [page({ has_more: true }), page({})], "has_more, nothing listed": [json({ data: [], has_more: true, last_id: "x" }), page({})], "last_id a number": [page({ last_id: 5, has_more: true }), page({})],
  "data null": [json({ data: null })], "data an object": [json({ data: {} })], "a second page of an object": [page({ last_id: "x!'()*", has_more: true }), json({ data: {} })], "data text": [json({ data: "ab" })], "odd rows": [json({ data: [null, {}, { id: 5, created_at: "junk", lifecycle: "active" }, { id: "b", created_at: "2026-02-01", lifecycle: "deprecated", max_tokens: 0 }] })],
  "the second page fails": [page({ last_id: "x", has_more: true }), refused("no", 404)],
  "busy, retry-after-ms": [json({}, 429, { "retry-after-ms": "5", "retry-after": "9" }), page({})], "busy, retry-after-ms 0": [json({}, 429, { "retry-after-ms": "0", "retry-after": "0.01" }), page({})], "busy, no time that is one": [json({}, 503, { "retry-after": "soon" }), page({})], "busy, a time long ago": [json({}, 503, { "retry-after": "Thu, 01 Jan 1970 00:00:00 GMT" }), page({})],
  "408, then 409": [json({}, 408, { "retry-after-ms": "1" }), json({}, 409, { "retry-after-ms": "1" }), page({})], "500 to the end": [json({ message: "top" }, 500, { "retry-after-ms": "1" })], "told not to retry": [json({}, 500, { "x-should-retry": "false" }), page({})], "told to retry": [json({}, 404, { "x-should-retry": "true", "retry-after-ms": "1" }), page({})],
  "dropped, then well": [nothing, page({})], "cut": [{ chunks: ["{"], broken: true }],
})) for (const method of ["listServedModels", "healthCheck", ...(name.includes("page") || name.includes("rows") ? ["listModels"] : [])]) add("claude", method, name, replies);

for (const [name, body] of Object.entries<Reply>({
  "message": json({ message: "top" }, 400), "message an object": json({ message: { a: 1 } }, 400), "a string": json("str", 403), "an array": json([1], 422), "0": json(0, 400), "null": json(null, 400), "false": json(false, 418), "an empty string": json("", 400), "text": raw("plain words", 404), "nothing": raw("", 401), "error": json({ type: "error", error: { type: "invalid_request_error", message: "m" } }, 413), "message empty": json({ message: "", x: 1 }, 400), "a lone surrogate": raw("{\"message\":\"\\ud83c\"}", 400, "application/json"),
})) {
  add("claude", "chat", `refused with ${name}`, [body]);
  add("claude", "chatStream", `refused with ${name}`, [body]);
}
for (const method of ["chat", "chatStream"]) {
  const ok = method === "chat" ? empty : sse([words + ev("message_stop")]);
  add("claude", method, "a dropped connection", [nothing, ok]);
  add("claude", method, "dropped to the end", [nothing]);
  add("claude", method, "408, then 409", [json({}, 408, { "retry-after": "0.01" }), json({}, 409, { "retry-after": "0.01" }), ok]);
  add("claude", method, "500 to the end", [refused("down", 500)]);
  add("claude", method, "529 to the end", [json({ error: { message: "over" } }, 529, { "retry-after": "0.01" })]);
  add("claude", method, "told not to retry", [json({}, 429, { "x-should-retry": "false" })]);
  add("claude", method, "told to retry", [json({}, 404, { "x-should-retry": "true", "retry-after": "0.01" }), ok]);
  add("claude", method, "a quota that is spent", [json({ error: { message: "usage limit: try after the time out" } }, 429, { "retry-after": "99999" })]);
  add("claude", method, "a quota that is spent, plainly", [json({ error: { message: "usage limit reached" } }, 429, { "retry-after": "99999" })]);
  for (const model of ["claude-opus-4-0", "claude-3-opus-20240229"]) add("claude", method, `model ${model}`, [ok], { model, options: schema });
  add("claude", method, "a chat with tools and no prompt", [ok], { system: "", tools: [{ name: "t", description: "", input_schema: {} }, { name: "u", description: "d", input_schema: { type: "object" } }] });
}

// ── Claude: answers ────────────────────────────────────────────────────────
const one = { input_tokens: 1, output_tokens: 2 };
for (const [name, body] of Object.entries<unknown>({
  "null": null, "content null": { content: null }, "content an object": { content: {} }, "content text": { content: "ab", usage: one }, "a null block": { content: [null] }, "a text without text": { content: [{ type: "text" }, { type: "text", text: null }, { type: "text", text: 5 }], usage: one },
  "tool inputs": { content: [{ type: "tool_use", id: "a", name: "n", input: null }, { type: "tool_use", id: "b", name: "n", input: [1] }, { type: "tool_use", id: "c", name: "n", input: "x" }], usage: one, stop_reason: "tool_use" },
  "no usage": { content: [] }, "usage null": { content: [], usage: null }, "usage of nulls": { content: [], usage: { input_tokens: 3, output_tokens: 4, cache_creation_input_tokens: null, cache_read_input_tokens: null } }, "cache counts": { content: [], usage: { input_tokens: 3, output_tokens: 4, cache_creation_input_tokens: -1, cache_read_input_tokens: 0 } },
  "stop_reason a number": { content: [], usage: one, stop_reason: 5 }, "stop_reason pause_turn": { content: [], usage: one, stop_reason: "pause_turn" },
})) add("claude", "chat", name, [json(body)]);
for (const type of ["application/json; charset=utf-8", " application/json ;x", "application/vnd.api+json", "text/json", "APPLICATION/JSON", ""]) add("claude", "chat", `content type "${type}"`, [{ headers: type === "" ? {} : { "content-type": type }, chunks: [JSON.stringify({ content: [], usage: one })] }]);

const stop = ev("message_stop");
const toolBlock = start + block(0, { type: "tool_use", id: "t", name: "n", input: {} });
const partial = (...parts: string[]): Piece[] => [toolBlock, ...parts.map((p) => change(0, { type: "input_json_delta", partial_json: p })), stop];
const begin = (m: unknown): string => ev("message_start", { message: m });
const all = words + ev("content_block_stop", { index: 0 }) + ev("message_delta", { delta: { stop_reason: "end_turn" }, usage: { output_tokens: 7 } }) + stop;
for (const [name, chunks] of Object.entries<Piece[]>({
  "CRLF": [all.replaceAll("\n", "\r\n")], "only CR": [all.replaceAll("\n", "\r")], "CRLF in parts": Array.from(words.replaceAll("\n", "\r\n") + stop), "mixed ends": [words.replaceAll("}\n\n", "}\n\r\n"), stop.replaceAll("\n\n", "\r\n\n")],
  "every byte a chunk": (Buffer.from(start + block(0, { type: "text", text: "" }) + change(0, { type: "text_delta", text: "é🎉" }) + stop).toString("hex").match(/../gu) ?? []).map((hex) => ({ hex })),
  "byte order marks": [{ hex: "efbbbf" }, words, { hex: "efbbbf" }, stop], "bytes that are not UTF-8": [start, block(0, { type: "text", text: "" }), "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"", { hex: "f09fff" }, "\"}}\n\n", stop],
  "data over lines, comments, odd fields": [start, "event: content_block_start\n: note\nid: 5\ndata:{\"type\":\"content_block_start\",\ndata:  \"index\":0,\ndata: \"content_block\":{\"type\":\"text\",\"text\":\"seed\"}}\nretry\n\n", change(0, { type: "text_delta", text: "!" }), stop],
  "no event name": [start, `data: ${JSON.stringify({ type: "message_stop" })}\n\n`, stop], "a name without data": [start, "event: message_stop\n\n"], "the last event has no end": [start, stop.trimEnd()], "the last event has half an end": [start, stop.slice(0, -1)],
  "other events": [start, ev("ping"), ev("surprise", { a: 1 }), ev("completion"), "event: message\ndata: {\"type\":\"odd\"}\n\n", ev("agent.message"), stop],
  "another type inside": ["event: message_start\ndata: {\"type\":\"message_stop\"}\n\n"], "null data": [start, "event: message_stop\ndata: null\n\n"], "a number": [start, "event: message_stop\ndata: 5\n\n"],
  "not JSON": [start, "event: message_delta\ndata: {\"a\": \n\n", stop], "nothing": [], "only blank lines": ["\n\n\r\n"],
  "stop first": [stop], "two starts": [start, start], "a start after the stop": [start, stop, start], "events after the stop": [words, stop, ev("message_delta", { delta: { stop_reason: "max_tokens" }, usage: { output_tokens: 70, input_tokens: 60, cache_read_input_tokens: 5 } }), change(0, { type: "text_delta", text: "late" })], "two stops": [words, stop, change(0, { type: "text_delta", text: "late" }), stop],
  "no stop": [words], "no stop, no content": [begin({ usage: one })], "no stop, content null": [begin({ content: null, usage: one })],
  "a start without a message": [ev("message_start"), stop], "a start of null": [begin(null), start, stop], "a start with text": [begin("x"), stop], "a start without content": [begin({ usage: one }), stop], "no content, a block starts": [begin({ usage: one }), block(0, { type: "text" })], "no content, a block changes": [begin({ usage: one }), change(0, { type: "text_delta", text: "a" })], "no content, a block stops": [begin({ usage: one }), ev("content_block_stop", { index: 0 }), stop], "content null, a block stops": [begin({ content: null, usage: one }), ev("content_block_stop", { index: 0 }), stop], "content text, a block stops": [begin({ content: "abc", usage: one }), ev("content_block_stop", { index: 0 }), stop],
  "content already there": [begin({ content: [{ type: "text", text: "pre" }], usage: one }), change(0, { type: "text_delta", text: "fix" }), stop], "a null block already there": [begin({ content: [null], usage: one }), stop], "no usage": [begin({ content: [] }), stop], "no usage, then some": [begin({ content: [] }), ev("message_delta", { delta: {}, usage: { output_tokens: 1 } }), stop], "usage null, then some": [begin({ content: [], usage: null }), ev("message_delta", { delta: {}, usage: { output_tokens: 1 } }), stop],
  "a delta without delta": [start, ev("message_delta", { usage: one }), stop], "a delta without usage": [start, ev("message_delta", { delta: {} }), stop], "a delta with every count": [start, ev("message_delta", { delta: { stop_reason: "tool_use" }, usage: { output_tokens: 2, input_tokens: 0, cache_creation_input_tokens: 5, cache_read_input_tokens: null } }), stop],
  "a block of null": [start, block(0, null), change(0, { type: "text_delta", text: "a" }), stop], "a change without delta": [words, ev("content_block_delta", { index: 0 }), stop], "a change of null": [words, change(0, null), stop], "a change without blocks": [start, change(0, { type: "text_delta", text: "a" }), stop],
  "indexes": [words, change(5, { type: "text_delta", text: "a" }), change(-1, { type: "text_delta", text: "b" }), change(0.5, { type: "text_delta", text: "c" }), change(null, { type: "text_delta", text: "d" }), change("0", { type: "text_delta", text: "e" }), stop],
  "the last block speaks": [words, block(1, { type: "thinking", thinking: "" }), change(0, { type: "text_delta", text: "unheard" }), change(1, { type: "thinking_delta", thinking: "t" }), change(1, { type: "signature_delta", signature: "s" }), change(1, { type: "text_delta", text: "no" }), change(0, { type: "input_json_delta", partial_json: "{}" }), change(0, { type: "citations_delta", citation: {} }), change(0, { type: "new_delta" }), stop],
  "a seed of null": [start, block(0, { type: "text", text: null }), change(0, { type: "text_delta", text: "a" }), stop], "a server tool": [start, block(0, { type: "server_tool_use", id: "s", name: "w", input: {} }), change(0, { type: "input_json_delta", partial_json: "{\"q\":1}" }), stop],
  "error": [words, `event: error\ndata: ${JSON.stringify({ type: "error", error: { type: "overloaded_error", message: "Overloaded" } })}\n\n`, stop], "error null": [start, "event: error\ndata: null\n\n"], "error 0": [start, "event: error\ndata: 0\n\n"], "error text": [start, "event: error\ndata: \"x\"\n\n"], "error with a message": [start, "event: error\ndata: {\"message\":\"top\"}\n\n"], "error without data": [start, "event: error\n\n"], "error, not JSON": [start, "event: error\ndata: plain\ndata: words\n\n"],
  "partial: slowly": partial("", "{", "\"pa", "th\"", ":", " \"a\\", "\"b\\u00", "e9\"", ", \"n\": -", "1", ".", "5", "e", "-", "3, \"t\": tr", "ue, \"l\": [", "1,", "{\"d\":nul", "l}", "]}"),
  "partial: strange": partial("{\"a\": 1}}", "]"), "partial: letters": partial("{\"a\": undefined, \"b\": 2"), "partial: only a comma": partial(","), "partial: a string alone": partial("\"abc"), "partial: backslashes": partial("\\{\"a\\\\\": \"\\"), "partial: a closer without an opener": partial("}"), "partial: numbers": partial("[.5, 01"), "partial: surrogates": partial("{\"a\":\"\\ud83c", "\\udf89\"}"), "partial: null": [toolBlock, change(0, { type: "input_json_delta", partial_json: null }), stop], "partial: a tool, no input": [toolBlock, stop], "partial: not an object": partial("[1, 2]"),
})) add("claude", "chatStream", name, [sse(chunks)]);
add("claude", "chatStream", "cut after an event with one line end", [sse([words, "event: ping\ndata: {}\n"], { broken: true })]);
add("claude", "chatStream", "cut after CR ends", [sse([words.replaceAll("\n", "\r")], { broken: true })]);
add("claude", "chatStream", "cut after mixed ends", [sse([words.replaceAll("}\n\n", "}\n\r\n")], { broken: true })]);

// ── Statuses, waits and codings ────────────────────────────────────────────
for (const vendor of ["openai", "ollama", "claude"]) {
  const ok = vendor === "claude" ? empty : vendor === "ollama" ? json({ message: { content: "fine" } }) : good;
  for (const status of [402, 408, 409, 504, 529]) add(vendor, "chat", `status ${status}, then well`, [refused("later", status), ok]);
  for (const after of ["0", "-1", "1e-2", " 0.01 ", "soon", "Thu, 01 Jan 1970 00:00:00 GMT", "", "0x1"]) add(vendor, "chat", `Retry-After "${after}"`, [json({ error: { message: "slow" } }, 429, { "retry-after": after }), ok]);
  for (const words of ["You exceeded your current quota, insufficient_quota", "weekly limit reached, resets in 3 days", "credit balance is too low", "daily request limit", "billing hard limit"]) add(vendor, "chat", `429: ${words}`, [refused(words, 429), ok]);
  add(vendor, "chat", "a gzip body", [{ headers: { "content-type": "application/json", "content-encoding": "gzip" }, chunks: [{ hex: gzipSync(ok.chunks[0]).toString("hex") }] }]);
  add(vendor, "chat", "a gzip body that is not", [{ headers: { "content-type": "application/json", "content-encoding": "gzip" }, chunks: ["plain"] }]);
}
add("openai", "chatStream", "a gzip stream", [{ headers: { "content-type": "text/event-stream", "content-encoding": "gzip" }, chunks: [{ hex: gzipSync(a + z + done).toString("hex") }] }]);
add("claude", "chatStream", "a gzip stream", [{ headers: { "content-type": "text/event-stream", "content-encoding": "gzip" }, chunks: [{ hex: gzipSync(all).toString("hex") }] }]);

// ── Values JSON can write and a program seldom meets ───────────────────────
const deep = "[".repeat(1500) + "]".repeat(1500);
for (const vendor of ["openai", "gemini", "kimi", "deepseek", "minimax"]) {
  add(vendor, "chat", "odd JSON", [raw(`{"choices":[{"message":{"content":"a","content":"b","tool_calls":[{"id":"a","function":{"name":"n","arguments":"{\\"__proto__\\":{\\"a\\":1},\\"2\\":0,\\"1\\":-0,\\"e\\":1e400,\\"a\\":1,\\"a\\":2}"}},{"id":"b","function":{"name":"n","arguments":"{\\"a\\":${deep}}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":1.5e3,"completion_tokens":-0,"total_tokens":7}}`)]);
  add(vendor, "healthCheck", "null", [json(null)]);
  add(vendor, "healthCheck", "not JSON", [raw("<html>")]);
  add(vendor, "healthCheck", "500, then well", [raw("", 500), json({})]);
  add(vendor, "chatStream", "a refusal of the stream", [refused("no stream", 404)]);
  add(vendor, "chatStream", "JSON in place of a stream", [json(message({ content: "whole" }))]);
}
add("claude", "chat", "odd JSON", [raw(`{"content":[{"type":"tool_use","id":"a","name":"n","input":{"__proto__":{"a":1},"2":0,"1":-0,"a":${deep}}}],"usage":{"input_tokens":1,"output_tokens":-0},"stop_reason":"tool_use"}`, 200, "application/json")]);
add("claude", "chatStream", "JSON in place of a stream", [json({ content: [], usage: one })]);
add("claude", "chat", "events in place of JSON", [sse([all])]);

// ── Whitespace that is not a space ─────────────────────────────────────────
const wide = "\u00a0\ufeff\u2028\u3000";
add("openai", "chatStream", "wide spaces", [sse([`data:${wide}${JSON.stringify({ choices: [{ delta: { content: "w" } }] })}${wide}\n`, `${wide}data: {}\n`, `data: [DONE]${wide}\n`, z])]);
add("openai", "chatStream", "/responses wide spaces", [sse([`event:${wide}response.output_text.delta${wide}\ndata:${wide}{"delta":"w"}${wide}\n\n`, `${wide}\n\n`, said])], { auth: held });
add("claude", "chatStream", "wide spaces", [sse([start, `event: message_stop${wide}\ndata: {}\n\n`, "event:  message_stop\ndata: {}\n\n", `event: message_stop\ndata:\t{"type":"message_stop"} \n\n`])]);
add("openai", "chat", "a wide answer", [raw(`${wide}{}`)]);

// ── The auth file at its edges ─────────────────────────────────────────────
for (const [name, tokens] of Object.entries<Record<string, unknown>>({
  "exp a string": { access_token: token({ exp: "1000" }), account_id: "acct" },
  "a token of two parts": { access_token: "a.b", account_id: "acct" }, "a token whose claims are a list": { access_token: `h.${Buffer.from("[1]").toString("base64url")}.s`, account_id: "acct" },
  "a token that is a number": { access_token: 5, account_id: "acct" }, "tokens with spaces": { access_token: " tok ", account_id: " acct " }, "an account in the claims": { access_token: token({ exp: 32503680000, "https://api.openai.com/auth": { chatgpt_account_id: "acct-claim" } }) },
  "an account in the id token": { access_token: "opaque", id_token: token({ "https://api.openai.com/auth": { chatgpt_account_id: "acct-id" } }) },
})) {
  add("openai", "chat", `auth file: ${name}`, [sse([said, ended])], authFile(tokens));
}
