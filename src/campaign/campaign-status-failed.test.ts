/**
 * A campaign that stopped short is still the one the status, rows and waive
 * commands speak of — read from real storage, whose terminal list once left
 * `failed` out.
 */

import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { CampaignManager } from "./campaign-manager.js";
import { CampaignStorage } from "./campaign-storage.js";
import type { Campaign } from "./types.js";

let dir: string;
let storage: CampaignStorage;
const told: string[] = [];

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "campaign-status-"));
  storage = new CampaignStorage(join(dir, "campaigns.db"));
  told.length = 0;
});

afterEach(() => {
  storage.close();
  rmSync(dir, { recursive: true, force: true });
});

function save(id: string, state: Campaign["state"], updatedAt: number, projectRoot = dir): void {
  storage.save({
    id,
    chatId: "chat",
    channelType: "web",
    userId: "u",
    projectRoot,
    state,
    draftAttempts: 0,
    currentMilestone: 0,
    createdAt: 1,
    updatedAt,
    milestones: [{ id: "m1", title: "Harbour", prompt: "p", status: "failed", attempts: 2 }],
  });
}

function manager(): CampaignManager {
  return new CampaignManager({
    storage,
    planner: {} as never,
    taskManager: { getStatus: () => null, listTasks: () => [] } as never,
    messenger: async (_chat: string, text: string) => {
      told.push(text);
    },
    projectRoot: dir,
    maxMilestoneAttempts: 2,
    milestoneTimeBoxMs: 1000,
  });
}

describe("a failed campaign", () => {
  it("is the one described, over an older delivered one", () => {
    save("delivered", "done", 100);
    save("stopped", "failed", 200);
    expect(manager().describeStatus("chat")?.id).toBe("stopped");
  });

  it("is found when it is the only one, past many campaigns of other projects", () => {
    save("stopped", "failed", 1);
    for (let i = 0; i < 60; i++) save(`elsewhere-${i}`, "done", Date.now() + 1000 + i, join(dir, "other"));
    expect(manager().findForStatus("chat")?.id).toBe("stopped");
  });

  it("is the one a waiver is aimed at", async () => {
    save("stopped", "failed", 200);
    await manager().waiveByCommand("chat", "u", "G-04", "cut from this release");
    expect(told.join("\n")).toContain("`stopped` has no requirement ledger yet");
  });

  it("stays out of the list the boot sweep reads", () => {
    save("stopped", "failed", 200);
    expect(storage.listRecentTerminal(50)).toEqual([]);
  });
});
