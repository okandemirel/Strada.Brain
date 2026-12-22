/**
 * What the verification gates learn from a batch_execute call.
 *
 * The model is handed a batch document cut to fit. The trackers were handed the
 * same text, which no longer parsed, so the whole batch read as one unknown
 * call: its writes left nothing to verify and its checks were never counted.
 */

import { beforeAll, describe, expect, it, vi } from "vitest";
import { Orchestrator } from "./orchestrator.js";
import { trackAndRecordToolResults } from "./orchestrator-tool-execution.js";
import { SelfVerification } from "./autonomy/self-verification.js";
import { TaskPlanner } from "./autonomy/task-planner.js";
import { StradaConformanceGuard } from "./autonomy/strada-conformance.js";
import { createMockProvider, createMockChannel } from "../test-helpers.js";
import { createLogger } from "../utils/logger.js";

beforeAll(() => {
  createLogger("error", "test.log");
});

const operations = [
  { tool: "unity_playmode_verify", input: {} },
  { tool: "file_read", input: { path: "Assets/Modules/HarborModule/Harbor.cs" } },
  { tool: "file_read", input: { path: "Assets/Modules/HarborModule/Tide.cs" } },
  { tool: "file_write", input: { path: "Assets/Modules/HarborModule/Lamp.cs", content: "class Lamp {}" } },
  { tool: "file_write", input: { path: "Assets/Modules/HarborModule/Buoy.cs", content: "class Buoy {}" } },
];

const reading = `// harbor line\n`.repeat(600);
const document = JSON.stringify({
  results: operations.map((op) => ({
    tool: op.tool,
    success: true,
    content: op.tool === "file_read" ? reading : "ok",
    durationMs: 1,
  })),
  stopped: false,
});

async function runBatch() {
  const batch = {
    name: "batch_execute",
    description: "batch",
    inputSchema: { type: "object" as const, properties: {} },
    execute: vi.fn().mockResolvedValue({ content: document }),
  };
  // The write review judges each operation, so the run must have each named tool.
  const named = ["file_read", "file_write", "unity_playmode_verify"].map((name) => ({
    name,
    description: name,
    inputSchema: { type: "object" as const, properties: {} },
    execute: vi.fn().mockResolvedValue({ content: "ok" }),
  }));
  const orch = new Orchestrator({
    providerManager: {
      getProvider: () => createMockProvider(),
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      shutdown: vi.fn(),
    } as never,
    tools: [batch, ...named] as never,
    channel: createMockChannel() as never,
    projectPath: "/tmp/batch-result-tracking",
    readOnly: false,
    requireConfirmation: false,
  });
  const calls = [{ id: "b1", name: "batch_execute", input: { operations } }];
  const results = await (
    orch as unknown as {
      executeToolCalls: (c: string, t: unknown[], o: unknown) => Promise<never[]>;
    }
  ).executeToolCalls("chat1", calls, { mode: "background" });

  const taskPlanner = new TaskPlanner();
  const selfVerification = new SelfVerification();
  const conformance = new StradaConformanceGuard({ coreInstalled: true } as never);
  trackAndRecordToolResults({
    chatId: "chat1",
    toolCalls: calls,
    toolResults: results,
    taskPlanner,
    selfVerification,
    stradaConformance: conformance,
    errorRecovery: { analyze: () => null },
    executionJournal: { recordToolBatch: () => {} } as never,
    agentPhase: "executing" as never,
    providerName: "mock",
    emitToolResult: () => {},
  });
  return { results: results as Array<{ content: string }>, taskPlanner, selfVerification, conformance };
}

describe("a batch result too long for the model", () => {
  it("is cut for the model and still shows the trackers every operation", async () => {
    const { results, taskPlanner, selfVerification, conformance } = await runBatch();

    expect(results[0]!.content).toContain("characters truncated");
    expect([...selfVerification.getState().pendingFiles]).toEqual([
      "Assets/Modules/HarborModule/Lamp.cs",
      "Assets/Modules/HarborModule/Buoy.cs",
    ]);
    expect(selfVerification.needsVerification()).toBe(true);
    expect((taskPlanner as unknown as { iterationsUsed: number }).iterationsUsed).toBe(operations.length);
    expect((conformance as unknown as { attemptedPlaymodeVerification: boolean }).attemptedPlaymodeVerification).toBe(true);
  });
});
