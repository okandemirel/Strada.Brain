import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TaskManager } from "./task-manager.js";
import { TaskStorage } from "./task-storage.js";
import { TaskStatus } from "./types.js";
import { createLogger } from "../utils/logger.js";

createLogger("error", "/tmp/strada-cancel-blocked-test.log");

/**
 * Measured in a live campaign: the retirement sweep logged cancellations the
 * database never recorded, and the retired work kept coming back — because
 * every straggler was BLOCKED, and cancel() only accepted active tasks. A
 * blocked task is parked, not finished: a continuation is waiting to revive
 * it, and cancelling is how a deliberate stop is expressed.
 */
describe("cancelling a parked task", () => {
  function managerWith(status: TaskStatus) {
    const task = { id: "task_1", status, chatId: "c", channelType: "cli" };
    const updates: Array<{ id: string; status: string }> = [];
    const manager = Object.create(TaskManager.prototype) as TaskManager;
    (manager as unknown as { storage: unknown }).storage = {
      load: () => task,
      updateStatus: (id: string, s: string) => { updates.push({ id, status: s }); task.status = s as TaskStatus; },
      markCancelled: (id: string) => { updates.push({ id, status: TaskStatus.cancelled }); task.status = TaskStatus.cancelled; },
    };
    (manager as unknown as { abortControllers: Map<string, AbortController> }).abortControllers = new Map();
    (manager as unknown as { emit: unknown }).emit = vi.fn();
    return { manager, updates };
  }

  it("cancels a BLOCKED task so its continuations stop", () => {
    const { manager, updates } = managerWith(TaskStatus.blocked);
    expect(manager.cancel("task_1" as never)).toBe(true);
    expect(updates).toEqual([{ id: "task_1", status: TaskStatus.cancelled }]);
  });

  it("still refuses a task that already finished", () => {
    for (const status of [TaskStatus.completed, TaskStatus.failed, TaskStatus.cancelled]) {
      const { manager, updates } = managerWith(status);
      expect(manager.cancel("task_1" as never)).toBe(false);
      expect(updates).toHaveLength(0);
    }
  });
});

describe("a cancelled task stays cancelled", () => {
  let dir: string;
  let storage: TaskStorage;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "cancel-stays-"));
    storage = new TaskStorage(join(dir, "tasks.db"));
    storage.initialize();
  });
  afterEach(() => {
    storage.close();
    rmSync(dir, { recursive: true, force: true });
  });

  it.each([
    ["a block", (m: TaskManager) => m.block("task_c" as never, "Transient failure. Auto-retry 1/10 in ~30s.")],
    ["a notice", (m: TaskManager) => m.appendTaskNotice("task_c" as never, "MISSION STOPPED — needs you.")],
  ])("is not turned back into a blocked task by %s written afterwards", (_case, write) => {
    storage.save({
      id: "task_c" as never, chatId: "c", channelType: "cli", title: "t", status: TaskStatus.blocked,
      prompt: "p", progress: [], createdAt: 1, updatedAt: 1,
    });
    const manager = new TaskManager(storage, { resumeConversation: vi.fn() } as never);
    const announced = vi.fn();
    manager.on("task:blocked", announced);

    expect(manager.cancel("task_c" as never, { reason: "user" })).toBe(true);
    write(manager);

    expect(storage.load("task_c" as never)?.status).toBe(TaskStatus.cancelled);
    expect(announced).not.toHaveBeenCalled();
  });
});
