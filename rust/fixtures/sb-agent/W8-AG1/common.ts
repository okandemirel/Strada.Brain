// The orchestrator as the recording scripts build it, and what they read of it.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";
import { Orchestrator } from "../../../../src/agents/orchestrator.js";

export const logger = createLogger("debug", join(tmpdir(), "ag1.log"));

let last: unknown;
/** The log lines since the last call. */
export function logs(): string[] {
  const all = getLogRingBuffer();
  const from = last === undefined ? 0 : all.lastIndexOf(last as any) + 1;
  if (last !== undefined && from === 0) throw new Error("the log ring lost the last line read");
  const fresh = all.slice(from);
  if (all.length > 0) last = all[all.length - 1];
  return fresh.map((e) => `${e.level}|${e.message}|${JSON.stringify(e.meta ?? {})}`);
}

export const capabilities = (vision = false) => ({ maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision, systemPrompt: true });

export const channel = (sent: unknown[] = []) => ({
  name: "cli",
  sendText: async (chatId: string, text: string) => { sent.push(["text", chatId, text]); },
  sendMarkdown: async (chatId: string, markdown: string) => { sent.push(["markdown", chatId, markdown]); },
});

export function providers(provider: any = { name: "mock", capabilities: capabilities(), chat: async () => ({}) }, extra: Record<string, unknown> = {}) {
  return {
    getProvider: () => provider,
    getProviderByName: () => provider,
    getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
    listAvailable: () => [{ name: "mock", label: "mock", defaultModel: "default" }],
    shutdown: () => {},
    ...extra,
  };
}

export function build(options: Record<string, unknown> = {}): any {
  return new Orchestrator({
    providerManager: providers() as never,
    tools: [],
    channel: channel() as never,
    projectPath: "/project",
    readOnly: false,
    requireConfirmation: false,
    ...options,
  } as never) as any;
}
