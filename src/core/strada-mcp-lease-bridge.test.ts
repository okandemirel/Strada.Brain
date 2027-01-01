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
import { TaskPlanner } from "../agents/autonomy/task-planner.js";
import { modelFacingResult, sanitizeToolResult } from "../agents/orchestrator-runtime-utils.js";
import { deriveTestVerdict } from "../tasks/test-verdict.js";
import type { ITool, ToolContext } from "../agents/tools/tool.interface.js";
import { createLogger } from "../utils/logger.js";
import { ToolRegistry } from "./tool-registry.js";
import type { Config } from "../config/config.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const real = join(tmpdir(), "harbor-real");
const lease = join(tmpdir(), "harbor-lease");

// What the host's tool registry loads in place of an installed Strada.MCP.
const loaded = vi.hoisted(() => ({ runtime: null as unknown }));
vi.mock("./strada-mcp-tool-loader.js", async (actual) => ({
  ...(await actual<Record<string, unknown>>()),
  loadInstalledStradaMcpRuntime: async () => loaded.runtime,
}));

const context = (projectPath: string): ToolContext =>
  ({ projectPath, sourceProjectPath: real, workingDirectory: projectPath, readOnly: false }) as ToolContext;

/** A runtime whose connected Editor has `editorProject` open, with Strada.MCP-shaped tools. */
function editorWith(editorProject: string) {
  const tools: Array<{ name: string }> = [];
  const runtime = new StradaMcpRuntime(
    { strada: { unityBridgeAutoConnect: true }, unityProjectPath: real } as unknown as Config,
    { installed: true, path: join(real, "mcp"), version: "9.0.0" } as never,
    {
      tools: tools as never,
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
  const tool = (name: string, requiresBridge: boolean, readOnly: boolean, requiredBridgeMethods: string[] = []) => ({
    name,
    description: name,
    inputSchema: { type: "object", properties: {} },
    metadata: { category: "unity", requiresBridge, dangerous: false, readOnly, requiredBridgeMethods },
    execute: vi.fn(async (input: unknown, ctx: never) => {
      calls.set(name, { input, context: ctx });
      return { content: '{"status":"passed","compile":"ok"}' };
    }),
  });
  // As Strada.MCP's batch_execute does it: operations are looked up in its own
  // registry of raw tools unless the host gives it a resolver.
  type Callable = { execute: (input: unknown, ctx: never) => Promise<{ content: string }> };
  const raw = new Map<string, Callable>();
  let resolver: { get: (name: string) => Callable | undefined } | undefined;
  const setToolResolver = vi.fn((r: typeof resolver) => void (resolver = r));
  const batch = {
    ...tool("batch_execute", false, false),
    setToolResolver,
    execute: vi.fn(async (input: unknown, ctx: never) => {
      const results = [];
      for (const op of (input as { operations: Array<{ tool: string }> }).operations) {
        const found = (resolver ?? raw).get(op.tool);
        results.push({ tool: op.tool, content: found ? (await found.execute({}, ctx)).content : "not found" });
      }
      return { content: JSON.stringify({ results }) };
    }),
  };
  tools.push(
      tool("unity_create_scene", true, false),
      tool("unity_compile_wait", true, true),
      tool("unity_test_results", true, true),
      tool("unity_test_run", true, false),
      tool("unity_compile_status", false, true, ["editor.compileStatus"]),
      tool("unity_scene_build", false, false),
      tool("file_write", false, false),
      batch,
  );
  for (const t of tools) raw.set(t.name, t as unknown as Callable);
  registerStradaMcpTools(
    // file_write is a name the host already has, so Strada.MCP's is not registered.
    { has: (name: string) => name === "file_write", register: (t: ITool) => void registered.set(t.name, t) },
    tools,
    runtime,
  );
  // Connected, as after a successful start.
  (runtime as unknown as { syncBridgeState: (c: boolean, s: string) => void }).syncBridgeState(true, "connected");
  const run = (name: string, input: Record<string, unknown> = {}, ctx = context(lease)) =>
    registered.get(name)!.execute(input, ctx);
  return { run, calls, runtime, setToolResolver };
}

describe("a bridge tool in a leased run, with the Editor on the real project", () => {
  it("does not send a write to the Editor", async () => {
    const { run, calls } = editorWith(real);

    const result = await run("unity_create_scene");

    expect(result.isError).toBe(true);
    expect(result.content).toContain("would act outside this run's work");
    expect(calls.has("unity_create_scene")).toBe(false);
  });

  it("does not run the tests of another tree, and that refusal is no failed test run", async () => {
    const { run, calls } = editorWith(real);
    const verification = new SelfVerification();
    verification.track("file_write", { path: "Assets/Tests/LampTests.cs" }, { toolCallId: "w", content: "ok" });
    const unrun = () => (verification as unknown as { hasUnrunTests: () => boolean }).hasUnrunTests();

    const result = await run("unity_test_run");
    expect(result.isError).toBe(true);
    expect(calls.has("unity_test_run")).toBe(false);

    for (const id of ["1", "2", "3"]) {
      expect(unrun()).toBe(true);
      verification.track("unity_test_run", {}, { toolCallId: id, content: result.content, isError: true });
    }
    // It was tried: the unrun-test gate can close, and nothing reads as red.
    expect(unrun()).toBe(false);
    expect((verification as unknown as { failingTestRun: boolean }).failingTestRun).toBe(false);
  });

  it("answers a read through the Editor and says whose tree it describes", async () => {
    const { run, calls } = editorWith(real);
    const verification = new SelfVerification();
    verification.track("file_write", { path: "Assets/Modules/HarborModule/Lamp.cs" }, { toolCallId: "w", content: "ok" });

    const result = await run("unity_compile_wait");
    expect(calls.has("unity_compile_wait")).toBe(true);
    expect(result.content).toContain("this run's own edits are not in it");
    verification.track("unity_compile_wait", {}, { toolCallId: "t", content: result.content });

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

  it("holds the same for an operation inside a batch, as the host's registry loads the tools", async () => {
    const { calls, runtime, setToolResolver } = editorWith(real);
    loaded.runtime = runtime;
    setToolResolver.mockClear();
    const registry = new ToolRegistry();
    await registry.initialize({} as Config);
    await registry.waitForRegistrations();

    // One producer: what a batch resolves its operations with is set once.
    expect(setToolResolver).toHaveBeenCalledTimes(1);
    const result = await registry.get("batch_execute")!.execute(
      { operations: [{ tool: "unity_create_scene" }, { tool: "unity_compile_wait" }, { tool: "file_write" }] },
      context(lease),
    );

    const [write, read, shadowed] = (JSON.parse(String(result.content)) as { results: Array<{ content: string }> }).results;
    expect(write!.content).toContain("would act outside this run's work");
    expect(calls.has("unity_create_scene")).toBe(false);
    expect(read!.content).toContain("this run's own edits are not in it");
    // A name the host has its own tool for runs that one, not Strada.MCP's.
    expect(shadowed!.content).not.toContain("not found");
    expect(calls.has("file_write")).toBe(false);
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

// What the trackers and the campaign do with a labelled answer.
describe("an answer about another copy of the project", () => {
  const PREFIX = "[Answered by the Unity Editor on another copy of the project";
  const labelled = async (name: string) => String((await editorWith(real).run(name)).content);

  it("still leads with its label once sanitized, alone and inside a batch", async () => {
    const answer = await labelled("unity_compile_wait");
    expect(sanitizeToolResult(answer, undefined, "unity_compile_wait").startsWith(PREFIX)).toBe(true);
    const batch = modelFacingResult(
      "b",
      "batch_execute",
      { content: JSON.stringify({ results: [{ tool: "unity_compile_wait", success: true, content: answer }] }) },
      { learnedWarnings: [], archivedFailure: undefined },
    );
    const outcomes = batch.metadata?.["batchOutcomes"] as Array<{ output: string }>;
    expect(outcomes[0]!.output.startsWith(PREFIX)).toBe(true);
  });

  it("is no verification to the planner and no verdict to the campaign", async () => {
    const planner = new TaskPlanner();
    planner.trackToolCall("file_write", false, { path: "Assets/Modules/HarborModule/Lamp.cs" }, "ok");
    planner.trackToolCall("unity_compile_wait", false, {}, await labelled("unity_compile_wait"));
    expect((planner as unknown as { buildVerified: boolean }).buildVerified).toBe(false);

    const answer = `${await labelled("unity_test_results")}\nAll 4 tests passed`;
    const unlabelled = answer.slice(answer.indexOf("\n") + 1);
    expect(deriveTestVerdict([{ content: unlabelled, toolName: "unity_test_results" }]).testsGreen).toBe(true);
    expect(deriveTestVerdict([{ content: answer, toolName: "unity_test_results" }]).testsGreen).toBeUndefined();
  });

  it("names a tool that does measure the run's copy, and leaves a tool that picks its own tree alone", async () => {
    expect(await labelled("unity_compile_wait")).toContain("unity_verify_change");
    const { run, calls } = editorWith(real);
    await run("unity_scene_build");
    expect(calls.get("unity_scene_build")!.context.unityBridgeConnected).toBe(true);
  });
});
