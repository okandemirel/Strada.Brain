// What the tools that pass the input on do with `null`, lists and scalars in the original: a
// plugin tool, a tool of an MCP server (the repository's probe server) and a Strada.MCP tool.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../src/utils/logger.js";
import { connectMcpServer } from "../../../../src/mcp/mcp-client.js";
import { PluginLoader } from "../../../../src/agents/plugins/plugin-loader.js";
import { BrowserAutomationTool } from "../../../../src/agents/tools/browser-automation.js";
import { holdToOwnerLimits } from "../../../../src/core/bootstrap-stages/device-installer.js";
import { DelegationTool } from "../../../../src/agents/multi/delegation/delegation-tool.js";
import { SwarmTool } from "../../../../src/agents/multi/delegation/swarm-tool.js";
import { AgentStatusTool } from "../../../../src/agents/tools/agent-status.js";
import { LearningStatsTool } from "../../../../src/agents/tools/learning-stats.js";
import { registerStradaMcpTools } from "../../../../src/core/strada-mcp-tool-loader.js";

const root = realpathSync(mkdtempSync(join(tmpdir(), "null1t-")));
createLogger("error", join(root, "log"));
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W12-NULL1-tools");
const context = { projectPath: root, workingDirectory: root, readOnly: false } as never;
const inputs: [string, unknown][] = [
  ["null", null], ["empty list", []], ["list", ["a"]], ["text", "x"], ["number", 7], ["true", true],
];
const outcome = async (work: () => Promise<any>) => {
  try {
    const result = await work();
    return { content: String(result.content), isError: result.isError ?? false };
  } catch (error: any) {
    return { thrown: String(error.name), message: String(error.message) };
  }
};

// A plugin.
const plugin = join(root, "plugins", "echo");
mkdirSync(plugin, { recursive: true });
writeFileSync(join(plugin, "plugin.json"), JSON.stringify({ name: "echo", version: "1.0.0", description: "Test", entry: "index.mjs" }));
const code = `export const tools = [
  { name: "seen", description: "d", inputSchema: { type: "object", properties: {} },
    execute: async (input) => ({ content: "seen " + JSON.stringify(input) }) },
  { name: "reads", description: "d", inputSchema: { type: "object", properties: {} },
    execute: async (input) => ({ content: "read " + input.text }) },
];
`;
writeFileSync(join(plugin, "index.mjs"), code);
rec.case("the plugin", "plugin-code", null, () => code);
const loaded = await new PluginLoader([join(root, "plugins")]).loadAll();
for (const tool of loaded) {
  for (const [label, input] of inputs) {
    await rec.caseAsync(`plugin ${tool.name} ${label}`, "plugin", { tool: tool.name, input }, () => outcome(() => tool.execute(input as never, context)));
  }
}

// An MCP server.
const probe = resolve(import.meta.dirname, "../../../../tests/fixtures/mcp/probe-server.mjs");
const connection = await connectMcpServer({ name: "probe", command: process.execPath, args: [probe], startupTimeoutMs: 60_000 });
for (const tool of connection.tools) {
  for (const [label, input] of inputs) {
    await rec.caseAsync(`mcp ${tool.name} ${label}`, "mcp", { tool: tool.name, input }, () => outcome(() => tool.execute(input as never, context)));
  }
}
await connection.close();

// Strada.MCP tools, over what the adapter asks before it calls one.
const schema = { type: "object", properties: { projectPath: { type: "string" }, count: { type: "number" } } };
const strada = async (name: string, metadata: Record<string, unknown>, runtime: unknown, calls: number, hang = false, timeoutMs = 60_000) => {
  const seen: unknown[] = [];
  let adapter: any;
  registerStradaMcpTools(
    { has: () => false, register: (tool: any) => { adapter = tool; } } as never,
    [{ name, description: "d", inputSchema: schema, metadata: { category: "unity", dangerous: false, readOnly: false, requiresBridge: false, timeoutMs, ...metadata },
      execute: (input: unknown) => { seen.push(input); return hang && seen.length === 1 ? new Promise(() => {}) : Promise.resolve({ content: "ran " + JSON.stringify(input) }); } }] as never,
    runtime as never,
  );
  return { seen, adapter };
};
const runtime = (over: Record<string, unknown>) => ({
  isDormant: () => false, tryLazyReconnect: async () => false,
  getToolAvailability: () => ({ available: true }), registerTool: () => {},
  createToolExecutionContext: (c: any) => ({ ...c, unityBridgeConnected: false }),
  refreshIntegrationState: () => {}, editorProjectPath: () => undefined, ...over,
});
const worlds: [string, Record<string, unknown>, Record<string, unknown> | undefined][] = [
  ["bare", {}, undefined],
  ["runtime", {}, {}],
  ["bridge dormant", { requiresBridge: true }, { isDormant: () => true }],
  ["unavailable", {}, { getToolAvailability: () => ({ available: false, availabilityReason: "no bridge" }) }],
];
for (const [world, metadata, over] of worlds) {
  for (const [label, input] of inputs) {
    await rec.caseAsync(`strada ${world} ${label}`, "strada", { world, input }, async () => {
      const { seen, adapter } = await strada("unity_thing", metadata, over && runtime(over), 1);
      const answer = await outcome(() => adapter.execute(input as never, context));
      return { ...answer, given: seen };
    });
  }
}
// A call that timed out and has not returned holds the next one back, before the input is read.
await rec.caseAsync("strada orphaned null", "strada", { world: "orphaned", input: null }, async () => {
  const { seen, adapter } = await strada("unity_thing", {}, undefined, 2, true, 5);
  await adapter.execute({} as never, context);
  const answer: any = await outcome(() => adapter.execute(null as never, context));
  return { ...answer, content: answer.content?.replace(/\(started [^)]*\)/, "(started <ago>)").replace(/retry after [^,]*,/, "retry after <then>,"), given: seen.length };
});
// The delegation tools and `agent_status`, which are not in the registry's own list.
const manager = { delegate: async (request: any) => ({ content: "done " + JSON.stringify([request.task, request.context]), metadata: {} }), getActiveDelegations: () => [] };
const types = [{ name: "research", tier: "cheap", timeoutMs: 1000, maxIterations: 1, gated: false }];
const metrics = { getSnapshot: () => ({ uptime: 0, totalMessages: 0, totalTokens: { input: 0, output: 0 }, activeSessions: 0, toolCallCounts: {}, toolErrorCounts: {}, recentToolCalls: [], securityStats: { secretsSanitized: 0, toolsBlocked: 0 } }) };
const others: [string, any][] = [
  ["delegate_research", new DelegationTool(types[0] as never, manager as never, "p" as never, 1)],
  ["swarm_tasks", new SwarmTool(types as never, manager as never, "p" as never, 1)],
];
for (const [name, tool] of others) {
  for (const [label, input] of inputs) {
    await rec.caseAsync(`${name} ${label}`, "delegation", { tool: name, input }, () => outcome(() => tool.execute(input as never, context)));
  }
}
// The per-minute limit is counted before the input is read.
const status = new AgentStatusTool(metrics as never, () => 0, () => []);
for (const [name, tool] of [["agent_status", status], ["learning_stats", new LearningStatsTool({})]] as [string, any][]) {
  await rec.caseAsync(`${name} limited`, "limited", { tool: name }, async () => {
    const said: unknown[] = [];
    for (let i = 0; i < 12; i++) said.push(await outcome(() => tool.execute(null as never, context)));
    return [said[0], said[9], said[10], said[11]];
  });
}
await rec.caseAsync("browser_automation limited", "limited", { tool: "browser_automation" }, async () => {
  const browser = new BrowserAutomationTool();
  const said: any[] = [];
  do said.push(await outcome(() => browser.execute(null as never, context)));
  while (!String(said.at(-1).content ?? "").startsWith("Rate limit") && said.length < 500);
  browser.dispose();
  return { first: said[0], refusedAt: said.length, refused: said.at(-1) };
});
// The install tool held to the owner's limits spreads its input into a new object first.
const install = { execute: async (input: unknown) => ({ content: "ran " + JSON.stringify(input) }) };
holdToOwnerLimits({ get: () => install } as never, {});
for (const [label, input] of [...inputs, ["longer text", "ab"]] as [string, unknown][]) {
  await rec.caseAsync(`held ${label}`, "held", { input }, () => outcome(() => (install.execute as any)(input, context)));
}
rec.write();
rmSync(root, { recursive: true, force: true });
process.exit(0);
