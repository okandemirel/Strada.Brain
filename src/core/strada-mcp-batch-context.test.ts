/**
 * Strada.MCP's batch_execute hands the context it was given to every tool it
 * runs, and those are Brain's own tools. What the adapter drops, a batched
 * call does not have: the run's source project, signal, vaults and requester.
 */
import { describe, expect, it, vi } from "vitest";
import type { Config } from "../config/config.js";
import { registerStradaMcpTools, StradaMcpRuntime } from "./strada-mcp-tool-loader.js";
import type { ITool, ToolContext } from "../agents/tools/tool-core.interface.js";

const signal = new AbortController().signal;
const vaultRegistry = { list: () => [] } as unknown as ToolContext["vaultRegistry"];
const runContext: ToolContext = {
  projectPath: "/work/lease",
  sourceProjectPath: "/work/project",
  workingDirectory: "/work/lease",
  readOnly: false,
  userId: "person-1",
  chatId: "chat-1",
  signal,
  vaultRegistry,
};

/** The context a batched operation receives, through the registered adapter. */
async function contextSeenByBatchedTool(runtime: StradaMcpRuntime | undefined): Promise<ToolContext> {
  const inner = vi.fn(async (_input: unknown, _context: ToolContext) => ({ content: "ok" }));
  const registered: ITool[] = [];
  registerStradaMcpTools(
    { has: () => false, register: (tool: ITool) => { registered.push(tool); } },
    [
      {
        name: "batch_execute",
        description: "batch",
        inputSchema: { type: "object", properties: {} },
        metadata: { category: "advanced", requiresBridge: false, dangerous: false, readOnly: false },
        execute: async (_input: unknown, context: unknown) => inner({}, context as ToolContext),
      },
    ] as unknown as Parameters<typeof registerStradaMcpTools>[1],
    runtime,
  );
  await registered[0]!.execute({}, runContext);
  return inner.mock.calls[0]![1];
}

function runtime(): StradaMcpRuntime {
  return new StradaMcpRuntime(
    { strada: { unityBridgeAutoConnect: false } } as unknown as Config,
    { path: "/work/mcp", version: "99.0.0" } as unknown as ConstructorParameters<typeof StradaMcpRuntime>[1],
    {
      tools: [],
      resources: [],
      prompts: [],
      bridgeAwareTools: [],
      bridgeAwareResources: [],
      editorRouterAwareTools: [],
      toolContext: { projectPath: "/work/project", workingDirectory: "/work/project", readOnly: false, unityBridgeConnected: false },
    } as unknown as ConstructorParameters<typeof StradaMcpRuntime>[2],
    null,
    null,
  );
}

describe("the context a batched Strada.MCP operation runs with", () => {
  it.each([["a loaded runtime", runtime], ["no runtime", () => undefined]])(
    "is the run's own context, with %s",
    async (_name, make) => {
      const seen = await contextSeenByBatchedTool(make());

      expect(seen.sourceProjectPath).toBe("/work/project");
      expect(seen.projectPath).toBe("/work/lease");
      expect(seen.signal).toBe(signal);
      expect(seen.vaultRegistry).toBe(vaultRegistry);
      expect(seen.userId).toBe("person-1");
      expect(seen.chatId).toBe("chat-1");
    },
  );
});
