// Records the agent rows of the original's registry, and what its delegation and swarm tools say
// of themselves. Run through record.mjs.
import Database from "better-sqlite3";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { AgentRegistry } from "../../../../src/agents/multi/agent-registry.js";
import { createDelegationTools } from "../../../../src/agents/multi/delegation/delegation-tool.js";
import { createSwarmTool } from "../../../../src/agents/multi/delegation/swarm-tool.js";

const record = recorder("W8-DEL1 agents");
const agent = (id: string, chat: string, over: Record<string, unknown> = {}) => ({
  id, key: `web:${chat}`, channelType: "web", chatId: chat, status: "active",
  createdAt: 1000, lastActivity: 1000, budgetCapUsd: 5, memoryEntryCount: 0, ...over,
});

type Op = [string, ...unknown[]];
const registries: Array<[string, Op[]]> = [
  ["a key met again keeps its id and creation time", [
    ["upsert", agent("a1", "chat-1")],
    ["upsert", agent("a2", "chat-1", { chatId: "moved", status: "stopped", createdAt: 9, lastActivity: 2000, budgetCapUsd: 0.125, memoryEntryCount: 3 })],
    ["getByKey", "web:chat-1"], ["getById", "a1"], ["getById", "a2"], ["count"],
  ]],
  ["updates and order of creation", [
    ["upsert", agent("late", "l", { createdAt: 30 })],
    ["upsert", agent("early", "e", { createdAt: 10, budgetCapUsd: 1e-7 })],
    ["upsert", agent("unicode", "çay 🐝", { createdAt: 20 })],
    ["updateStatus", "early", "budget_exceeded"],
    ["updateLastActivity", "late", 123456789012],
    ["updateMemoryCount", "late", 7],
    ["updateStatus", "nobody", "stopped"],
    ["getAll"], ["getByKey", "web:none"], ["count"],
  ]],
];
for (const [name, ops] of registries) {
  await record.caseAsync(name, "registry", { ops }, async () => {
    const db = new Database(":memory:");
    const registry = new AgentRegistry(db) as unknown as Record<string, (...args: unknown[]) => unknown> & { initialize: () => void };
    registry.initialize();
    const answers = ops.map(([op, ...args]) => registry[op]!(...args) ?? null);
    return { answers, rows: db.prepare("SELECT * FROM agents ORDER BY id").all(), schema: db.prepare("SELECT type, name, sql FROM sqlite_master ORDER BY name").all() };
  });
}

const types = [
  { name: "code_review", tier: "cheap", timeoutMs: 60000, maxIterations: 8 },
  { name: "deep_static_analysis", tier: "premium", timeoutMs: 1000, maxIterations: 2, systemPrompt: "Look hard.\n\"Twice\"." },
];
for (const [name, given, depth, max] of [
  ["root", types, 0, 2], ["one below the limit", types, 1, 2], ["at the limit", types, 2, 2], ["no types", [], 0, 2],
] as Array<[string, typeof types, number, number]>) {
  await record.caseAsync(name, "tools", { types: given, depth, max }, async () =>
    [...createDelegationTools(given as never, {} as never, "p" as never, depth, max), ...createSwarmTool(given as never, {} as never, "p" as never, depth, max)]
      .map((tool) => ({ name: tool.name, description: tool.description, inputSchema: tool.inputSchema, metadata: tool.metadata })),
  );
}
record.write();
