// Whole turns of the orchestrator: handleMessage with a scripted provider, tools and channel.
// A case records what reaches the channel, what each provider call was sent, which tools ran,
// what memory was given and the session file.
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";

createLogger("error", join(tmpdir(), "ag2-turn.log"));
pin({ now: 1_800_000_000_000, seed: 8 });
const rec = recorder("W8-AG2-turn");

const fnv = (text: string) => {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193) >>> 0;
  return h;
};

const capabilities = () => ({ maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true });
const usage = { inputTokens: 12, outputTokens: 5, totalTokens: 17 };

/** Ids, instants and the run's folder differ from run to run. */
const mask = (value: unknown, project: string): unknown =>
  JSON.parse(
    JSON.stringify(value)
      .split(project).join("<project>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z/g, "<date>")
      .replace(/(?<![\d.])1[6-9]\d{11}(?![\d.])/g, "0"),
  );

async function turns(input: any) {
  ProviderHealthRegistry.resetInstance();
  const project = mkdtempSync(join(tmpdir(), "ag2-"));
  const trace: unknown[] = [];
  const replies: any[] = [...input.replies];
  const provider = {
    name: "mock",
    capabilities: capabilities(),
    chat: async (system: string, messages: any[], tools: any[]) => {
      trace.push(["chat", JSON.parse(JSON.stringify(messages)), tools.map((t) => t.name)]);
      const reply = replies.shift() ?? { text: "**DONE** nothing left." };
      if (reply.throws) throw new Error(reply.throws);
      const toolCalls = reply.calls ?? [];
      return { text: reply.text ?? "", toolCalls, stopReason: toolCalls.length ? "tool_use" : "end_turn", usage };
    },
  };
  const tools = input.tools.map((t: any) => ({
    name: t.name,
    description: `the ${t.name} tool`,
    inputSchema: { type: "object", properties: {} },
    execute: async (args: unknown) => {
      trace.push(["tool", t.name, args]);
      return { content: t.content ?? `${t.name} done`, isError: !!t.isError };
    },
  }));
  const channel: any = {
    name: "cli",
    sendText: async (chatId: string, text: string) => { trace.push(["text", chatId, text]); },
    sendMarkdown: async (chatId: string, markdown: string) => { trace.push(["markdown", chatId, markdown]); },
  };
  if (input.confirm !== undefined) {
    channel.requestConfirmation = async (request: any) => {
      trace.push(["confirm", request.question, request.options, request.details ?? null]);
      return input.confirm;
    };
    channel.onMessage = () => {};
  }
  const stored: unknown[] = [];
  const memoryManager = {
    retrieve: async () => ({ kind: "ok", value: [] }),
    getCachedAnalysis: async () => ({ kind: "ok", value: null }),
    storeConversation: async (chatId: string, summary: string) => { stored.push([chatId, summary]); return { kind: "ok", value: "m" }; },
  };
  const orchestrator: any = new Orchestrator({
    providerManager: {
      getProvider: () => provider,
      getProviderByName: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      listAvailable: () => [{ name: "mock", label: "mock", defaultModel: "default" }],
      shutdown: () => {},
    } as never,
    tools,
    channel,
    projectPath: project,
    memoryDbPath: join(project, "memory"),
    memoryManager: memoryManager as never,
    readOnly: false,
    requireConfirmation: !!input.requireConfirmation,
    streamingEnabled: false,
  } as never);
  for (const [i, text] of input.messages.entries()) {
    try {
      await orchestrator.handleMessage({ channelType: "cli", chatId: "chat-1", userId: "user-1", text, timestamp: new Date() });
      trace.push(["handled", i]);
    } catch (error) {
      trace.push(["threw", i, String((error as Error).message)]);
    }
  }
  await orchestrator.dispose();
  const sessions = join(project, "memory", "sessions");
  const files = existsSync(sessions)
    ? readdirSync(sessions).sort().map((name) => [name, JSON.parse(readFileSync(join(sessions, name), "utf8"))])
    : [];
  const result = mask({ trace, stored, files }, project);
  rmSync(project, { recursive: true, force: true });
  return result;
}

const call = (id: string, name: string, input: object = {}) => ({ id, name, input });
const TOOLS = [{ name: "file_read", content: "class Tower {}" }, { name: "file_write" }, { name: "shell_exec", content: "ok" }, { name: "batch_execute" }];

const scenarios: Array<[string, any]> = [
  ["plain answer", { messages: ["How many towers are there?"], replies: [{ text: "**DONE** three towers." }] }],
  ["read then answer", {
    messages: ["Look at the tower class"],
    replies: [
      { text: "Reading it.", calls: [call("c1", "file_read", { path: "Tower.cs" })] },
      { text: "**DONE** it is an empty class." },
    ],
  }],
];

for (const [name, world] of scenarios) {
  const input = { tools: TOOLS, ...world };
  await rec.caseAsync(name, "turns", input, () => turns(input));
}
rec.write();
process.exit(0);
