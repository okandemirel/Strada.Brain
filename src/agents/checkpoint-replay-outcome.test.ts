/**
 * A replay by hand (/retry, /continue, "devam et") is dispatched and answered
 * "resumed" before it has done anything. The mission is only given up once the
 * replay's run has completed: one that dies keeps its row blocked and its
 * checkpoint, and while it runs nothing starts the same work a second time.
 *
 * Real Orchestrator, task manager, both stores and command handler; only the
 * provider and the channel are fakes.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { CommandHandler } from "../tasks/command-handler.js";
import { staleWakeReason } from "../tasks/mission-wake.js";
import { TaskCheckpointStore } from "../tasks/task-checkpoint-store.js";
import { TaskManager } from "../tasks/task-manager.js";
import { TaskStorage } from "../tasks/task-storage.js";
import { TaskStatus, type TaskId } from "../tasks/types.js";

vi.mock("../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLoggerSafe: () => log, getLogger: () => log, createLogger: () => log, getLogRingBuffer: () => [] };
});
vi.mock("./context/strada-knowledge.js", () => ({
  STRADA_SYSTEM_PROMPT: "Test system prompt.",
  buildProjectContext: () => "",
  buildAnalysisSummary: () => "",
  buildProjectWorldMemorySection: () => ({ content: "", contentHashes: [], summary: "", fingerprint: "" }),
  buildDepsContext: () => "",
  buildCapabilityManifest: () => "",
  buildToolUsageHints: () => "",
}));

const { Orchestrator } = await import("./orchestrator.js");

const CHAT = "chat-1";
const TASK = "task_aaaaaaaa" as TaskId;
const PROMPT = "Build the invoice page";

const DONE = { text: "The invoice page is built.", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } };

let dir: string;
let storage: TaskStorage;
let checkpoints: TaskCheckpointStore;
let manager: TaskManager;
let handler: CommandHandler;
let said: string[];
let orch: InstanceType<typeof Orchestrator>;
let chat: ReturnType<typeof vi.fn>;

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "replay-outcome-"));
  storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  checkpoints = new TaskCheckpointStore(join(dir, "checkpoints.db"));
  checkpoints.initialize();
  manager = new TaskManager(storage, { resumeConversation: vi.fn() } as never);
  said = [];
  chat = vi.fn(async () => DONE);
  const provider = {
    name: "mock",
    capabilities: { maxTokens: 4096, streaming: false, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true },
    chat,
  };
  const channel = {
    name: "mock", connect: vi.fn(), disconnect: vi.fn(), onMessage: vi.fn(), isHealthy: () => true,
    sendText: vi.fn(async (_chat: string, text: string) => { said.push(text); }),
    sendMarkdown: vi.fn(async (_chat: string, text: string) => { said.push(text); }),
  };
  orch = new Orchestrator({
    providerManager: {
      getProvider: vi.fn(() => provider),
      getActiveInfo: () => ({ providerName: "mock", model: "mock-model", isDefault: true }),
      shutdown: vi.fn(),
    },
    tools: [],
    channel,
    projectPath: dir,
    readOnly: false,
    requireConfirmation: false,
  } as unknown as ConstructorParameters<typeof Orchestrator>[0]);
  orch.setTaskManager(manager as never);
  orch.setTaskCheckpointStore(checkpoints);
  handler = new CommandHandler(manager, channel as never);
  handler.setTaskCheckpointStore(checkpoints);
  handler.setOrchestrator(orch as never);
});

afterEach(async () => {
  // Session writes land in the directory: wait for them before removing it.
  await orch.dispose();
  checkpoints.close();
  storage.close();
  rmSync(dir, { recursive: true, force: true });
});

async function blockedMission(): Promise<void> {
  storage.save({
    id: TASK, chatId: CHAT, channelType: "cli", title: "invoice", status: TaskStatus.blocked, prompt: PROMPT,
    result: "Transient failure. Auto-retry 1/10 in ~30s.", progress: [], createdAt: Date.now(), updatedAt: Date.now(),
  });
  await checkpoints.save({
    taskId: TASK, chatId: CHAT, timestamp: Date.now(), stage: "provider_failed", lastUserMessage: PROMPT, touchedFiles: [],
  });
}

const row = () => storage.load(TASK)!;
const stale = () => staleWakeReason(manager, row(), manager.findLatestLineageTask(TASK));

const BY_HAND: Array<[string, () => Promise<unknown>]> = [
  ["/retry", () => handler.handle(CHAT, "retry", [])],
  ["a plain 'devam et'", () => handler.tryHandleImplicitRecovery(CHAT, "devam et")],
];

describe("a hand replay that dies keeps its mission", () => {
  afterEach(() => vi.useRealTimers());

  it.each(BY_HAND)("by %s: blocked, checkpointed, and replayable again", async (_case, ask) => {
    chat.mockRejectedValue(new Error("503 Service Unavailable"));
    await blockedMission();
    // The run backs off between attempts before it gives the provider up.
    vi.useFakeTimers({ toFake: ["setTimeout", "setInterval", "Date"] });

    await ask();

    // The checkpoint was cleared at dispatch; it comes back when the replay fails.
    for (let i = 0; i < 100 && !(await checkpoints.loadByTaskId(TASK)); i++) await vi.advanceTimersByTimeAsync(30_000);
    vi.useRealTimers();
    expect(await checkpoints.loadByTaskId(TASK)).not.toBeNull();
    expect(chat.mock.calls.length).toBeGreaterThan(1);
    expect(row().status).toBe(TaskStatus.blocked);
    expect(row().result).toContain("Auto-retry 1/10");
    expect(stale()).toBeNull();

    const before = chat.mock.calls.length;
    chat.mockResolvedValue(DONE);
    await handler.handle(CHAT, "retry", []);
    await vi.waitFor(() => expect(row().status).toBe(TaskStatus.failed), { timeout: 15_000 });
    expect(chat.mock.calls.length).toBeGreaterThan(before);
  }, 40_000);
});

describe("a hand replay that completes takes the mission over", () => {
  it.each(BY_HAND)("by %s: the row is set aside and its timers are stale", async (_case, ask) => {
    await blockedMission();

    await ask();

    await vi.waitFor(() => expect(row().status).toBe(TaskStatus.failed), { timeout: 15_000 });
    expect(stale()).not.toBeNull();
    expect(await checkpoints.loadByTaskId(TASK)).toBeNull();
  }, 20_000);

  it("a second /retry while it runs starts nothing", async () => {
    let answer!: (value: typeof DONE) => void;
    chat.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    await blockedMission();

    await handler.handle(CHAT, "continue", []);
    await vi.waitFor(() => expect(chat).toHaveBeenCalledTimes(1), { timeout: 15_000 });
    said.length = 0;
    await handler.handle(CHAT, "retry", []);

    expect(said.join("\n")).toContain("not started a second time");
    expect(said.join("\n")).not.toContain("resubmitting");
    expect(row().status).toBe(TaskStatus.blocked);

    answer(DONE);
    await vi.waitFor(() => expect(row().status).toBe(TaskStatus.failed), { timeout: 15_000 });
  }, 40_000);
});
