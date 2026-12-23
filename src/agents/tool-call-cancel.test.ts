/**
 * A cancel, a reap or a shutdown aborts the run's signal. The tool batch the model
 * had asked for went on regardless: the writes and the commit after a long build
 * still ran.
 */
import { Orchestrator } from "./orchestrator.js";

vi.mock("../utils/logger.js", () => ({
  getLoggerSafe: () => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }),
  getLogger: () => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }),
  getLogRingBuffer: () => [],
}));

vi.mock("./context/strada-knowledge.js", () => ({
  STRADA_SYSTEM_PROMPT: "Test system prompt.",
  buildProjectContext: () => "",
  buildAnalysisSummary: () => "",
  buildProjectWorldMemorySection: () => ({ content: "", contentHashes: [], summary: "", fingerprint: "" }),
  buildDepsContext: () => "",
  buildCapabilityManifest: () => "",
  buildToolUsageHints: () => "",
}));

function createMockProvider() {
  return {
    name: "mock",
    capabilities: {
      maxTokens: 4096,
      streaming: false,
      structuredStreaming: false,
      toolCalling: true,
      vision: false,
      systemPrompt: true,
    },
    chat: vi.fn().mockResolvedValue({
      text: "Hello!",
      toolCalls: [],
      stopReason: "end_turn" as const,
      usage: { inputTokens: 10, outputTokens: 20 },
    }),
  };
}

function createMockChannel() {
  return {
    name: "mock",
    connect: vi.fn().mockResolvedValue(undefined),
    disconnect: vi.fn().mockResolvedValue(undefined),
    onMessage: vi.fn(),
    sendText: vi.fn().mockResolvedValue(undefined),
    sendMarkdown: vi.fn().mockResolvedValue(undefined),
    sendTypingIndicator: vi.fn().mockResolvedValue(undefined),
    requestConfirmation: vi.fn().mockResolvedValue("Yes"),
    isHealthy: vi.fn().mockReturnValue(true),
  };
}

/**
 * A tool whose execute() resolves after a controllable deferred barrier so we can observe
 * concurrency: if N calls are in-flight at once, `maxConcurrent` reaches N.
 */
function createTrackingTool(name: string, isWrite: boolean, tracker: { active: number; max: number }) {
  return {
    name,
    description: `Mock ${name} tool`,
    inputSchema: { type: "object", properties: {} },
    execute: vi.fn(async () => {
      tracker.active++;
      tracker.max = Math.max(tracker.max, tracker.active);
      // Yield to the event loop so siblings dispatched via Promise.all can also enter before we exit.
      await new Promise((resolve) => setTimeout(resolve, 5));
      tracker.active--;
      return { content: `${name} result`, isError: isWrite ? false : false };
    }),
  };
}

function buildOrchestrator(tools: unknown[]) {
  return new Orchestrator({
    providerManager: {
      getProvider: () => createMockProvider(),
      getActiveInfo: () => ({ providerName: "mock", model: "default", isDefault: true }),
      shutdown: vi.fn(),
    } as never,
    tools: tools as never,
    channel: createMockChannel() as never,
    projectPath: "/tmp/test-project",
    readOnly: false,
    requireConfirmation: false,
  });
}

type Execute = (chatId: string, calls: unknown[], opts: unknown) => Promise<Array<{ toolCallId: string; isError?: boolean; content: string }>>;

const run = (orch: Orchestrator, calls: unknown[], signal: AbortSignal) =>
  (orch as never as { executeToolCalls: Execute }).executeToolCalls("chat-cancel", calls, { signal, mode: "background" });

const call = (id: string, name: string) => ({ id, name, input: {} });

describe("a cancelled run starts no further tool call", () => {
  it("stops the batch after the call that was running, and answers every call", async () => {
    const controller = new AbortController();
    const tracker = { active: 0, max: 0 };
    const build = createTrackingTool("long_build", true, tracker);
    build.execute.mockImplementation(async () => {
      controller.abort();
      return { content: "built", isError: false };
    });
    const write = createTrackingTool("file_write", true, tracker);
    const commit = createTrackingTool("git_commit", true, tracker);
    const orch = buildOrchestrator([build, write, commit]);

    const results = await run(orch, [call("c1", "long_build"), call("c2", "file_write"), call("c3", "git_commit")], controller.signal);

    expect(write.execute).not.toHaveBeenCalled();
    expect(commit.execute).not.toHaveBeenCalled();
    expect(results.map((r) => r.toolCallId)).toEqual(["c1", "c2", "c3"]);
    expect(results.slice(1).every((r) => r.isError && r.content.includes("cancelled"))).toBe(true);
  });

  it("starts none of a parallel group when the run is already cancelled", async () => {
    const tracker = { active: 0, max: 0 };
    const grep = createTrackingTool("grep", false, tracker);
    const read = createTrackingTool("file_read", false, tracker);
    const orch = buildOrchestrator([grep, read]);
    const controller = new AbortController();
    controller.abort();

    const results = await run(orch, [call("c1", "grep"), call("c2", "file_read")], controller.signal);

    expect(grep.execute).not.toHaveBeenCalled();
    expect(read.execute).not.toHaveBeenCalled();
    expect(results).toHaveLength(2);
  });

  it("does not run a call whose run was cancelled while its gates were still deciding", async () => {
    const controller = new AbortController();
    const write = createTrackingTool("file_write", true, { active: 0, max: 0 });
    const orch = buildOrchestrator([write]);
    // The write review is the last thing a call waits on before it runs.
    (orch as never as { reviewSelfManagedWriteOperation: () => Promise<unknown> }).reviewSelfManagedWriteOperation =
      async () => { controller.abort(); return { approved: true }; };

    await run(orch, [call("c1", "file_write")], controller.signal);

    expect(write.execute).not.toHaveBeenCalled();
  });
});
