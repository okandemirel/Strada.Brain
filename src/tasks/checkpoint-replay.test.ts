import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { restoreFailedReplay } from "./checkpoint-replay.js";
import { CommandHandler } from "./command-handler.js";
import { TaskCheckpointStore } from "./task-checkpoint-store.js";
import { TaskManager } from "./task-manager.js";
import { TaskStorage } from "./task-storage.js";
import { TaskStatus, type Task } from "./types.js";

vi.mock("../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLoggerSafe: () => log, getLogger: () => log, createLogger: () => log };
});

const CHAT = "chat-1";

let dir: string;
let storage: TaskStorage;
let checkpoints: TaskCheckpointStore;
let manager: TaskManager;
let handler: CommandHandler;
const said: string[] = [];
const orchestrator = {
  continueFromCheckpoint: vi.fn(async () => ({ status: "resumed" as const, carried: Promise.resolve(true) })),
  resubmitBlockedTask: vi.fn(async () => ({ status: "submitted" as const })),
};

function task(id: string, status: TaskStatus, over: Partial<Task> = {}): Task {
  const row: Task = {
    id: id as Task["id"], chatId: CHAT, channelType: "cli", title: id, status, prompt: "Build the invoice page",
    progress: [], createdAt: Date.now(), updatedAt: Date.now(), ...over,
  };
  storage.save(row);
  return row;
}

async function checkpoint(taskId: string, timestamp = Date.now()): Promise<void> {
  await checkpoints.save({
    taskId, chatId: CHAT, timestamp, stage: "provider_failed", lastUserMessage: "Build the invoice page", touchedFiles: [],
  });
}

const BY_HAND: Array<[string, () => Promise<unknown>]> = [
  ["/continue", () => handler.handle(CHAT, "continue", [])],
  ["/retry", () => handler.handle(CHAT, "retry", [])],
  ["a plain 'devam et'", () => handler.tryHandleImplicitRecovery(CHAT, "devam et")],
  ["a budget sentence", () => handler.tryHandleImplicitRecovery(CHAT, "budget 500k")],
];

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "checkpoint-replay-"));
  storage = new TaskStorage(join(dir, "tasks.db"));
  storage.initialize();
  checkpoints = new TaskCheckpointStore(join(dir, "checkpoints.db"));
  checkpoints.initialize();
  manager = new TaskManager(storage, { resumeConversation: vi.fn() } as never);
  said.length = 0;
  orchestrator.continueFromCheckpoint.mockClear();
  orchestrator.resubmitBlockedTask.mockClear();
  const channel = {
    sendText: vi.fn(async (_chat: string, text: string) => { said.push(text); }),
    sendMarkdown: vi.fn(async (_chat: string, text: string) => { said.push(text); }),
  };
  handler = new CommandHandler(manager, channel as never);
  handler.setTaskCheckpointStore(checkpoints);
  handler.setOrchestrator(orchestrator as never);
  handler.setUnifiedBudgetManager({ updateConfig: vi.fn() } as never);
});

afterEach(() => {
  checkpoints.close();
  storage.close();
  rmSync(dir, { recursive: true, force: true });
});

describe("a task that is still running is not replayed", () => {
  it.each(BY_HAND)("%s reports the running task instead", async (_case, ask) => {
    task("task_live", TaskStatus.executing);
    await checkpoint("task_live");

    await ask();

    expect(orchestrator.continueFromCheckpoint).not.toHaveBeenCalled();
    expect(said.join("\n")).toContain("task_live");
    expect(said.join("\n")).toContain("executing");
    expect(await checkpoints.loadByTaskId("task_live")).not.toBeNull();
  });

  it("the same for a step of a running supervised task", async () => {
    task("task_live", TaskStatus.executing);
    await checkpoint("task_live:node_2");
    await handler.handle(CHAT, "continue", []);
    expect(orchestrator.continueFromCheckpoint).not.toHaveBeenCalled();
  });

  it("the same when the retry of an older checkpoint is what is running", async () => {
    task("task_old", TaskStatus.blocked, { createdAt: 1 });
    task("task_retry", TaskStatus.pending, { parentId: "task_old" as Task["id"] });
    await checkpoint("task_old");
    await handler.handle(CHAT, "retry", []);
    expect(orchestrator.continueFromCheckpoint).not.toHaveBeenCalled();
    expect(said.join("\n")).toContain("task_retry");
  });

  it("/retry without a checkpoint does not resubmit a task whose later attempt is running", async () => {
    task("task_old", TaskStatus.blocked, { createdAt: 1 });
    task("task_retry", TaskStatus.executing, { parentId: "task_old" as Task["id"] });
    await handler.handle(CHAT, "retry", []);
    expect(orchestrator.resubmitBlockedTask).not.toHaveBeenCalled();
  });

  it("still replays a blocked task, and an interactive run that has no task row", async () => {
    task("task_blocked", TaskStatus.blocked);
    await checkpoint("task_blocked", 1);
    await handler.handle(CHAT, "continue", []);
    await checkpoint("taskrun_interactive", 2);
    await handler.handle(CHAT, "continue", []);
    expect(orchestrator.continueFromCheckpoint).toHaveBeenCalledTimes(2);
  });
});

// A blocked row keeps a pending automatic retry (and the restart re-arm). Both
// act only on a row that is still blocked, so a replay by hand takes it over.
describe("a blocked task replayed by hand is set aside", () => {
  it.each(BY_HAND)("by %s", async (_case, ask) => {
    task("task_blocked", TaskStatus.blocked);
    await checkpoint("task_blocked");
    await ask();
    expect(orchestrator.continueFromCheckpoint).toHaveBeenCalledTimes(1);
    expect(storage.load("task_blocked" as never)?.status).toBe(TaskStatus.failed);
  });

  it("but stays blocked when the replay did not start", async () => {
    orchestrator.continueFromCheckpoint.mockResolvedValueOnce({ status: "error", reason: "resume_in_flight" } as never);
    task("task_blocked", TaskStatus.blocked);
    await checkpoint("task_blocked");
    await handler.handle(CHAT, "retry", []);
    expect(storage.load("task_blocked" as never)?.status).toBe(TaskStatus.blocked);
  });
});

describe("a new request is not taken as recovery", () => {
  it.each(["Add a Continue button to the invoice page", "do not continue"])(
    "leaves %j for the task queue, with a checkpoint pending",
    async (message) => {
      task("task_blocked", TaskStatus.blocked);
      await checkpoint("task_blocked");
      await expect(handler.tryHandleImplicitRecovery(CHAT, message)).resolves.toBe(false);
      expect(orchestrator.continueFromCheckpoint).not.toHaveBeenCalled();
    },
  );
});

// Rows written by an epoch rollover outlived the work they belonged to.
describe("the checkpoint of finished or cancelled work is not replayed", () => {
  it.each([
    ["completed", TaskStatus.completed],
    ["cancelled", TaskStatus.cancelled],
  ])("a %s task's row is dropped, by command and by a plain sentence", async (_case, status) => {
    task("task_done", status);
    await checkpoint("task_done");
    await checkpoint("task_done:node_1");

    await expect(handler.tryHandleImplicitRecovery(CHAT, "devam et")).resolves.toBe(false);
    await handler.handle(CHAT, "continue", []);

    expect(orchestrator.continueFromCheckpoint).not.toHaveBeenCalled();
    expect(said.join("\n")).toContain("No pending checkpoint");
    expect(await checkpoints.loadByTaskId("task_done")).toBeNull();
    expect(await checkpoints.loadByTaskId("task_done:node_1")).toBeNull();
  });

  it("does not hide a newer blocked task from /retry", async () => {
    task("task_done", TaskStatus.completed, { createdAt: 1 });
    await checkpoint("task_done");
    task("task_stuck", TaskStatus.blocked);
    await handler.handle(CHAT, "retry", []);
    expect(orchestrator.resubmitBlockedTask).toHaveBeenCalledWith("task_stuck", expect.anything());
  });

  it("falls through to an older checkpoint that is still unfinished", async () => {
    task("task_stuck", TaskStatus.blocked, { createdAt: 1 });
    await checkpoint("task_stuck", 1);
    task("task_done", TaskStatus.completed);
    await checkpoint("task_done", 2);
    await handler.handle(CHAT, "continue", []);
    expect(orchestrator.continueFromCheckpoint).toHaveBeenCalledWith(CHAT, expect.objectContaining({ taskId: "task_stuck" }));
  });
});

// The rows hold the whole prompt, and a task row can be pruned from history: the
// checkpoint goes when the work does, not only when somebody next asks for it.
describe("finishing or cancelling a task removes its checkpoints", () => {
  async function rows(...ids: string[]): Promise<string[]> {
    const left: string[] = [];
    for (const id of ids) if (await checkpoints.loadByTaskId(id)) left.push(id);
    return left;
  }

  it.each([
    ["completes", () => manager.complete("task_1" as never, "done")],
    ["is cancelled", () => manager.cancel("task_1" as never, { reason: "user" })],
  ])("when it %s: its own, its steps' and its earlier attempts'", async (_case, end) => {
    task("task_0", TaskStatus.failed, { createdAt: 1 });
    task("task_1", TaskStatus.executing, { parentId: "task_0" as Task["id"] });
    task("task_10", TaskStatus.blocked);
    for (const id of ["task_0", "task_1", "task_1:node_1", "task_10"]) await checkpoint(id);
    manager.setCheckpointStore(checkpoints);

    end();

    await vi.waitFor(async () => expect(await rows("task_0", "task_1", "task_1:node_1", "task_10")).toEqual(["task_10"]));
  });

  it("keeps the rows of an attempt the campaign cancelled only to resubmit", async () => {
    task("task_1", TaskStatus.executing);
    await checkpoint("task_1");
    manager.setCheckpointStore(checkpoints);
    manager.cancel("task_1" as never, { reason: "superseded" });
    expect(await rows("task_1")).toEqual(["task_1"]);
  });
});

// A failed run may have checkpointed itself (a budget stop), under its own run id.
describe("a failed replay's checkpoint goes back", () => {
  const restore = async () => {
    const cp = (await checkpoints.loadByTaskId("task_1"))!;
    await checkpoints.clear("task_1");
    return (dispatchedAt: number) => restoreFailedReplay(checkpoints, (kept) => checkpoints.save(kept), cp, dispatchedAt);
  };

  it("as the newer one the run saved, linked to the task and not left twice", async () => {
    await checkpoint("task_1", 1);
    const back = await restore();
    await checkpoints.save({
      taskId: "taskrun_replay", chatId: CHAT, timestamp: 2_000, stage: "budget_exceeded",
      lastUserMessage: "Build the invoice page", touchedFiles: ["src/invoice.ts"],
    });

    await back(1_000);

    expect(await checkpoints.loadByTaskId("taskrun_replay")).toBeNull();
    expect(await checkpoints.loadByTaskId("task_1")).toMatchObject({ stage: "budget_exceeded", touchedFiles: ["src/invoice.ts"] });
  });

  it("as it was, beside a checkpoint of other work", async () => {
    await checkpoint("task_1", 1);
    const back = await restore();
    await checkpoints.save({
      taskId: "taskrun_other", chatId: CHAT, timestamp: 2_000, stage: "budget_exceeded",
      lastUserMessage: "Add a CSV export", touchedFiles: [],
    });

    await back(1_000);

    expect(await checkpoints.loadByTaskId("taskrun_other")).not.toBeNull();
    expect(await checkpoints.loadByTaskId("task_1")).toMatchObject({ stage: "provider_failed" });
  });
});

// A report that the budget was raised carries no figure to set, only the wish to go on.
describe("a budget report with no figure resumes the checkpoint", () => {
  it("by the sentence alone, without touching the budget", async () => {
    task("task_blocked", TaskStatus.blocked);
    await checkpoint("task_blocked");
    await expect(handler.tryHandleImplicitRecovery(CHAT, "bütçeyi artırdım devam et")).resolves.toBe(true);
    expect(orchestrator.continueFromCheckpoint).toHaveBeenCalledTimes(1);
  });
});

describe("a row under replay is described as being replayed, whatever its status", () => {
  it.each([TaskStatus.blocked, TaskStatus.failed])("a %s one", async (status) => {
    task("task_held", status);
    await checkpoint("task_held");
    orchestrator.continueFromCheckpoint.mockResolvedValueOnce({ status: "resumed", carried: new Promise<boolean>(() => {}) } as never);
    await handler.handle(CHAT, "continue", []);
    await checkpoint("task_held"); // the replay's own rolling checkpoint
    said.length = 0;

    await handler.handle(CHAT, "retry", []);

    expect(orchestrator.continueFromCheckpoint).toHaveBeenCalledTimes(1);
    expect(said.join("\n")).toContain("being replayed");
    expect(said.join("\n")).not.toContain("/cancel");
  });
});
