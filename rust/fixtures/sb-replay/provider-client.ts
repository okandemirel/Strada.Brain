// The original's OpenAI provider against the sink: one plain call and one stream, and what it
// made of the answers. The key is invented and built from parts.
import { OpenAIProvider } from "../../../src/agents/providers/openai.js";
import { createLogger } from "../../../src/utils/logger.js";

createLogger("error", "client.log");

const provider = new OpenAIProvider(
  ["sk", "invented", "sink"].join("-"),
  "invented-model",
  `${process.env["SB_SINK_ORIGIN"]}/v1`,
);
const messages = [{ role: "user" as const, content: "Say hello, then look at notes.txt." }];
const shown = ({ text, toolCalls, stopReason, usage }: any) => ({
  text,
  toolCalls: toolCalls?.map(({ id, name, input }: any) => ({ id, name, input })),
  stopReason,
  tokens: [usage?.inputTokens, usage?.outputTokens],
});
const whole = await provider.chat("Be brief.", messages, []);
const chunks: string[] = [];
const streamed = await provider.chatStream("Be brief.", messages, [], (chunk) => chunks.push(chunk));
console.log(JSON.stringify({ whole: shown(whole), streamed: shown(streamed), chunks }));
process.exit(0);
