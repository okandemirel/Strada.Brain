/**
 * REQUIRE_EDIT_CONFIRMATION for requests a person sends in a chat.
 *
 * A channel message runs as a background task, and the write policy asked only
 * on the interactive path, which no channel message takes: with the setting on,
 * a delete asked nobody. Driven here over the route a message really takes
 * (router, task manager, background executor, the V2 worker run and the tool
 * gate); only the provider, the channel and the tool are stand-ins.
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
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

/** What a process loads. A restart is a second load: nothing in memory survives it. */
async function loadProcess() {
  const [orchestrator, executor, router, manager, storage, profiles, logger, gate, bootstrap] = await Promise.all([
    import("../agents/orchestrator.js"),
    import("./background-executor.js"),
    import("./message-router.js"),
    import("./task-manager.js"),
    import("./task-storage.js"),
    import("../memory/unified/user-profile-store.js"),
    import("../utils/logger.js"),
    import("../agents/orchestrator-write-gate.js"),
    import("../core/bootstrap.js"),
  ]);
  logger.createLogger("error", join(tmpdir(), "strada-chat-confirm-test.log"));
  return { ...orchestrator, ...executor, ...router, ...manager, ...storage, ...profiles, ...gate, ...bootstrap };
}

const processOne = await loadProcess();
const { UserProfileStore, noteWaitingPerson } = processOne;
const { TaskStatus } = await import("./types.js");
const { createMockChannel } = await import("../test-helpers.js");
const { DelegationTool } = await import("../agents/multi/delegation/delegation-tool.js");
const { SwarmTool } = await import("../agents/multi/delegation/swarm-tool.js");

type Orch = InstanceType<typeof processOne.Orchestrator>;
type ToolCall = { id: string; name: string; input: Record<string, unknown> };

const deleteCallOp = (id: string) => ({ tool: "file_delete", input: { path: `notes/${id}.txt` } });

/** A group chat: the sender's id is not the chat's id. */
const CHAT = "group-7";
const SENDER = "sender-1";

const cleanups: Array<() => void | Promise<void>> = [];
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
    /** The model says nothing after its tool calls: the process dies mid-run. */
    stallAfterTools?: boolean;
    /** Start over the files a previous process left. */
    restart?: { dir: string; loaded: Awaited<ReturnType<typeof loadProcess>> };
  } = {},
) {
  const { Orchestrator, BackgroundExecutor, MessageRouter, TaskManager, TaskStorage } =
    options.restart?.loaded ?? processOne;
  const dir = options.restart?.dir ?? mkdtempSync(join(tmpdir(), "strada-chat-confirm-"));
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
      if (options.stallAfterTools) return new Promise<ProviderResponse>(() => {});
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
    // The directory is the first process's to remove.
    if (!options.restart) rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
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

  return { dir, executor, storage, orch, tasks, send, only, settled, deleteTool, requestConfirmation, provider, profiles, resetScript: () => { turn = 0; } };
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

// An automatic retry's prompt carries a replay preface, which is long enough to
// be classified complex: with a supervisor configured its work runs as nodes,
// under a run id of their own. The plan is a stand-in; admission, the node
// bridge, the worker run and the tool gate are the real ones.
function superviseWithOneNode(run: ReturnType<typeof setup>) {
  const runNode = processOne.createSupervisorExecuteNodeBridge({
    backgroundExecutor: run.executor,
    orchestrator: run.orch,
  });
  const execute = vi.fn(async (_task: string, context: Record<string, unknown>) => {
    run.resetScript();
    await runNode(
      { id: "n1", task: "delete the old notes", dependsOn: [] } as never,
      context as never,
      new AbortController().signal,
    );
    return {
      success: true, partial: false, output: "done",
      totalNodes: 1, succeeded: 1, failed: 0, blocked: 0, skipped: 0, nodeResults: [],
    };
  });
  (run.orch as unknown as { supervisorBrain: object }).supervisorBrain = {
    shouldExecute: () => true,
    execute,
  };
  return execute;
}

describe("a retry of a chat task that runs as supervisor nodes", () => {
  it.each([["refused", "No"], ["not answered", "timeout"]])(
    "%s: the node does not do what got no yes, and asks nobody",
    async (_name, answer) => {
      const run = setup({ answer: async () => answer });
      await run.send();
      await run.settled();
      const supervised = superviseWithOneNode(run);

      const retry = run.tasks.retryTask(run.only().id)!;
      await run.settled(retry.id);

      expect(supervised).toHaveBeenCalledTimes(1);
      expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
      expect(run.deleteTool.execute).not.toHaveBeenCalled();
    },
  );

  it("after a yes: the node works as before", async () => {
    const run = setup();
    await run.send();
    await run.settled();
    const supervised = superviseWithOneNode(run);

    const retry = run.tasks.retryTask(run.only().id)!;
    await run.settled(retry.id);

    expect(supervised).toHaveBeenCalledTimes(1);
    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(2);
  });
});

// A restart parks the running task and boot resumes it by itself
// (recoverOnStartup, then resumeTask).
describe("a chat task resumed after a restart", () => {
  const restartAfterQuestion = async (before: Parameters<typeof setup>[0]) => {
    const first = setup(before);
    await first.send();
    await vi.waitFor(() => expect(first.requestConfirmation).toHaveBeenCalledTimes(1), { timeout: 15_000 });
    // With an answer, the run gets as far as its next model turn and stops there.
    if (before?.stallAfterTools) {
      await vi.waitFor(() => expect(first.provider.chat).toHaveBeenCalledTimes(3), { timeout: 15_000 });
    }
    const id = first.only().id;

    vi.resetModules();
    const second = setup({ restart: { dir: first.dir, loaded: await loadProcess() } });
    second.tasks.recoverOnStartup();
    expect(second.tasks.getStatus(id)!.status).toBe(TaskStatus.paused);
    const resumed = second.tasks.resumeTask(id)!;
    await second.settled(resumed.id);
    return { first, second };
  };

  it("does not do what was still being asked about", async () => {
    let answer: (value: string) => void = () => {};
    const open = () => new Promise<string>((resolve) => { answer = resolve; });
    const { first, second } = await restartAfterQuestion({ answer: open });

    expect(second.requestConfirmation).not.toHaveBeenCalled();
    expect(second.deleteTool.execute).not.toHaveBeenCalled();
    // Release the first process's run so that it can be shut down.
    answer("No");
    expect(first.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("does not do what was refused", async () => {
    const { second } = await restartAfterQuestion({ answer: async () => "No", stallAfterTools: true });

    expect(second.requestConfirmation).not.toHaveBeenCalled();
    expect(second.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("goes on as before when the sender had said yes", async () => {
    const { second } = await restartAfterQuestion({ stallAfterTools: true });

    expect(second.requestConfirmation).not.toHaveBeenCalled();
    expect(second.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});

describe("a person who continues a task that got no yes", () => {
  it("is asked again, and a yes runs it", async () => {
    const run = setup({ answer: async () => "No" });
    await run.send();
    await run.settled();

    run.resetScript();
    run.requestConfirmation.mockImplementation(async () => "Yes");
    // As /resume does it: the continuation is recorded under the person.
    const retry = noteWaitingPerson(run.tasks.retryTask(run.only().id), { userId: SENDER })!;
    await run.settled(retry.id);

    expect(run.requestConfirmation).toHaveBeenCalledTimes(2);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});

// The gate's own edges, with the run's context set the way the runner sets it.
describe("what a chat request's run asks about, and which runs never ask", () => {
  const lines = (count: number) => Array.from({ length: count }, (_, i) => `line ${i}`).join("\n");

  function gate(options: Parameters<typeof setup>[0] = {}) {
    const run = setup(options);
    const taskRunId = `task_gate_${Math.random().toString(36).slice(2)}`;
    // The run's task row: a hold is kept on it.
    run.storage.save({
      id: taskRunId, chatId: CHAT, channelType: "telegram", title: "gate", prompt: "gate",
      status: TaskStatus.executing, progress: [], createdAt: Date.now(), updatedAt: Date.now(),
    } as never);
    noteWaitingPerson({ id: taskRunId }, { userId: SENDER });
    const call = (
      name: string,
      input: Record<string, unknown>,
      extra: { mode?: string; signal?: AbortSignal; runId?: string; workspaceLease?: { path: string } } = {},
      tool?: object,
    ) => {
      const { runId = taskRunId, ...options } = extra;
      const orch = run.orch as unknown as {
        withTaskExecutionContext<T>(context: object, fn: () => Promise<T>): Promise<T>;
        executeToolCalls(chatId: string, calls: ToolCall[], options: object): Promise<Array<{ content: string }>>;
        addTool(tool: object): void;
      };
      if (tool) orch.addTool(tool);
      else if (name !== "file_delete") orch.addTool({ ...run.deleteTool, name });
      return orch.withTaskExecutionContext({ chatId: CHAT, taskRunId: runId, identityKey: SENDER }, () =>
        orch.executeToolCalls(CHAT, [{ id: "tc", name, input }], { mode: "background", ...options }),
      );
    };
    /** Tools the run holds beside file_delete: a batch or a chain reaches only those. */
    const holds = (...names: string[]) => {
      for (const name of names) {
        (run.orch as unknown as { addTool(tool: object): void }).addTool({ ...run.deleteTool, name });
      }
    };
    /** A file that is there before the call, under the project or under `root`. */
    const existing = (path: string, root = run.dir) => {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), "before\n");
      return join(root, path);
    };
    return { ...run, call, holds, existing, taskRunId };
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

  it("lets a held run go on once its sender has switched autonomous mode on", async () => {
    const run = gate({ answer: async () => "No", autonomousInProfile: true });
    await run.call("file_delete", { path: "notes/a.txt" });
    // `/autonomous` stores under the platform user id, which is not the node's identity here.
    await run.profiles!.setAutonomousMode(SENDER, true, Date.now() + 3_600_000);
    const orch = run.orch as unknown as {
      withTaskExecutionContext<T>(context: object, fn: () => Promise<T>): Promise<T>;
      executeToolCalls(chatId: string, calls: ToolCall[], options: object): Promise<unknown>;
    };
    await orch.withTaskExecutionContext(
      { chatId: CHAT, taskRunId: `${run.taskRunId}:n1`, identityKey: "linked-identity" },
      () => orch.executeToolCalls(CHAT, [deleteCall("a")], { mode: "delegated", userId: SENDER }),
    );

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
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

  const delegationTools = () => {
    const delegate = vi.fn(async () => ({ content: "reviewed", metadata: {} }));
    const manager = { delegate } as never;
    const type = { name: "code_review" } as never;
    return {
      delegate,
      single: new DelegationTool(type, manager, "agent-1" as never, 0),
      swarm: new SwarmTool([type], manager, "agent-1" as never, 0),
    };
  };

  // A delegation writes nothing itself, and a sub-agent asks nobody.
  it("does not ask about handing work to a sub-agent", async () => {
    const run = gate({ answer: async () => "timeout" });
    const tools = delegationTools();
    await run.call("delegate_code_review", { task: "review" }, {}, tools.single);
    await run.call("swarm_tasks", { tasks: [{ task: "a" }, { task: "b" }] }, {}, tools.swarm);

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(tools.delegate).toHaveBeenCalledTimes(3);
  });

  it("hands nothing to a sub-agent once a question got no yes", async () => {
    const run = gate({ answer: async () => "No" });
    const tools = delegationTools();
    await run.call("file_delete", { path: "notes/a.txt" });
    await run.call("delegate_code_review", { task: "delete the old notes" }, {}, tools.single);
    await run.call("swarm_tasks", { tasks: [{ task: "a" }, { task: "b" }] }, {}, tools.swarm);

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(tools.delegate).not.toHaveBeenCalled();
  });

  it("names the tool when the write has no path", async () => {
    const run = gate();
    const tool = { ...run.deleteTool, name: "switch_personality", metadata: { isReadOnly: false } };
    await run.call("switch_personality", { profile: "formal", content: lines(60) }, {}, tool);
    expect(run.requestConfirmation.mock.calls[0]![0]).toMatchObject({
      question: "Confirm `switch_personality`?",
      details: "Running switch_personality",
    });
  });

  // ADR-015: only what is hard to undo is asked about.
  it.each<[string, string, Record<string, unknown>]>([
    ["a new file of 200 lines", "file_write", { path: "notes/new.txt", content: lines(200) }],
    ["a shell command the local review lets through", "shell_exec", { command: "dotnet build" }],
    ["a commit", "git_commit", { message: "keep the notes" }],
    ["a stash", "git_stash", { action: "push" }],
    ["a branch", "git_branch", { action: "create", name: "notes" }],
    ["a generator", "strada_create_module", { name: "Notes" }],
  ])("does not ask about %s", async (_name, tool, input) => {
    const run = gate();
    await run.call(tool, input);

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it.each<[string, string, Record<string, unknown>]>([
    ["a delete", "file_delete", { path: "notes/a.txt" }],
    ["a directory delete", "file_delete_directory", { path: "notes" }],
    ["a rename", "file_rename", { old_path: "notes/a.txt", new_path: "notes/b.txt" }],
    ["a push", "git_push", {}],
    ["a reset", "git_reset", { mode: "hard" }],
    ["a note of 60 lines", "vault_write_note", { path: "notes/a.md", content: lines(60) }],
  ])("asks about %s", async (_name, tool, input) => {
    const run = gate({ answer: async () => "No" });
    // No git_reset tool ships with the product: this one says that it writes.
    await run.call(tool, input, {}, { ...run.deleteTool, name: tool, metadata: { isReadOnly: false } });

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("asks before a file_write replaces a file, however small and however the path is spelled", async () => {
    const run = gate();
    const absolute = run.existing("notes/a.txt");
    const link = join(mkdtempSync(join(tmpdir(), "strada-chat-link-")), "project");
    cleanups.push(() => rmSync(dirname(link), { recursive: true, force: true }));
    symlinkSync(run.dir, link, "junction");
    for (const path of ["notes/a.txt", "./notes/../notes/a.txt", absolute, join(link, "notes/a.txt")]) {
      await run.call("file_write", { path, content: "after" });
    }

    expect(run.requestConfirmation).toHaveBeenCalledTimes(4);
  });

  it("treats a file whose existence cannot be established as existing", async () => {
    const run = gate();
    await run.call("file_write", { path: "../outside.txt", content: "after" });

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
  });

  it("looks for the file in the workspace the run writes to", async () => {
    const run = gate();
    const lease = mkdtempSync(join(tmpdir(), "strada-chat-lease-"));
    cleanups.push(() => rmSync(lease, { recursive: true, force: true }));
    run.existing("notes/only-in-project.txt");
    run.existing("notes/only-in-lease.txt", lease);
    const inLease = { workspaceLease: { path: lease } };

    await run.call("file_write", { path: "notes/only-in-project.txt", content: "new here" }, inLease);
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    await run.call("file_write", { path: "notes/only-in-lease.txt", content: "after" }, inLease);
    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
  });

  const edit = (count: number) => ({
    tool: "file_edit",
    input: { path: "notes/a.txt", old_string: "a", new_string: lines(count) },
  });

  it("asks nothing about a batch whose every step would run unasked", async () => {
    const run = gate();
    run.holds("batch_execute", "file_edit", "file_write", "git_commit", "shell_exec");
    // Together the edits are over the line count; no step of the batch is.
    await run.call("batch_execute", {
      operations: [
        edit(30),
        edit(30),
        { tool: "file_write", input: { path: "notes/new.txt", content: lines(200) } },
        { tool: "shell_exec", input: { command: "dotnet build" } },
        { tool: "git_commit", input: { message: "keep the notes" } },
      ],
    });

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("asks once about a batch with a step it would ask about", async () => {
    const run = gate();
    run.holds("batch_execute", "file_edit", "file_write");
    run.existing("notes/a.txt");
    await run.call("batch_execute", {
      operations: [edit(3), deleteCallOp("a"), deleteCallOp("b")],
    });
    await run.call("batch_execute", { operations: [edit(3), edit(80)] });
    await run.call("batch_execute", {
      operations: [{ tool: "file_write", input: { path: "notes/a.txt", content: "after" } }],
    });

    expect(run.requestConfirmation).toHaveBeenCalledTimes(3);
  });

  it("judges a chain by its steps as it does a batch", async () => {
    const run = gate();
    run.holds("file_write");
    run.existing("notes/a.txt");
    const chain = (name: string, path: string) => ({
      ...run.deleteTool,
      name,
      plannedOperations: () => [{ tool: "file_write", input: { path, content: "after" }, unresolved: [] }],
    });
    await run.call("notes_add", {}, {}, chain("notes_add", "notes/new.txt"));
    expect(run.requestConfirmation).not.toHaveBeenCalled();
    await run.call("notes_replace", {}, {}, chain("notes_replace", "notes/a.txt"));
    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
  });

  // An automatic retry of a task that got no yes has nobody to ask.
  it("denies a held run only what would have been asked about", async () => {
    const run = gate();
    run.existing("notes/a.txt");
    const retry = `${run.taskRunId}_retry`;
    run.storage.save({
      id: retry, chatId: CHAT, channelType: "telegram", title: "retry", prompt: "retry",
      status: TaskStatus.executing, progress: [], createdAt: Date.now(), updatedAt: Date.now(),
    } as never);
    run.storage.setWriteWithheld(retry, true);
    const held = { runId: retry };

    await run.call("shell_exec", { command: "dotnet build" }, held);
    await run.call("file_write", { path: "notes/new.txt", content: lines(200) }, held);
    await run.call("file_edit", { path: "notes/a.txt", old_string: "a", new_string: "b" }, held);
    await run.call("git_commit", { message: "keep the notes" }, held);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(4);

    await run.call("file_delete", { path: "notes/a.txt" }, held);
    await run.call("file_write", { path: "notes/a.txt", content: "after" }, held);
    await run.call("git_push", {}, held);
    await run.call("file_edit", { path: "notes/a.txt", old_string: "a", new_string: lines(80) }, held);

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(4);
  });
});
