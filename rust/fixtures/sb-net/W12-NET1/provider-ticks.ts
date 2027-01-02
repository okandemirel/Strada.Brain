// The microtask turns one `chat` and one `chatStream` of each provider client take over an
// answer that is already there, and the order the two settle in when they are made together.
// `sb-providers/tests/w12_net1_ticks.rs` plays the same.
//
//   env -i PATH="$PATH" HOME="$(mktemp -d)" LANG=en_US.UTF-8 TZ=UTC \
//     node --import tsx rust/fixtures/sb-net/W12-NET1/provider-ticks.ts rust/fixtures/sb-net/W12-NET1/provider-ticks.json
import { writeFileSync } from "node:fs";
import { fence } from "../../../crates/sb-replay/node/fence.mjs";

/* eslint-disable @typescript-eslint/no-explicit-any */

fence((what: string) => new Error(`no network while recording (${what})`), () => false);

const event = (type: string, data: object) => `event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`;
const data = (value: object) => `data: ${JSON.stringify(value)}\n\n`;
const usage = { input_tokens: 1, output_tokens: 1 };
const claudeMessage = { id: "msg_1", type: "message", role: "assistant", model: "m", content: [{ type: "text", text: "ok" }], stop_reason: "end_turn", usage };
const claudeStream = [
  event("message_start", { message: { ...claudeMessage, content: [], stop_reason: null } }),
  event("content_block_start", { index: 0, content_block: { type: "text", text: "" } }),
  event("content_block_delta", { index: 0, delta: { type: "text_delta", text: "ok" } }),
  event("content_block_stop", { index: 0 }),
  event("message_delta", { delta: { stop_reason: "end_turn" }, usage: { output_tokens: 1 } }),
  event("message_stop", {}),
].join("");
const completion = { choices: [{ message: { role: "assistant", content: "ok" }, finish_reason: "stop" }], usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 } };
const completionStream = data({ choices: [{ delta: { content: "ok" }, finish_reason: null }] }) + data({ choices: [{ delta: {}, finish_reason: "stop" }] }) + "data: [DONE]\n\n";
const responsesStream =
  event("response.output_text.delta", { delta: "ok" }) +
  event("response.completed", { response: { status: "completed", output: [{ type: "message", content: [{ type: "output_text", text: "ok" }] }], usage } });
const ollama = { message: { role: "assistant", content: "ok" }, done: true, prompt_eval_count: 1, eval_count: 1 };

const answers: Record<string, { chat: string; stream: string }> = {
  claude: { chat: JSON.stringify(claudeMessage), stream: claudeStream },
  openai: { chat: JSON.stringify(completion), stream: completionStream },
  "openai subscription": { chat: responsesStream, stream: responsesStream },
  ollama: { chat: JSON.stringify(ollama), stream: `${JSON.stringify(ollama)}\n` },
};

let answering = "";
globalThis.fetch = ((_input: any, init?: any) => {
  const streamed = /"stream":\s*true/u.test(String(init?.body ?? ""));
  const body = answers[answering]![streamed ? "stream" : "chat"];
  const type = body.startsWith("{") && !streamed ? "application/json" : "text/event-stream";
  return Promise.resolve(new Response(body, { status: 200, headers: { "content-type": type } }));
}) as typeof fetch;

const src = "../../../../src";
const { createLogger } = await import(`${src}/utils/logger.js`);
const logger = createLogger("error", "/dev/null");
for (const level of ["error", "warn", "info", "debug"] as const) (logger as any)[level] = () => {};
const { ClaudeProvider } = await import(`${src}/agents/providers/claude.js`);
const { OpenAIProvider } = await import(`${src}/agents/providers/openai.js`);
const { OllamaProvider } = await import(`${src}/agents/providers/ollama.js`);

const providers: Record<string, () => any> = {
  claude: () => new ClaudeProvider("invented", "claude-sonnet-5"),
  openai: () => new OpenAIProvider("invented", "gpt-5.2", "http://answers.invalid/v1"),
  "openai subscription": () => new OpenAIProvider({ mode: "chatgpt-subscription", accessToken: "invented", accountId: "account" }, "gpt-5.2"),
  ollama: () => new OllamaProvider("llama3", "http://answers.invalid"),
};
const ask = (provider: any, method: string) =>
  method === "chat" ? provider.chat("system", [{ role: "user", content: "hi" }], []) : provider.chatStream("system", [{ role: "user", content: "hi" }], [], () => {});

/** The turns until `made` settles; `"later"` where it takes more than microtasks. */
async function turns(made: Promise<unknown>): Promise<number | string> {
  let done = false;
  made.then(() => (done = true), () => (done = true));
  let count = 0;
  while (!done && count < 5_000) {
    await null;
    count++;
  }
  await made;
  return count < 5_000 ? count : "later";
}

const out: unknown[] = [];
for (const [name, make] of Object.entries(providers)) {
  answering = name;
  const provider = make();
  const methods = ["chatStream", "chat"].filter((method) => typeof provider[method] === "function");
  // The first call of a client loads what it loads.
  for (const method of methods) await ask(provider, method);
  const counted: Record<string, number | string> = {};
  for (const method of methods) counted[method] = await turns(ask(provider, method));
  const order: string[] = [];
  await Promise.all(methods.map((method) => ask(provider, method).then(() => order.push(method))));
  out.push({ name, answers: answers[name], turns: counted, order });
}
writeFileSync(process.argv[2]!, `${JSON.stringify(out, null, 1)}\n`);
process.exit(0);
