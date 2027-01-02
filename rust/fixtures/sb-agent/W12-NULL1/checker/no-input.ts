// A call whose arguments are missing (`undefined`: an answer whose tool block has no `input`),
// handed to every tool of the original, and what its trackers and its emit make of `undefined`,
// `null`, lists and scalars.
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pin, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { createLogger } from "../../../../../src/utils/logger.js";
import { ToolRegistry } from "../../../../../src/core/tool-registry.js";
import { Orchestrator } from "../../../../../src/agents/orchestrator.js";
import { connectMcpServer } from "../../../../../src/mcp/mcp-client.js";
import { PluginLoader } from "../../../../../src/agents/plugins/plugin-loader.js";
import { BrowserAutomationTool } from "../../../../../src/agents/tools/browser-automation.js";
import { holdToOwnerLimits } from "../../../../../src/core/bootstrap-stages/device-installer.js";
import { DelegationTool } from "../../../../../src/agents/multi/delegation/delegation-tool.js";
import { SwarmTool } from "../../../../../src/agents/multi/delegation/swarm-tool.js";
import { AgentStatusTool } from "../../../../../src/agents/tools/agent-status.js";
import { LearningStatsTool } from "../../../../../src/agents/tools/learning-stats.js";
import { registerStradaMcpTools } from "../../../../../src/core/strada-mcp-tool-loader.js";
import { trackAndRecordToolResults } from "../../../../../src/agents/orchestrator-tool-execution.js";
import { SelfVerification } from "../../../../../src/agents/autonomy/self-verification.js";
import { StradaConformanceGuard } from "../../../../../src/agents/autonomy/strada-conformance.js";
import { TaskPlanner } from "../../../../../src/agents/autonomy/task-planner.js";
import { ErrorRecoveryEngine } from "../../../../../src/agents/autonomy/error-recovery.js";
import { ExecutionJournal } from "../../../../../src/agents/autonomy/execution-journal.js";

const root = realpathSync(mkdtempSync(join(tmpdir(), "null1c-")));
createLogger("error", join(root, "log"));
pin({ now: 1_800_000_000_000, seed: 5 });
const rec = recorder("W12-NULL1-checker-no-input");
const vaults = { get: () => undefined, list: () => [], register: () => {}, resolveVaultForPath: () => undefined, resolveDefaultVault: () => undefined };
const context = { projectPath: root, workingDirectory: root, readOnly: false, vaultRegistry: vaults };
const outcome = async (work: () => Promise<any>) => {
  try {
    const result = await work();
    return { content: String(result.content), isError: result.isError ?? false };
  } catch (error: any) {
    return { thrown: String(error.name), message: String(error.message) };
  }
};

// Every tool of the registry and every bundled skill. What one answers is the machine's own.
const memory = { retrieve: async () => ({ kind: "ok", value: [] }), storeNote: async () => {}, cacheAnalysis: async () => {} };
const rag = { indexProject: async () => ({}), search: async () => [], getStats: () => ({}) };
const registry = new ToolRegistry();
await registry.initialize({} as never, { memoryManager: memory, ragPipeline: rag, vaultRegistry: vaults } as never);
await registry.waitForRegistrations?.();
const tools: any[] = registry.getToolInventory().map((t) => registry.get(t.name)!);
for (const skill of ["file-utils", "github-utils", "hello-world", "json-utils", "system-info", "unity-helpers", "web-search"]) {
  const module: any = await import(`../../../../../src/skills/bundled/${skill}/index.js`);
  tools.push(...(module.tools ?? module.default));
}
for (const tool of tools) {
  for (const [world, extra] of [["vault", {}], ["no vault", { vaultRegistry: undefined }]] as const) {
    await rec.caseAsync(`${tool.name} ${world}`, "built-in", { tool: tool.name, vault: world === "vault" }, async () => {
      const out: any = await outcome(() => tool.execute(undefined, { ...context, ...extra }));
      return out.thrown ? out : "answered";
    });
  }
}

// The tools that answer for themselves.
const plugin = join(root, "plugins", "echo");
mkdirSync(plugin, { recursive: true });
writeFileSync(join(plugin, "plugin.json"), JSON.stringify({ name: "echo", version: "1.0.0", description: "Test", entry: "index.mjs" }));
writeFileSync(join(plugin, "index.mjs"), `export const tools = [
  { name: "seen", description: "d", inputSchema: { type: "object", properties: {} },
    execute: async (input) => ({ content: typeof input }) },
  { name: "reads", description: "d", inputSchema: { type: "object", properties: {} },
    execute: async (input) => ({ content: "read " + input.text }) },
];
`);
for (const tool of await new PluginLoader([join(root, "plugins")]).loadAll()) {
  await rec.caseAsync(`plugin ${tool.name}`, "plugin", { tool: tool.name }, () => outcome(() => tool.execute(undefined as never, context as never)));
}
const probe = resolve(import.meta.dirname, "../../../../../tests/fixtures/mcp/probe-server.mjs");
const connection = await connectMcpServer({ name: "probe", command: process.execPath, args: [probe], startupTimeoutMs: 60_000 });
for (const tool of connection.tools) {
  await rec.caseAsync(`mcp ${tool.name}`, "mcp", { tool: tool.name }, () => outcome(() => tool.execute(undefined as never, context as never)));
}
await connection.close();
let adapter: any;
registerStradaMcpTools(
  { has: () => false, register: (tool: any) => { adapter = tool; } } as never,
  [{ name: "unity_thing", description: "d", inputSchema: { type: "object", properties: {} },
    metadata: { category: "unity", dangerous: false, readOnly: false, requiresBridge: false, timeoutMs: 60_000 },
    execute: async () => ({ content: "ran" }) }] as never,
  undefined as never,
);
await rec.caseAsync("strada", "strada", null, () => outcome(() => adapter.execute(undefined, context)));
const manager = { delegate: async () => ({ content: "done", metadata: {} }), getActiveDelegations: () => [] };
const types = [{ name: "research", tier: "cheap", timeoutMs: 1000, maxIterations: 1, gated: false }];
const metrics = { getSnapshot: () => ({}) };
const install = { execute: async (input: unknown) => ({ content: JSON.stringify(input) }) };
holdToOwnerLimits({ get: () => install } as never, {});
const themselves: [string, any][] = [
  ["delegate_research", new DelegationTool(types[0] as never, manager as never, "p" as never, 1)],
  ["swarm_tasks", new SwarmTool(types as never, manager as never, "p" as never, 1)],
  ["agent_status", new AgentStatusTool(metrics as never, () => 0, () => [])],
  ["learning_stats", new LearningStatsTool({})],
  ["browser_automation", new BrowserAutomationTool()],
  ["held", install],
];
for (const [name, tool] of themselves) {
  await rec.caseAsync(`itself ${name}`, "itself", { tool: name }, () => outcome(() => tool.execute(undefined, context)));
}

// The trackers, and the steps the planner keeps.
const inputs: [string, unknown][] = [
  ["missing", undefined], ["null", null], ["list", ["Assets/A.cs", { a: [1] }, null]], ["empty list", []],
  ["text", "é\u{1F600}"], ["empty text", ""], ["number", 7], ["zero", 0], ["true", true], ["false", false],
];
for (const name of ["file_write", "shell_exec", "batch_execute", "strada_create_module", "git_status", "plugin_thing"]) {
  for (const [label, input] of inputs) {
    for (const isError of [false, true]) {
      rec.case(`track ${name} ${label}${isError ? " failed" : ""}`, "track", { name, input, isError }, () => {
        const taskPlanner = new TaskPlanner();
        taskPlanner.startTask({ sessionId: "s", taskDescription: "t" });
        const out: any = { emitted: 0 };
        try {
          trackAndRecordToolResults({
            chatId: "c", toolCalls: [{ id: "tc", name, input }], toolResults: [{ toolCallId: "tc", content: "ran", isError }],
            taskPlanner, selfVerification: new SelfVerification(),
            stradaConformance: new StradaConformanceGuard({ coreInstalled: true } as never),
            errorRecovery: new ErrorRecoveryEngine(), executionJournal: new ExecutionJournal("task"),
            agentPhase: "executing", providerName: "p", emitToolResult: () => { out.emitted += 1; },
          } as never);
        } catch (error: any) {
          Object.assign(out, { thrown: String(error.name), message: String(error.message) });
        }
        return { ...out, steps: (taskPlanner as any).trajectorySteps.map((s: any) => s.input) };
      });
    }
  }
}

// What the orchestrator emits for the call, to learning and to the dashboard.
const long = ["x".repeat(3000), 1];
for (const [label, input] of [...inputs, ["a long list", long], ["a long text", "ab".repeat(1500)]] as [string, unknown][]) {
  for (const [world, learns, shows, name] of [
    ["both", true, true, "shell_exec"], ["learning", true, false, "shell_exec"], ["dashboard", false, true, "shell_exec"],
    ["both git_status", true, true, "git_status"],
  ] as const) {
    rec.case(`emit ${label} ${world}`, "emit", { name, input, learns, shows }, () => {
      const seen: unknown[] = [];
      const orch: any = new Orchestrator({
        providerManager: { getProvider: () => ({ name: "mock", capabilities: {} }), getActiveInfo: () => ({ providerName: "mock", model: "default" }), listAvailable: () => [], shutdown: () => {} },
        tools: [], channel: { name: "cli", sendText: async () => {}, sendMarkdown: async () => {} },
        projectPath: root, readOnly: false, requireConfirmation: false,
        ...(learns ? { eventEmitter: { emit: (_: string, event: any) => void seen.push(["tool:result", event.input]) } } : {}),
      } as never);
      if (shows) orch.workspaceBus = { emit: (name: string) => void seen.push([name]), on() {}, off() {} };
      const out: any = { seen };
      try {
        orch.emitToolResult("c", { id: "tc", name, input }, { toolCallId: "tc", content: "ran" });
      } catch (error: any) {
        Object.assign(out, { thrown: String(error.name), message: String(error.message) });
      }
      return out;
    });
  }
}
rec.write();
rmSync(root, { recursive: true, force: true });
process.exit(0);
