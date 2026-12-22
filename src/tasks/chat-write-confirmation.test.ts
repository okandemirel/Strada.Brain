/**
 * REQUIRE_EDIT_CONFIRMATION for requests a person sends in a chat (ADR-017).
 *
 * One judge decides every write of such a request, whichever way it runs: it
 * approves what can be undone, asks its sender about what cannot, and lets
 * earlier yes answers widen what it approves. Driven here over the route a
 * message really takes (router, task manager, background executor, the V2
 * worker run and the tool gate); only the provider, the channel and the tools
 * are stand-ins. The delegated sub-agent has a test of its own beside
 * delegation-manager.ts.
 */

import { describe, it, expect, vi, afterEach } from "vitest";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import Database from "better-sqlite3";
import type { ProviderResponse } from "../agents/providers/provider-core.interface.js";
import { markSystemInterruption, SUPERSEDED_BY_RETRY } from "./interruption.js";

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
  const [orchestrator, executor, router, manager, storage, profiles, logger, gate, bootstrap, leases, commands] = await Promise.all([
    import("../agents/orchestrator.js"),
    import("./background-executor.js"),
    import("./message-router.js"),
    import("./task-manager.js"),
    import("./task-storage.js"),
    import("../memory/unified/user-profile-store.js"),
    import("../utils/logger.js"),
    import("../agents/orchestrator-write-gate.js"),
    import("../core/bootstrap.js"),
    import("../agents/multi/workspace-lease-manager.js"),
    import("./autonomous-command.js"),
  ]);
  logger.createLogger("error", join(tmpdir(), "strada-chat-confirm-test.log"));
  return { ...orchestrator, ...executor, ...router, ...manager, ...storage, ...profiles, ...gate, ...bootstrap, ...leases, ...commands };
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

/** git without what a hook exports: GIT_DIR would aim it at this repository. */
function git(cwd: string, ...args: string[]): void {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")));
  execFileSync("git", ["-c", "user.email=t@example.invalid", "-c", "user.name=t", "-c", "commit.gpgsign=false", ...args], {
    cwd,
    env,
    stdio: "ignore",
  });
}

function put(root: string, path: string, content = "before\n"): string {
  mkdirSync(dirname(join(root, path)), { recursive: true });
  writeFileSync(join(root, path), content);
  return join(root, path);
}

/** The project under git, with these files committed. */
function commit(root: string, ...paths: string[]): void {
  git(root, "init", "-q");
  writeFileSync(join(root, ".gitignore"), "tasks.db*\nprofiles.db*\nmemory/\n.strada*\n");
  for (const path of paths) put(root, path);
  git(root, "add", ".gitignore", ...paths);
  git(root, "commit", "-qm", "seed");
}

function setup(
  options: {
    answer?: (request: { userId?: string; question: string }) => Promise<string>;
    canAsk?: boolean;
    calls?: ToolCall[];
    autonomousInProfile?: boolean;
    /** REQUIRE_EDIT_CONFIRMATION; on unless a case turns it off. */
    requireConfirmation?: boolean;
    /** Task runs get a workspace lease, as they do in the daemon. */
    leased?: boolean;
    /** The model says nothing after its tool calls: the process dies mid-run. */
    stallAfterTools?: boolean;
    /** Start over the files a previous process left. */
    restart?: { dir: string; loaded: Awaited<ReturnType<typeof loadProcess>> };
  } = {},
) {
  const { Orchestrator, BackgroundExecutor, MessageRouter, TaskManager, TaskStorage, WorkspaceLeaseManager } =
    options.restart?.loaded ?? processOne;
  const dir = options.restart?.dir ?? mkdtempSync(join(tmpdir(), "strada-chat-confirm-"));
  const calls = options.calls ?? [deleteCall("a")];
  // Notes nothing keeps a copy of: no repository holds them.
  if (!options.restart) for (const name of ["a", "b"]) put(dir, `notes/${name}.txt`);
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
  let profilesDb: Database.Database | undefined;
  if (options.autonomousInProfile) {
    profilesDb = new Database(join(dir, "profiles.db"));
    profiles = new UserProfileStore(profilesDb);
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
    requireConfirmation: options.requireConfirmation ?? true,
    memoryDbPath: join(dir, "memory"),
    userProfileStore: profiles,
  } as never);

  const storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  let workspaceLeaseManager: InstanceType<typeof WorkspaceLeaseManager> | undefined;
  if (options.leased) {
    const leaseRoot = mkdtempSync(join(tmpdir(), "strada-chat-leases-"));
    cleanups.push(() => rmSync(leaseRoot, { recursive: true, force: true }));
    workspaceLeaseManager = new WorkspaceLeaseManager({ projectRoot: dir, leaseRoot });
  }
  const executor = new BackgroundExecutor({ orchestrator: orch, ...(workspaceLeaseManager ? { workspaceLeaseManager } : {}) });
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
    profilesDb?.close(); // before the directory goes: Windows keeps an open file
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

  it("asks nothing more about that task after a no, and denies what it would ask", async () => {
    const run = setup({ answer: async () => "No", calls: [deleteCall("a"), deleteCall("b")] });
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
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

  it("denies what it would ask where the channel cannot ask", async () => {
    const run = setup({ canAsk: false });
    await run.send();
    await run.settled();

    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("asks nobody when REQUIRE_EDIT_CONFIRMATION is off", async () => {
    const run = setup({ requireConfirmation: false });
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).not.toHaveBeenCalled();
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

});

describe("a retry of a chat task whose question got a yes", () => {
  it("asks its sender about its own operations", async () => {
    const run = setup();
    await run.send();
    await run.settled();
    const first = run.only().id;

    run.resetScript();
    const retry = run.tasks.retryTask(first)!;
    await run.settled(retry.id);

    expect(run.requestConfirmation).toHaveBeenCalledTimes(2);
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

  it("after a yes: the node asks the sender about its own delete", async () => {
    const run = setup();
    await run.send();
    await run.settled();
    const supervised = superviseWithOneNode(run);

    const retry = run.tasks.retryTask(run.only().id)!;
    await run.settled(retry.id);

    expect(supervised).toHaveBeenCalledTimes(1);
    expect(run.requestConfirmation).toHaveBeenCalledTimes(2);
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

  it("asks the sender again after a yes, and runs on yes", async () => {
    const { second } = await restartAfterQuestion({ stallAfterTools: true });

    expect(second.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(second.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});

describe("a person who continues a task that got no yes", () => {
  it("is not asked again: the no holds for the whole lineage", async () => {
    const run = setup({ answer: async () => "No" });
    await run.send();
    await run.settled();

    run.resetScript();
    run.requestConfirmation.mockImplementation(async () => "Yes");
    // As /resume does it: the continuation is recorded under the person.
    const retry = noteWaitingPerson(run.tasks.retryTask(run.only().id), { userId: SENDER })!;
    await run.settled(retry.id);

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });
});

// The gate's own edges, with the run's context set the way the runner sets it.
const lines = (count: number) => Array.from({ length: count }, (_, i) => `line ${i}`).join("\n");

/** A tool that really writes what it is given, as the file tools do. */
const writer = {
  name: "file_write",
  description: "write a file",
  inputSchema: { type: "object" as const, properties: {} },
  metadata: { readOnly: false },
  execute: vi.fn(async (input: Record<string, unknown>, context: { projectPath: string }) => {
    put(context.projectPath, String(input["path"]), String(input["content"]));
    return { content: "written" };
  }),
};

interface CallExtra {
  mode?: string;
  signal?: AbortSignal;
  runId?: string;
  workspaceLease?: { path: string };
}

interface Gated {
  withTaskExecutionContext<T>(context: object, fn: () => Promise<T>): Promise<T>;
  executeToolCalls(chatId: string, calls: ToolCall[], options: object): Promise<Array<{ content: string }>>;
  addTool(tool: object): void;
}

function gate(options: Parameters<typeof setup>[0] & { committed?: string[] } = {}) {
  const run = setup(options);
  // Here the model is only asked to review shell commands, and it lets them through.
  run.provider.chat.mockImplementation(async () => reply('{"decision":"approve","reason":"ok"}'));
  if (options.committed) commit(run.dir, ...options.committed);
  const orch = run.orch as unknown as Gated;

  /** A chat request's task row, as the router leaves it. */
  const task = (userId = SENDER) => {
    const id = `task_gate_${Math.random().toString(36).slice(2)}`;
    run.storage.save({
      id, chatId: CHAT, channelType: "telegram", userId, title: "gate", prompt: "gate",
      status: TaskStatus.executing, progress: [], createdAt: Date.now(), updatedAt: Date.now(),
    } as never);
    noteWaitingPerson({ id }, { userId, channelType: "telegram" });
    return id;
  };
  const taskRunId = task();

  const call = (name: string, input: Record<string, unknown>, extra: CallExtra = {}, tool?: object) => {
    const { runId = taskRunId, ...rest } = extra;
    if (tool) orch.addTool(tool);
    else if (name !== "file_delete") orch.addTool({ ...run.deleteTool, name });
    return orch.withTaskExecutionContext({ chatId: CHAT, taskRunId: runId, identityKey: SENDER }, () =>
      orch.executeToolCalls(CHAT, [{ id: "tc", name, input }], { mode: "background", ...rest }),
    );
  };
  /** Tools the run holds beside file_delete: a batch or a chain reaches only those. */
  const holds = (...names: string[]) => {
    for (const name of names) orch.addTool({ ...run.deleteTool, name });
  };
  /** A file that is there before the call and that nothing keeps a copy of. */
  const existing = (path: string, root = run.dir) => put(root, path);
  const asked = () => run.requestConfirmation.mock.calls.length;
  return { ...run, call, holds, existing, taskRunId, task, asked };
}

const writeTool = (name: string) => ({
  name,
  description: name,
  inputSchema: { type: "object" as const, properties: {} },
  metadata: { isReadOnly: false },
  execute: vi.fn().mockResolvedValue({ content: "ran" }),
});

describe("what a chat request is asked about", () => {
  const committed = ["notes/a.txt", "notes/b.txt"];

  it.each<[string, string, Record<string, unknown>]>([
    ["a new file of 200 lines", "file_write", { path: "notes/new.txt", content: lines(200) }],
    ["an edit of 80 lines in a committed file", "file_edit", { path: "notes/a.txt", old_string: "a", new_string: lines(80) }],
    ["an overwrite of a committed file", "file_write", { path: "notes/a.txt", content: "after" }],
    ["a delete of a committed file", "file_delete", { path: "notes/a.txt" }],
    ["a rename of a committed file", "file_rename", { old_path: "notes/a.txt", new_path: "notes/c.txt" }],
    ["a shell command the local review lets through", "shell_exec", { command: "dotnet build" }],
    ["a commit", "git_commit", { message: "keep the notes" }],
    ["a stash", "git_stash", { action: "push" }],
    ["a new branch", "git_branch", { action: "create", name: "notes" }],
    ["a generator", "strada_create_module", { name: "Notes" }],
  ])("approves %s", async (_name, tool, input) => {
    const run = gate({ committed });
    await run.call(tool, input, {}, writeTool(tool));

    expect(run.asked()).toBe(0);
  });

  it.each<[string, string, Record<string, unknown>]>([
    ["a push", "git_push", {}],
    ["a reset", "git_reset", { mode: "hard" }],
    ["a dropped stash", "git_stash", { action: "drop" }],
    ["a push from the shell", "shell_exec", { command: "git push origin main" }],
    ["a branch deleted from the shell", "shell_exec", { command: "cd . && git branch -d notes" }],
    ["a directory delete", "file_delete_directory", { path: "notes" }],
    ["a write outside the project", "file_write", { path: "../outside.txt", content: "after" }],
    ["an overwrite of an untracked file", "file_write", { path: "notes/loose.txt", content: "after" }],
    ["a delete of an untracked file", "file_delete", { path: "notes/loose.txt" }],
    ["a rename of an untracked file", "file_rename", { old_path: "notes/loose.txt", new_path: "notes/c.txt" }],
    ["a rename onto an untracked file", "file_rename", { old_path: "notes/a.txt", new_path: "notes/loose.txt", overwrite: true }],
  ])("asks about %s", async (_name, tool, input) => {
    const run = gate({ committed, answer: async () => "No" });
    run.existing("notes/loose.txt");
    const stub = writeTool(tool);
    const [result] = await run.call(tool, input, {}, stub);

    expect(run.asked(), result!.content).toBe(1);
    expect(stub.execute).not.toHaveBeenCalled();
  });

  it("asks about a committed file with changes nobody committed", async () => {
    const run = gate({ committed });
    writeFileSync(join(run.dir, "notes/a.txt"), "edited since the commit\n");
    await run.call("file_write", { path: "notes/a.txt", content: "after" });

    expect(run.asked()).toBe(1);
  });

  it("asks about any existing file of a project that is not a repository, however the path is spelled", async () => {
    const run = gate({ answer: async () => "No" });
    const absolute = join(run.dir, "notes/a.txt");
    const link = join(mkdtempSync(join(tmpdir(), "strada-chat-link-")), "project");
    cleanups.push(() => rmSync(dirname(link), { recursive: true, force: true }));
    symlinkSync(run.dir, link, "junction");
    // After one no, a spelling the judge still sees as that file is denied.
    for (const path of ["notes/a.txt", "./notes/../notes/a.txt", absolute, join(link, "notes/a.txt")]) {
      await run.call("file_write", { path, content: "after" });
    }

    expect(run.asked()).toBe(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("keeps the run's own refusal of a destructive command: a yes cannot lift it", async () => {
    const run = gate();
    const [result] = await run.call("shell_exec", { command: "rm -rf notes" });

    expect(result!.content).toContain("looks destructive");
    expect(run.asked()).toBe(0);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("counts a file the task wrote as its own, until somebody else changes it", async () => {
    const run = gate();
    writer.execute.mockClear();
    await run.call("file_write", { path: "notes/mine.txt", content: "one" }, {}, writer);
    await run.call("file_write", { path: "notes/mine.txt", content: "two" }, {}, writer);
    expect(run.asked()).toBe(0);

    writeFileSync(join(run.dir, "notes/mine.txt"), "a person's words\n");
    await run.call("file_write", { path: "notes/mine.txt", content: "three" }, {}, writer);
    expect(run.asked()).toBe(1);
  });

  it("approves in a leased run what its change review keeps, and still asks about a push", async () => {
    const run = gate();
    const lease = mkdtempSync(join(tmpdir(), "strada-chat-lease-"));
    cleanups.push(() => rmSync(lease, { recursive: true, force: true }));
    run.existing("notes/only-in-lease.txt", lease);
    const inLease = { workspaceLease: { path: lease } };

    await run.call("file_write", { path: "notes/only-in-lease.txt", content: "after" }, inLease);
    await run.call("file_delete", { path: "notes/only-in-lease.txt" }, inLease);
    expect(run.asked()).toBe(0);
    await run.call("git_push", {}, inLease);
    expect(run.asked()).toBe(1);
  });

  it("approves a delete on the whole route when the run holds a lease", async () => {
    const run = setup({ leased: true, calls: [deleteCall("a")] });
    commit(run.dir, "notes/c.txt");
    await run.send();
    await run.settled();

    expect(run.requestConfirmation).not.toHaveBeenCalled();
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});

describe("how much one task may change before it is asked about", () => {
  const notes = Array.from({ length: 20 }, (_, i) => `notes/n${i}.txt`);

  it("asks at the sixteenth deleted file, and a yes covers the next ones", async () => {
    const run = gate({ committed: notes });
    for (const path of notes.slice(0, 15)) await run.call("file_delete", { path });
    expect(run.asked()).toBe(0);
    await run.call("file_delete", { path: notes[15] });
    expect(run.asked()).toBe(1);
    await run.call("file_delete", { path: notes[16] });
    expect(run.asked()).toBe(1);
  });

  it("counts the steps of a batch one by one", async () => {
    const run = gate({ committed: notes });
    run.holds("batch_execute");
    await run.call("batch_execute", {
      operations: notes.slice(0, 16).map((path) => ({ tool: "file_delete", input: { path } })),
    });

    expect(run.asked()).toBe(1);
  });
});

describe("batches and chains", () => {
  const edit = { tool: "file_edit", input: { path: "notes/a.txt", old_string: "a", new_string: lines(30) } };

  it("asks nothing about a batch whose every step is approved", async () => {
    const run = gate({ committed: ["notes/a.txt"] });
    run.holds("batch_execute", "file_edit", "file_write", "git_commit", "shell_exec");
    await run.call("batch_execute", {
      operations: [
        edit,
        edit,
        { tool: "file_write", input: { path: "notes/new.txt", content: lines(200) } },
        { tool: "shell_exec", input: { command: "dotnet build" } },
        { tool: "git_commit", input: { message: "keep the notes" } },
      ],
    });

    expect(run.asked()).toBe(0);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("does not judge a read named in a batch or a chain", async () => {
    const run = gate();
    const read = { ...run.deleteTool, name: "file_read", metadata: { readOnly: true } };
    (run.orch as unknown as { addTool(tool: object): void }).addTool(read);
    run.holds("batch_execute", "file_write");
    await run.call("batch_execute", { operations: [{ tool: "file_read", input: { path: "notes/a.txt" } }] });
    await run.call("notes_copy", {}, {}, {
      ...run.deleteTool,
      name: "notes_copy",
      plannedOperations: () => [
        { tool: "file_read", input: { path: "notes/a.txt" }, unresolved: [] },
        { tool: "file_write", input: { path: "notes/copy.txt", content: "after" }, unresolved: [] },
      ],
    });

    expect(run.asked()).toBe(0);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(2);
  });

  it("asks once about a batch with steps it would ask about", async () => {
    const run = gate();
    run.holds("batch_execute", "file_edit", "file_delete");
    await run.call("batch_execute", {
      operations: [deleteCallOp("a"), deleteCallOp("b")],
    });

    expect(run.asked()).toBe(1);
  });

  it("judges a chain by its steps as it does a batch", async () => {
    const run = gate();
    run.holds("file_write");
    const chain = (name: string, path: string) => ({
      ...run.deleteTool,
      name,
      plannedOperations: () => [{ tool: "file_write", input: { path, content: "after" }, unresolved: [] }],
    });
    await run.call("notes_add", {}, {}, chain("notes_add", "notes/new.txt"));
    expect(run.asked()).toBe(0);
    await run.call("notes_replace", {}, {}, chain("notes_replace", "notes/a.txt"));
    expect(run.asked()).toBe(1);
  });
});

describe("every way a chat request's work runs", () => {
  it("asks the sender from a supervisor node", async () => {
    const run = gate();
    await run.call("file_delete", { path: "notes/a.txt" }, { mode: "delegated", runId: `${run.taskRunId}:n1` });

    expect(run.asked()).toBe(1);
    expect(run.requestConfirmation.mock.calls[0]![0]).toMatchObject({ chatId: CHAT, userId: SENDER });
  });

  it("puts the questions of one task one at a time", async () => {
    let open = 0;
    let most = 0;
    const run = gate({
      answer: async () => {
        most = Math.max(most, ++open);
        await new Promise((resolve) => setTimeout(resolve, 20));
        open -= 1;
        return "Yes";
      },
    });
    await Promise.all(["a", "b"].map((name) =>
      run.call("file_delete", { path: `notes/${name}.txt` }, { mode: "delegated", runId: `${run.taskRunId}:${name}` })));

    expect(run.asked()).toBe(2);
    expect(most).toBe(1);
  });

  it("asks nothing more after a no, from a node either, and lets what is approved go on", async () => {
    const run = gate({ answer: async () => "No" });
    await run.call("file_delete", { path: "notes/a.txt" });
    await run.call("file_delete", { path: "notes/b.txt" }, { mode: "delegated", runId: `${run.taskRunId}:n1` });
    await run.call("file_write", { path: "notes/new.txt", content: "new" });
    await run.call("shell_exec", { command: "dotnet build" });

    expect(run.asked()).toBe(1);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(2);
  });

  it("lets a lineage that got no go on once its sender has switched autonomous mode on", async () => {
    const run = gate({ answer: async () => "No", autonomousInProfile: true });
    await run.call("file_delete", { path: "notes/a.txt" });
    await run.profiles!.setAutonomousMode(SENDER, true, Date.now() + 3_600_000);
    await run.call("file_delete", { path: "notes/a.txt" }, { mode: "delegated", runId: `${run.taskRunId}:n1` });

    expect(run.asked()).toBe(1);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(1);
  });

  it("does not put a question for a run that is already cancelled", async () => {
    const run = gate();
    await run.call("file_delete", { path: "notes/a.txt" }, { signal: AbortSignal.abort() });

    expect(run.asked()).toBe(0);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("denies on a hub chat whose channel cannot ask", async () => {
    const run = gate();
    (run.orch as unknown as { channel: Record<string, unknown> }).channel.canRequestConfirmation = () => false;
    await run.call("file_delete", { path: "notes/a.txt" });

    expect(run.asked()).toBe(0);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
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

  // Handing work over writes nothing; the sub-agent's writes are judged themselves.
  it("does not ask about handing work to a sub-agent, also after a no", async () => {
    const run = gate({ answer: async () => "No" });
    const tools = delegationTools();
    await run.call("file_delete", { path: "notes/a.txt" });
    await run.call("delegate_code_review", { task: "review" }, {}, tools.single);
    await run.call("swarm_tasks", { tasks: [{ task: "a" }, { task: "b" }] }, {}, tools.swarm);

    expect(run.asked()).toBe(1);
    expect(tools.delegate).toHaveBeenCalledTimes(3);
  });

  it("names the tool when the write has no path", async () => {
    const run = gate({ answer: async () => "No" });
    await run.call("git_push", {}, {}, writeTool("git_push"));

    expect(run.requestConfirmation.mock.calls[0]![0]).toMatchObject({
      question: "Confirm git push of the current branch to remote `origin`?",
    });
  });
});

describe("trust earned by yes answers", () => {
  /** A task of this sender that deletes these loose files and ends as said. */
  async function taskThatDeletes(run: ReturnType<typeof gate>, names: string[], end: "completed" | "failed", userId = SENDER) {
    const id = run.task(userId);
    for (const name of names) {
      run.existing(`loose/${name}.txt`);
      await run.call("file_delete", { path: `loose/${name}.txt` }, { runId: id });
    }
    if (end === "completed") run.tasks.complete(id as never, "Done.");
    else run.tasks.fail(id as never, "broke");
    return run.tasks.getStatus(id as never)!;
  }
  const askedBy = async (run: ReturnType<typeof gate>, work: () => Promise<unknown>) => {
    const before = run.asked();
    await work();
    return run.asked() - before;
  };

  it("approves after three yes answers in completed tasks, and says so in the result", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2", "3"], "completed");
    let done: { result?: string } = {};
    // What the channel is sent is the event's text, not the stored row.
    const sent: string[] = [];
    run.tasks.on("task:completed", (_task: unknown, result: string) => sent.push(result));
    expect(await askedBy(run, async () => { done = await taskThatDeletes(run, ["4"], "completed"); })).toBe(0);
    expect(done.result).toContain("Approved without asking");
    expect(sent.at(-1)).toContain("Approved without asking");
  });

  it("counts no yes of a task that failed, and a failure starts the count again", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2"], "completed");
    await taskThatDeletes(run, ["3"], "failed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["4", "5", "6"], "completed"))).toBe(3);
  });

  /** A task that deletes one loose file under a yes and stops blocked. */
  async function blocked(run: ReturnType<typeof gate>, name: string) {
    const id = run.task(SENDER);
    run.existing(`loose/${name}.txt`);
    await run.call("file_delete", { path: `loose/${name}.txt` }, { runId: id });
    run.tasks.block(id as never, "needs another try");
    return id;
  }

  it("counts the yes of a task that blocked once its retry completes", async () => {
    const run = gate();
    for (const name of ["1", "2", "3"]) {
      const retry = run.tasks.retryTask(await blocked(run, name) as never)!;
      run.tasks.complete(retry.id, "Done.");
    }
    expect(await askedBy(run, () => taskThatDeletes(run, ["4"], "completed"))).toBe(0);
  });

  it("counts nothing for a blocked task whose retry failed, and starts again", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2"], "completed");
    const retry = run.tasks.retryTask(await blocked(run, "3") as never)!;
    run.tasks.fail(retry.id, "broke");
    // Still at two without the failure, so one more yes would have been enough.
    await taskThatDeletes(run, ["4"], "completed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["5"], "completed"))).toBe(1);
  });

  it("is not lost when /retry sets a blocked task aside", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2", "3"], "completed");
    run.tasks.fail(await blocked(run, "4") as never, SUPERSEDED_BY_RETRY);
    expect(await askedBy(run, () => taskThatDeletes(run, ["5"], "completed"))).toBe(0);
  });

  it.each(["yes", "Y", "Evet"])("takes a typed %s for a yes", async (answer) => {
    const run = gate();
    run.requestConfirmation.mockImplementation(async () => answer);
    await taskThatDeletes(run, ["1", "2", "3"], "completed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["4"], "completed"))).toBe(0);
  });

  it("says why it asks in a sentence that reads", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1"], "completed");
    expect(run.requestConfirmation.mock.calls[0]![0].details).toContain("Why this is asked: deletes loose/1.txt");
  });

  it("starts the count again after a no", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2"], "completed");
    run.requestConfirmation.mockImplementationOnce(async () => "No");
    await taskThatDeletes(run, ["3"], "completed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["4", "5", "6"], "completed"))).toBe(3);
  });

  // The count is read while a task runs, so only the task after next shows it.
  it.each(["failed task", "no"])("counts from zero after a %s", async (what) => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2"], "completed");
    if (what === "no") run.requestConfirmation.mockImplementationOnce(async () => "No");
    await taskThatDeletes(run, ["3"], what === "no" ? "completed" : "failed");
    await taskThatDeletes(run, ["4"], "completed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["5"], "completed"))).toBe(1);
  });

  it("is not lost when a restart or a shutdown interrupts a task", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2", "3"], "completed");
    // Recovery writes the interruption as an error, then pauses the task.
    const id = run.task(SENDER);
    run.existing("loose/4.txt");
    await run.call("file_delete", { path: "loose/4.txt" }, { runId: id });
    run.tasks.fail(id as never, markSystemInterruption("Task interrupted by system restart."));

    expect(await askedBy(run, () => taskThatDeletes(run, ["5"], "completed"))).toBe(0);
  });

  it("is each person's own", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2", "3"], "completed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["4"], "completed", "sender-2"))).toBe(1);
  });

  it("covers three files of a task after three yes answers, ten after ten", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2", "3"], "completed");
    expect(await askedBy(run, () => taskThatDeletes(run, ["4", "5", "6", "7"], "completed"))).toBe(1);
    // Four answers so far; six more make ten.
    for (let i = 0; i < 6; i++) {
      run.requestConfirmation.mockClear();
      await taskThatDeletes(run, [`a${i}`, `b${i}`, `c${i}`, `d${i}`], "completed");
    }
    expect(await askedBy(run, () =>
      taskThatDeletes(run, Array.from({ length: 10 }, (_, i) => `z${i}`), "completed"))).toBe(0);
  });

  it("is never earned by a push", async () => {
    const run = gate();
    for (let i = 0; i < 4; i++) {
      const id = run.task();
      await run.call("git_push", {}, { runId: id }, writeTool("git_push"));
      run.tasks.complete(id as never, "Done.");
    }

    expect(run.asked()).toBe(4);
  });

  it("is kept beside the tasks, across a restart", async () => {
    const run = gate();
    await taskThatDeletes(run, ["1", "2", "3"], "completed");

    vi.resetModules();
    const loaded = await loadProcess();
    const second = setup({ restart: { dir: run.dir, loaded } });
    loaded.noteWaitingPerson(
      second.tasks.submit(CHAT, "telegram", "delete the old notes", { userId: SENDER }),
      { userId: SENDER, channelType: "telegram" },
    );
    put(run.dir, "notes/a.txt");
    await second.settled();

    expect(second.requestConfirmation).not.toHaveBeenCalled();
    expect(second.deleteTool.execute).toHaveBeenCalledTimes(1);
  });
});

describe("a rerun outside the task manager (/retry of a blocked task)", () => {
  async function rerunAfter(answer: string) {
    const run = setup({ answer: async () => answer });
    await run.send();
    await run.settled();
    const id = run.only().id;
    run.storage.updateBlocked(id as never, "blocked");

    run.resetScript();
    put(run.dir, "notes/a.txt");
    const orch = run.orch as unknown as {
      taskManager: unknown;
      resubmitBlockedTask(id: string, options: object): Promise<{ status: string }>;
      sessionManager: { sessionLocks: Map<string, Promise<unknown>> };
    };
    orch.taskManager = run.tasks;
    expect(await orch.resubmitBlockedTask(id, { userId: SENDER })).toEqual({ status: "submitted" });
    await orch.sessionManager.sessionLocks.get(CHAT);
    return run;
  }

  it("keeps the no of the task it reruns", async () => {
    const run = await rerunAfter("No");

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("keeps the no when a checkpoint of one of its nodes is continued", async () => {
    const run = setup({ answer: async () => "No" });
    await run.send();
    await run.settled();
    const task = run.only();

    run.resetScript();
    put(run.dir, "notes/a.txt");
    const orch = run.orch as unknown as {
      checkpointStore: unknown;
      continueFromCheckpoint(chatId: string, options: object): Promise<{ status: string }>;
      sessionManager: { sessionLocks: Map<string, Promise<unknown>> };
    };
    // A node saves its checkpoints under its own run id.
    const checkpoint = {
      taskId: `${task.id}:n1`, chatId: CHAT, userId: SENDER, channelType: "telegram",
      lastUserMessage: "delete the old notes", stage: "rolling", timestamp: Date.now(), touchedFiles: [],
    };
    orch.checkpointStore = { loadByTaskId: async () => checkpoint, clear: async () => {}, save: async () => {} };
    expect(await orch.continueFromCheckpoint(CHAT, { taskId: checkpoint.taskId, userId: SENDER }))
      .toMatchObject({ status: "resumed" });
    await vi.waitFor(() => expect(run.provider.chat.mock.calls.length).toBeGreaterThan(3), { timeout: 10_000 });
    await orch.sessionManager.sessionLocks.get(CHAT);

    expect(run.requestConfirmation).toHaveBeenCalledTimes(1);
    expect(run.deleteTool.execute).not.toHaveBeenCalled();
  });

  it("asks its sender after a yes", async () => {
    const run = await rerunAfter("Yes");

    expect(run.requestConfirmation).toHaveBeenCalledTimes(2);
    expect(run.deleteTool.execute).toHaveBeenCalledTimes(2);
  });
});

describe("/autonomous trust", () => {
  const command = async (run: ReturnType<typeof gate>, args: string[]) => {
    const { runAutonomousCommand } = processOne;
    const sendText = vi.fn().mockResolvedValue(undefined);
    await runAutonomousCommand(
      {
        channel: { sendText } as never, dmPolicy: undefined, userProfileStore: undefined, identityKey: "key",
        defaultEnabled: false, defaultHours: 24, heartbeatLoop: undefined,
      },
      CHAT,
      args,
      SENDER,
    );
    return sendText.mock.calls[0]![1] as string;
  };

  it("shows what the sender's own yes answers earned, and reset clears it", async () => {
    const run = gate();
    expect(await command(run, ["trust"])).toBe("No trust earned yet.");
    const id = run.task();
    for (const name of ["1", "2", "3"]) {
      run.existing(`loose/${name}.txt`);
      await run.call("file_delete", { path: `loose/${name}.txt` }, { runId: id });
    }
    run.tasks.complete(id as never, "Done.");

    expect(await command(run, ["trust"])).toMatch(/deleting files nothing keeps a copy of.*3 yes in a row, approved up to 3 files/);
    expect(await command(run, ["trust", "reset"])).toContain("Trust reset");
    expect(await command(run, ["trust"])).toBe("No trust earned yet.");
  });
});
