/**
 * REQUIRE_EDIT_CONFIRMATION for requests a person sends in a chat.
 *
 * A channel message runs as a background task, and the write policy asked only
 * on the interactive path, which no channel message takes: with the setting on,
 * a delete asked nobody. Driven here over the route a message really takes
 * (router, task manager, background executor, the V2 worker run and the tool
 * gate); only the provider, the channel and the tool are stand-ins.
 */

import { describe, it, expect, vi, beforeAll, afterEach } from "vitest";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import type { ProviderResponse } from "../agents/providers/provider-core.interface.js";

vi.mock("../agents/context/strada-knowledge.js", () => ({
  STRADA_SYSTEM_PROMPT: "Test system prompt.",
  buildProjectContext: () => "",
  buildAnalysisSummary: () => "",
  buildProjectWorldMemorySection: (p: { projectPath: string }) => ({
    content: `root=${p.projectPath}`,
    contentHashes: [p.projectPath],
    summary: `root=${p.projectPath}`,
    fingerprint: `root ${p.projectPath}`,
  }),
  buildDepsContext: () => "",
  buildCapabilityManifest: () => "",
  buildToolUsageHints: () => "",
}));

const { Orchestrator } = await import("../agents/orchestrator.js");
const { BackgroundExecutor } = await import("./background-executor.js");
const { MessageRouter } = await import("./message-router.js");
const { TaskManager } = await import("./task-manager.js");
const { TaskStorage } = await import("./task-storage.js");
const { TaskStatus } = await import("./types.js");
const { UserProfileStore } = await import("../memory/unified/user-profile-store.js");
const { createLogger } = await import("../utils/logger.js");
const { createMockChannel } = await import("../test-helpers.js");
const { noteWaitingPerson } = await import("../agents/orchestrator-write-gate.js");

type Orch = InstanceType<typeof Orchestrator>;
type ToolCall = { id: string; name: string; input: Record<string, unknown> };

/** A group chat: the sender's id is not the chat's id. */
const CHAT = "group-7";
const SENDER = "sender-1";

const cleanups: Array<() => void | Promise<void>> = [];
beforeAll(() => {
  createLogger("error", join(tmpdir(), "strada-chat-confirm-test.log"));
});
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()!();
});

const reply = (text: string, toolCalls: ToolCall[] = []): ProviderResponse =>
  ({
    text,
    toolCalls,
    stopReason: toolCalls.length > 0 ? "tool_use" : "end_turn",
    usage: { inputTokens: 10, outputTokens: 10, totalTokens: 20 },
  }) as ProviderResponse;

const deleteCall = (id: string): ToolCall => ({
  id,
  name: "file_delete",
  input: { path: `notes/${id}.txt` },
});

function setup(
  options: {
    answer?: (request: { userId?: string; question: string }) => Promise<string>;
    canAsk?: boolean;
    calls?: ToolCall[];
    autonomousInProfile?: boolean;
  } = {},
) {
  const dir = mkdtempSync(join(tmpdir(), "strada-chat-confirm-"));
  const calls = options.calls ?? [deleteCall("a")];
  const requestConfirmation = vi.fn(options.answer ?? (async () => "Yes"));
  const channel = {
    ...createMockChannel(),
    ...(options.canAsk === false ? {} : { requestConfirmation }),
  };
  const deleteTool = {
    name: "file_delete",
    description: "delete a file",
    inputSchema: { type: "object" as const, properties: {} },
    metadata: { readOnly: false },
    execute: vi.fn().mockResolvedValue({ content: "deleted" }),
  };
  let turn = 0;
  const provider = {
    name: "mock",
    capabilities: {
      maxTokens: 4096, streaming: false, structuredStreaming: false,
      toolCalling: true, vision: false, systemPrompt: true,
    },
    chat: vi.fn(async () => {
      turn += 1;
      if (turn === 1) return reply("Plan: delete the notes.");
      if (turn === 2) return reply("", calls);
      return reply("Done.");
    }),
  };

  let profiles: InstanceType<typeof UserProfileStore> | undefined;
  if (options.autonomousInProfile) {
    const db = new Database(join(dir, "profiles.db"));
    profiles = new UserProfileStore(db);
    cleanups.push(() => db.close());
  }

  const orch: Orch = new Orchestrator({
    providerManager: {
      getProvider: () => provider,
      getActiveInfo: () => ({ providerName: "mock", model: "mock-model", isDefault: true }),
      shutdown: vi.fn(),
    } as never,
    tools: [deleteTool] as never,
    channel: channel as never,
    projectPath: dir,
    readOnly: false,
    requireConfirmation: true,
    memoryDbPath: join(dir, "memory"),
    userProfileStore: profiles,
  } as never);

  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  const executor = new BackgroundExecutor({ orchestrator: orch });
  const tasks = new TaskManager(storage, executor);
  executor.setTaskManager(tasks);
  const router = new MessageRouter(tasks, { handle: vi.fn() } as never, channel as never, [], {
    burstWindowMs: 0,
    maxBurstMessages: 1,
  });
  cleanups.push(async () => {
    router.dispose();
    await executor.shutdown();
    storage.close();
    rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
  });

  const send = async () => {
    await router.route({
      channelType: "telegram",
      chatId: CHAT,
      userId: SENDER,
      text: "delete the old notes",
      timestamp: new Date(),
    });
    // The router submits when its burst window closes.
    await vi.waitFor(() => expect(tasks.listTasks(CHAT)).toHaveLength(1), { interval: 5 });
  };
  const only = () => tasks.listTasks(CHAT)[0]!;
  const settled = async (id = only().id) => {
    await vi.waitFor(
      () => {
        expect([TaskStatus.completed, TaskStatus.failed, TaskStatus.blocked, TaskStatus.cancelled]).toContain(
          tasks.getStatus(id)!.status,
        );
      },
      { timeout: 15_000, interval: 20 },
    );
    // The run unwinds after a cancel has already written the row.
    await new Promise((resolve) => setTimeout(resolve, 50));
  };

  return { orch, tasks, send, only, settled, deleteTool, requestConfirmation, provider, profiles, resetScript: () => { turn = 0; } };
}

describe("a chat request that runs as a background task", () => {
  it("asks its sender before a delete, and runs it on yes", async () => {
    const run = setup();
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.requestConfirmation.mock.calls[0]![0]).toMatchObject({ chatId: CHAT, userId: SENDER });
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("does not delete on no", async () => {
    const run = setup({ answer: async () => "No" });
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("denies an unanswered question, and asks that task nothing more", async () => {
    const run = setup({ answer: async () => "timeout", calls: [deleteCall("a"), deleteCall("b")] });
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("asks again after a refusal: no is an answer", async () => {
    const run = setup({ answer: async () => "No", calls: [deleteCall("a"), deleteCall("b")] });
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).toHaveBeenCalledTimes(2);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("denies when the question cannot be sent", async () => {
    const run = setup({ answer: async () => Promise.reject(new Error("send failed")) });
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("is released by a cancel while the question is open", async () => {
    let answer: (value: string) => void = () => {};
    const run = setup({ answer: () => new Promise<string>((resolve) => { answer = resolve; }) });
    await run.send();
    await vi.waitFor(() => expect(run.requestConfirmation).toHaveBeenCalledTimes(1), { timeout: 15_000 });
    const id = run.only().id;
    const callsBeforeCancel = run.provider.chat.mock.calls.length;

    run.tasks.cancel(id);
    // The run reaches its end without the answer: the question no longer holds it.
    await vi.waitFor(
      () => expect((run.orch as unknown as { activeRunScopes: Map<string, number> }).activeRunScopes.size).toBe(0),
      { timeout: 5_000 },
    );
    answer("Yes");
    await run.settled(id);

    expect(run.deleteTool.execute).not.toHaveBeenCalled();
    expect(run.provider.chat.mock.calls.length).toBe(callsBeforeCancel);
  });

  it("does not ask a sender whose stored profile is autonomous", async () => {
    const run = setup({ autonomousInProfile: true });
    // As `/autonomous on` stored it before a restart: nothing is in the policy's memory.
    await run.profiles!.setAutonomousMode(SENDER, true, Date.now() + 3_600_000);
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("does not ask on a channel that cannot ask: the run goes on as before", async () => {
    const run = setup({ canAsk: false });
    await run.send();
    await run.settled();

    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});

describe("a task nobody sent from a chat", () => {
  it.each([
    ["a daemon's", "daemon", { origin: "daemon" as const }],
    ["a campaign's", "telegram", { campaignId: "campaign-1" }],
    ["one submitted by the system", "telegram", {}],
  ])("%s task never waits for a person", async (_name, channelType, submitted) => {
    const run = setup();
    run.tasks.submit(CHAT, channelType, "delete the old notes", { userId: SENDER, ...submitted });
    await run.settled();

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("a retry of a chat task never waits for a person", async () => {
    const run = setup();
    await run.send();
    await run.settled();
    const first = run.only().id;

    run.resetScript();
    const retry = run.tasks.retryTask(first)!;
    await run.settled(retry.id);

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(2);
  });
});

// The keep-alive retries a blocked chat task by itself, with nobody waiting. A
// run that asks nobody would do what the person had just refused.
describe("a retry of a chat task whose question got no yes", () => {
  it.each([["refused", "No"], ["not answered", "timeout"]])(
    "%s: denies without asking, on the retry and on the one after it",
    async (_name, answer) => {
      const run = setup({ answer: async () => answer });
      await run.send();
      await run.settled();

      run.resetScript();
      const retry = run.tasks.retryTask(run.only().id)!;
      await run.settled(retry.id);
      run.resetScript();
      const again = run.tasks.retryTask(retry.id)!;
      await run.settled(again.id);

      expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
      expect(run.deleteTool.execute).not.toHaveBeenCalled();
    },
  );
});

// The gate's own edges, with the run's context set the way the runner sets it.
describe("what a chat request's run asks about, and which runs never ask", () => {
  const lines = (count: number) => Array.from({ length: count }, (_, i) => `line ${i}`).join("\n");

  function gate(options: Parameters<typeof setup>[0] = {}) {
    const run = setup(options);
    const taskRunId = `task_gate_${Math.random().toString(36).slice(2)}`;
    noteWaitingPerson({ id: taskRunId }, { userId: SENDER });
    const call = (name: string, input: Record<string, unknown>, extra: { mode?: string; signal?: AbortSignal } = {}) => {
      const orch = run.orch as unknown as {
        withTaskExecutionContext<T>(context: object, fn: () => Promise<T>): Promise<T>;
        executeToolCalls(chatId: string, calls: ToolCall[], options: object): Promise<Array<{ content: string }>>;
        addTool(tool: object): void;
      };
      if (name !== "file_delete") orch.addTool({ ...run.deleteTool, name });
      return orch.withTaskExecutionContext({ chatId: CHAT, taskRunId, identityKey: SENDER }, () =>
        orch.executeToolCalls(CHAT, [{ id: "tc", name, input }], { mode: "background", ...extra }),
      );
    };
    return { ...run, call };
  }

  it("asks about a large edit and not about a small one", async () => {
    const run = gate();
    await run.call("file_edit", { path: "notes/a.txt", old_string: "a", new_string: lines(3) });
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    await run.call("file_edit", { path: "notes/a.txt", old_string: "a", new_string: lines(80) });
    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(2);
  });

  it("keeps the run's own refusal of a destructive command: a yes cannot lift it", async () => {
    const run = gate();
    const [result] = await run.call("shell_exec", { command: "rm -rf notes" });
    expect(result!.content).toContain("looks destructive");
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("never asks from a supervisor node or a delegated worker", async () => {
    const run = gate();
    await run.call("file_delete", { path: "notes/a.txt" }, { mode: "delegated" });
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("does not put a question for a run that is already cancelled", async () => {
    const run = gate();
    await run.call("file_delete", { path: "notes/a.txt" }, { signal: AbortSignal.abort() });
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("asks nothing on a hub chat whose channel cannot ask", async () => {
    const run = gate();
    (run.orch as unknown as { channel: Record<string, unknown> }).channel.canRequestConfirmation = () => false;
    await run.call("file_delete", { path: "notes/a.txt" });
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});
