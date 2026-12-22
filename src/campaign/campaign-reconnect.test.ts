/**
 * A web chat id belongs to the socket: after a restart or a long disconnect the
 * same person writes from a new one. Their gate, their cancel and their revive
 * must still find the campaign, and nobody else's message may take it.
 */
import { EventEmitter } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { IncomingMessage } from "../channels/channel-messages.interface.js";
import type { CommandHandler } from "../tasks/command-handler.js";
import { MessageRouter } from "../tasks/message-router.js";
import type { TaskManager } from "../tasks/task-manager.js";
import { createLogger } from "../utils/logger.js";
import { CampaignManager } from "./campaign-manager.js";
import type { CampaignPlanner } from "./campaign-planner.js";
import { CampaignStorage } from "./campaign-storage.js";

const said = (chatId: string, text: string, who = "profile-1", conversationId: string | undefined = who): IncomingMessage => ({
  channelType: "web",
  chatId,
  userId: who,
  conversationId,
  text,
  timestamp: new Date(),
});

describe("a campaign whose owner reconnected under a new chat id", () => {
  let dir: string;
  let storage: CampaignStorage;
  let manager: CampaignManager;
  let router: MessageRouter;
  let campaignId: string;
  const command = vi.fn(async (..._args: unknown[]) => undefined);

  beforeEach(() => {
    createLogger("error", join(tmpdir(), "strada-campaign-reconnect.log"));
    dir = mkdtempSync(join(tmpdir(), "campaign-reconnect-"));
    mkdirSync(join(dir, "docs"), { recursive: true });
    writeFileSync(join(dir, "docs", "Orchard_GDD.md"), "# Orchard GDD");
    storage = new CampaignStorage(join(dir, "campaigns.db"));
    const tasks = Object.assign(new EventEmitter(), {
      submit: () => ({ id: "task_1" }),
      findLatestLineageTask: () => null,
      isInLineage: () => false,
      listActiveTasks: () => [],
      cancel: () => {},
    }) as unknown as TaskManager;
    manager = new CampaignManager({
      storage,
      planner: { planMilestones: vi.fn() } as unknown as CampaignPlanner,
      taskManager: tasks,
      messenger: async () => {},
      projectRoot: dir,
    });
    router = new MessageRouter(tasks, { handle: command, tryHandleImplicitRecovery: async () => false } as unknown as CommandHandler, undefined, [], {
      burstWindowMs: 5,
      maxBurstMessages: 5,
    });
    router.setCampaignManager(manager);
    // Held at the approval gate, started from the first socket.
    campaignId = manager.startFromIdea({ chatId: "socket-1", channelType: "web", userId: "profile-1", conversationId: "profile-1" }, "an orchard game").id;
    const held = storage.get(campaignId)!;
    held.state = "awaiting-approval";
    storage.save(held);
    command.mockClear();
  });

  afterEach(async () => {
    router.dispose();
    await manager.dispose();
    storage.close();
    rmSync(dir, { recursive: true, force: true });
  });

  const stored = () => storage.get(campaignId)!;

  it.each(["route", "preRoute"] as const)("answers a cancel sent in words through %s", async (entry) => {
    await router[entry](said("socket-2", "campaign cancel"));

    expect(stored().state).toBe("cancelled");
    expect(stored().chatId).toBe("socket-2");
  });

  it.each(["route", "preRoute"] as const)("is this chat's campaign before a slash command runs through %s", async (entry) => {
    let found: string | undefined;
    command.mockImplementationOnce(async () => { found = storage.findAwaitingApproval("socket-2")?.id; return undefined; });

    await router[entry](said("socket-2", "/campaign cancel"));

    expect(command).toHaveBeenCalledOnce();
    expect(found).toBe(campaignId);
  });

  it("stays where it is for another person, or a message that names no conversation", async () => {
    await router.preRoute(said("socket-2", "campaign cancel", "profile-2"));
    await router.preRoute(said("socket-3", "campaign cancel", "profile-1", ""));

    expect(stored().chatId).toBe("socket-1");
    expect(stored().state).toBe("awaiting-approval");
  });
});
