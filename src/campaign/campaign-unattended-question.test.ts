/**
 * A campaign sprint that stopped on a question has nobody to answer it: the
 * resubmitted attempt is told to decide for itself.
 */
import { EventEmitter } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { TaskManager } from "../tasks/task-manager.js";
import { CAMPAIGN_QUESTION_NOTICE, QUESTION_NOTICE } from "../tasks/pending-question.js";
import { TaskStatus, type Task } from "../tasks/types.js";
import { CampaignManager } from "./campaign-manager.js";
import type { CampaignPlanner } from "./campaign-planner.js";
import { CampaignStorage } from "./campaign-storage.js";

describe("a campaign sprint that asked a question", () => {
  const dirs: string[] = [];
  afterEach(() => {
    for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
  });

  /** The prompts submitted after the first sprint's task blocked with `result`. */
  async function promptsAfterBlocking(result: string): Promise<string[]> {
    const dir = mkdtempSync(join(tmpdir(), "campaign-question-"));
    dirs.push(dir);
    mkdirSync(join(dir, "docs"), { recursive: true });
    writeFileSync(join(dir, "docs", "Orchard_GDD.md"), "# Orchard GDD");
    const storage = new CampaignStorage(join(dir, "campaigns.db"));
    const prompts: string[] = [];
    const rows = new Map<string, Task>();
    const tasks = Object.assign(new EventEmitter(), {
      submit: (chatId: string, _channel: string, prompt: string) => {
        const id = `task_${prompts.push(prompt)}`;
        rows.set(id, { id, chatId, status: TaskStatus.executing, updatedAt: Date.now() } as unknown as Task);
        return rows.get(id)!;
      },
      getStatus: (id: string) => rows.get(id) ?? null,
      findLatestLineageTask: (id: string) => rows.get(id) ?? null,
      findLineageRootId: () => null,
      isInLineage: (root: string, id: string) => root === id,
      listTasks: () => [],
      cancel: () => {},
    });
    const manager = new CampaignManager({
      storage,
      planner: { planMilestones: vi.fn().mockResolvedValue({ milestones: [{ title: "A", prompt: "build" }] }) } as unknown as CampaignPlanner,
      taskManager: tasks as unknown as TaskManager,
      messenger: async () => {},
      projectRoot: dir,
      retryAdoptionGraceMs: 5,
    });
    manager.attachEvents();
    try {
      manager.startFromGdd({ chatId: "c", channelType: "web", userId: "u" }, "# GDD", "docs/Orchard_GDD.md");
      await vi.waitFor(() => expect(prompts).toHaveLength(1));
      rows.set("task_1", { ...rows.get("task_1")!, status: TaskStatus.blocked, result });
      tasks.emit("task:blocked", "task_1", result);
      await vi.waitFor(() => expect(prompts).toHaveLength(2));
      return prompts;
    } finally {
      await manager.dispose();
      storage.close();
    }
  }

  it.each([CAMPAIGN_QUESTION_NOTICE, QUESTION_NOTICE])("is told that nobody will answer (%s)", async (notice) => {
    const [first, second] = await promptsAfterBlocking(`Seeds or seasons?\n\n${notice}`);

    expect(first).not.toContain("UNATTENDED RUN");
    expect(second).toContain("UNATTENDED RUN");
  });

  it("an ordinary block is not (guard)", async () => {
    const [, second] = await promptsAfterBlocking("compile failed with 3 errors");

    expect(second).not.toContain("UNATTENDED RUN");
  });
});
