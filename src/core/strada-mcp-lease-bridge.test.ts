/**
 * The bridge tools talk to the Editor, which has the real project open. A leased
 * run works in a copy of it: a write sent to the Editor landed in the real
 * checkout, and its compile and test answers described a tree without the run's
 * edits and were taken as verification of them.
 */

import { beforeAll, describe, expect, it, vi } from "vitest";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { registerStradaMcpTools, StradaMcpRuntime } from "./strada-mcp-tool-loader.js";
import { createSupervisorExecuteNodeBridge } from "./bootstrap.js";
import { SelfVerification } from "../agents/autonomy/self-verification.js";
import type { ITool, ToolContext } from "../agents/tools/tool.interface.js";
import { createLogger } from "../utils/logger.js";
import type { Config } from "../config/config.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const real = join(tmpdir(), "harbor-real");
const lease = join(tmpdir(), "harbor-lease");

const context = (projectPath: string): ToolContext =>
  ({ projectPath, sourceProjectPath: real, workingDirectory: projectPath, readOnly: false }) as ToolContext;

/** A runtime whose connected Editor has `editorProject` open, with Strada.MCP-shaped tools. */
function editorWith(editorProject: string) {
  const runtime = new StradaMcpRuntime(
    { strada: { unityBridgeAutoConnect: true }, unityProjectPath: real } as unknown as Config,
    { installed: true, path: join(real, "mcp"), version: "9.0.0" } as never,
    {
      tools: [],
      resources: [],
      prompts: [],
      bridgeAwareTools: [],
      bridgeAwareResources: [],
      editorRouterAwareTools: [],
      toolContext: {} as never,
    },
    {
      initialize: async () => {},
      getStatus: () => ({ connected: true, activeInstance: { projectPath: editorProject } }),
      destroy: () => {},
    } as never,
    null,
  );
  const calls = new Map<string, { input: unknown; context: ToolContext & { unityBridgeConnected: boolean } }>();
  const registered = new Map<string, ITool>();
  const tool = (name: string, requiresBridge: boolean, readOnly: boolean) => ({
    name,
    description: name,
    inputSchema: { type: "object", properties: {} },
    metadata: { category: "unity", requiresBridge, dangerous: false, readOnly },
    execute: vi.fn(async (input: unknown, ctx: never) => {
      calls.set(name, { input, context: ctx });
      return { content: '{"status":"passed","compile":"ok"}' };
    }),
  });
  registerStradaMcpTools(
    { has: () => false, register: (t: ITool) => void registered.set(t.name, t) },
    [
      tool("unity_create_scene", true, false),
      tool("unity_project_settings", true, false),
      tool("unity_test_run", true, false),
      tool("unity_compile_status", false, true),
      tool("batch_execute", false, false),
    ],
    runtime,
  );
  // Connected, as after a successful start.
  (runtime as unknown as { syncBridgeState: (c: boolean, s: string) => void }).syncBridgeState(true, "connected");
  const run = (name: string, input: Record<string, unknown> = {}, ctx = context(lease)) =>
    registered.get(name)!.execute(input, ctx);
  return { run, calls };
}

describe("a bridge tool in a leased run, with the Editor on the real project", () => {
  it("does not send a write to the Editor", async () => {
    const { run, calls } = editorWith(real);

    const result = await run("unity_create_scene");

    expect(result.isError).toBe(true);
    expect(result.content).toContain("would land outside this run's work");
    expect(calls.has("unity_create_scene")).toBe(false);
  });

  it("still reads a setting", async () => {
    const { run, calls } = editorWith(real);
    const result = await run("unity_project_settings", { action: "get" });
    expect(result.isError).toBeFalsy();
    expect(calls.has("unity_project_settings")).toBe(true);
  });

  it("says whose tree a test answer describes, and that answer verifies nothing of the run's", async () => {
    const { run } = editorWith(real);
    const verification = new SelfVerification();
    verification.track("file_write", { path: "Assets/Modules/HarborModule/Lamp.cs" }, { toolCallId: "w", content: "ok" });

    const result = await run("unity_test_run");
    expect(result.content).toContain("this run's own edits are not in it");
    verification.track("unity_test_run", {}, { toolCallId: "t", content: result.content });

    expect(verification.needsVerification()).toBe(true);
  });

  it("answers a file-readable question from the leased copy", async () => {
    const { run, calls } = editorWith(real);
    await run("unity_compile_status");
    expect(calls.get("unity_compile_status")!.context).toMatchObject({
      projectPath: lease,
      unityBridgeConnected: false,
    });
  });

  it("holds the same for an operation a batch passes on", async () => {
    const { run, calls } = editorWith(real);
    await run("batch_execute");
    const passedOn = calls.get("batch_execute")!.context;

    const result = await run("unity_create_scene", {}, passedOn);

    expect(result.isError).toBe(true);
  });

  it("changes nothing for an Editor open on the lease, or for a run with no lease", async () => {
    const onLease = editorWith(lease);
    expect((await onLease.run("unity_create_scene")).isError).toBeFalsy();
    const unleased = editorWith(real);
    expect((await unleased.run("unity_create_scene", {}, context(real))).isError).toBeFalsy();
  });

  it("does not fail a node for a tool it was refused this way", async () => {
    const { run } = editorWith(real);
    const refusal = String((await run("unity_create_scene")).content);
    const bridge = createSupervisorExecuteNodeBridge({
      backgroundExecutor: {
        runWorkerEnvelope: vi.fn().mockResolvedValue({
          output: "Could not create the scene through the Editor.",
          workerResult: {
            status: "completed",
            toolTrace: [{ toolName: "unity_create_scene", success: false, summary: refusal, timestamp: 0 }],
          },
        }),
      } as never,
      orchestrator: {} as never,
      defaultChannelType: "cli",
    });

    const result = await bridge(
      { id: "node-1", task: "Run unity_create_scene for the harbor", dependsOn: [] } as never,
      { chatId: "chat-1", taskRunId: "taskrun_parent" } as never,
      new AbortController().signal,
    );

    expect(result.status).toBe("ok");
    expect(result.output).toContain("EVIDENCE UNAVAILABLE");
  });
});
