/**
 * Reviving a campaign restarts paid work, so the revive words are a command:
 * the whole message, never the start of a question or of a refusal.
 */

import { describe, it, expect } from "vitest";
import { CampaignManager } from "./campaign-manager.js";

/** A guest's revive is answered without starting anything: true means "read as the command". */
const manager = new CampaignManager({
  storage: { findLatestRevivable: () => ({ id: "c", chatId: "chat", userId: "owner", state: "failed" }) } as never,
  planner: {} as never,
  taskManager: {} as never,
  messenger: async () => undefined,
  projectRoot: "/proj",
  maxMilestoneAttempts: 2,
  milestoneTimeBoxMs: 1000,
});
const read = (text: string): Promise<boolean> => manager.tryHandleRevive("chat", text, "guest");

describe("the revive command", () => {
  it.each([
    "kampanya devam ediyor mu?",
    "kampanya devam etmesin",
    "kampanya devam etme",
    "kampanya devam et mi?",
    "campaign retry count?",
    "campaign continue or cancel, which is safer?",
    "resume campaign tomorrow, not now",
  ])("%s → not a command", async (text) => {
    expect(await read(text)).toBe(false);
  });

  it.each([
    "kampanya devam",
    "kampanya devam et",
    "kampanya devam et!",
    "kampanyayı devam ettir.",
    "kampanya devam etsin",
    "Kampanya devam edin, lütfen",
    "kampanya sürdür",
    "campaign resume",
    "Campaign retry.",
    "campaign continue please",
    "  resume campaign  ",
  ])("%s → the command", async (text) => {
    expect(await read(text)).toBe(true);
  });
});
