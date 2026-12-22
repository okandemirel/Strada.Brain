/**
 * A budget refusal is not the sprint's failure. The executor parks the refused
 * run and re-checks hourly; the campaign holds its sprint for that, charges
 * nothing however long the window stays shut, and does not count the wait
 * against the sprint's time box.
 */
import { EventEmitter } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BUDGET_WAIT_MARKER } from "../tasks/budget-wait.js";
import type { TaskManager } from "../tasks/task-manager.js";
import { TaskStatus, type Task } from "../tasks/types.js";
import { BUDGET_RECHECK_HORIZON_MS } from "./campaign-budget-wait.js";
import { CampaignManager } from "./campaign-manager.js";
import type { CampaignPlanner } from "./campaign-planner.js";
import { CampaignStorage } from "./campaign-storage.js";

const PARKED = `Mission parked on the budget window. ${BUDGET_WAIT_MARKER} Last blocker: the wallet`;
const HOUR = 60 * 60_000;

class Tasks extends EventEmitter {
  readonly rows = new Map<string, Task>();
  readonly submitted: string[] = [];
  private readonly children = new Map<string, string>();

  submit(chatId: string, _channelType: string, prompt: string, opts?: { parentId?: string }): Task {
    const id = `task_${this.rows.size + 1}`;
    const task = { id, chatId, prompt, status: TaskStatus.executing, createdAt: Date.now(), updatedAt: Date.now() } as unknown as Task;
    this.rows.set(id, task);
    this.submitted.push(id);
    if (opts?.parentId) this.children.set(opts.parentId, id);
    return task;
  }

  retryTask(id: string): Task {
    const parent = this.rows.get(id)!;
    return this.submit(parent.chatId, "web", parent.prompt, { parentId: id });
  }

  /** The executor's block: the row carries the text, the event repeats it. */
  park(id: string, at = Date.now()): void {
    this.rows.set(id, { ...this.rows.get(id)!, status: TaskStatus.blocked, result: PARKED, updatedAt: at });
    this.emit("task:blocked", id, PARKED);
  }

  getStatus(id: string): Task | null { return this.rows.get(id) ?? null; }
  findLatestLineageTask(id: string): Task | null {
    let tip = id;
    while (this.children.has(tip)) tip = this.children.get(tip)!;
    return this.getStatus(tip);
  }
  findLineageRootId(id: string): string | null {
    for (const [parent, child] of this.children) if (child === id) return this.findLineageRootId(parent) ?? parent;
    return null;
  }
  isInLineage(root: string, id: string): boolean {
    for (let at: string | undefined = root; at; at = this.children.get(at)) if (at === id) return true;
    return false;
  }
  listTasks(): Task[] { return []; }
  priorProgressSummary(): string { return ""; }
  cancel(): void {}
  resumeTask(): null { return null; }
}

describe("a campaign whose run the wallet stopped", () => {
  let dir: string;
  let storage: CampaignStorage;
  let tasks: Tasks;
  let manager: CampaignManager;
  const LADDER = { milestones: [{ title: "Sprint A", prompt: "build the orchards" }, { title: "Sprint B", prompt: "deliver" }] };

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    dir = mkdtempSync(join(tmpdir(), "campaign-budget-"));
    mkdirSync(join(dir, "project", "docs"), { recursive: true });
    writeFileSync(join(dir, "project", "docs", "Orchard_GDD.md"), "# Orchard GDD");
    storage = new CampaignStorage(join(dir, "campaigns.db"));
    tasks = new Tasks();
    manager = new CampaignManager({
      storage,
      planner: { planMilestones: vi.fn().mockResolvedValue(LADDER) } as unknown as CampaignPlanner,
      taskManager: tasks as unknown as TaskManager,
      messenger: async () => {},
      projectRoot: join(dir, "project"),
      retryAdoptionGraceMs: 10,
      milestoneTimeBoxMs: 2 * HOUR,
    });
    manager.attachEvents();
  });

  afterEach(async () => {
    await manager.dispose();
    storage.close();
    vi.useRealTimers();
    rmSync(dir, { recursive: true, force: true });
  });

  /** A campaign with its first sprint submitted. */
  async function building(): Promise<string> {
    const campaign = manager.startFromGdd({ chatId: "chat-1", channelType: "web", userId: "u1" }, "# GDD", "docs/Orchard_GDD.md");
    await vi.waitFor(() => expect(tasks.submitted).toHaveLength(1));
    return campaign.id;
  }

  const sprint = (id: string) => storage.get(id)!.milestones[0]!;

  it("holds the sprint, charging nothing, for as long as the executor keeps it parked", async () => {
    const id = await building();

    for (let hour = 0; hour < 12; hour++) {
      tasks.park("task_1");
      await vi.advanceTimersByTimeAsync(HOUR);
    }

    expect(tasks.submitted).toHaveLength(1);
    expect(sprint(id).attempts).toBe(1);
    expect(storage.get(id)!.state).toBe("executing");
  });

  it("submits the sprint again, uncharged, when the parked run's re-check is gone", async () => {
    const id = await building();

    tasks.park("task_1");
    await vi.advanceTimersByTimeAsync(BUDGET_RECHECK_HORIZON_MS + 2 * 60_000);

    await vi.waitFor(() => expect(tasks.submitted).toHaveLength(2));
    expect(sprint(id).attempts).toBe(1);
  });

  it("does not count the wait against the sprint's time box", async () => {
    const id = await building();
    for (let hour = 0; hour < 6; hour++) {
      tasks.park("task_1");
      await vi.advanceTimersByTimeAsync(HOUR);
    }
    // The window drained: the executor resumes the run under a new task.
    tasks.retryTask("task_1");
    await vi.advanceTimersByTimeAsync(HOUR);

    expect(sprint(id).taskId).toBe("task_2");
    expect(sprint(id).timeBoxEscalations ?? 0).toBe(0);
    expect(tasks.submitted).toHaveLength(2);
  });

  it("holds the GDD draft the same way, with no revision round spent", async () => {
    const campaign = manager.startFromIdea({ chatId: "chat-1", channelType: "web", userId: "u1" }, "an orchard game");
    await vi.waitFor(() => expect(tasks.submitted).toHaveLength(1));

    for (let hour = 0; hour < 4; hour++) {
      tasks.park("task_1");
      await vi.advanceTimersByTimeAsync(HOUR);
    }
    expect(tasks.submitted).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(BUDGET_RECHECK_HORIZON_MS);

    await vi.waitFor(() => expect(tasks.submitted).toHaveLength(2));
    expect(tasks.rows.get("task_2")!.prompt).toBe(tasks.rows.get("task_1")!.prompt);
    expect(storage.get(campaign.id)!.draftAttempts).toBe(0);
  });
});
