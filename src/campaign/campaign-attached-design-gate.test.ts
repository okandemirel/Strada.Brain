/**
 * A document held at the gate with no caption is still unapproved: the row
 * must say so, or a resume would plan and build it.
 */

import { describe, it, expect, beforeEach, afterEach } from "vitest";
import { mkdtempSync, rmSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { CampaignManager } from "./campaign-manager.js";
import { CampaignStorage } from "./campaign-storage.js";
import type { IncomingMessage } from "../channels/channel-messages.interface.js";

let dir: string;
let storage: CampaignStorage;
let manager: CampaignManager;
const submitted: string[] = [];
const told: string[] = [];

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), "campaign-gate-"));
  mkdirSync(join(dir, "docs"));
  storage = new CampaignStorage(join(dir, "campaigns.db"));
  submitted.length = 0;
  told.length = 0;
  manager = new CampaignManager({
    storage,
    planner: {} as never,
    taskManager: {
      on: () => undefined,
      off: () => undefined,
      submit: (_chat: string, _channel: string, prompt: string) => {
        submitted.push(prompt);
        return { id: "task_1" };
      },
      getStatus: () => null,
      listTasks: () => [],
    } as never,
    messenger: async (_chat: string, text: string) => {
      told.push(text);
    },
    projectRoot: dir,
    maxMilestoneAttempts: 2,
    milestoneTimeBoxMs: 1000,
  });
});

afterEach(async () => {
  await manager.dispose();
  storage.close();
  rmSync(dir, { recursive: true, force: true });
});

describe("a document shared with no words, held for confirmation", () => {
  it("is held as an unapproved request, and reviving it comes back to the gate", async () => {
    const message = {
      chatId: "c",
      channelType: "cli",
      userId: "u1",
      text: "",
      timestamp: new Date(),
      attachments: [{ type: "document", name: "profile.txt", data: Buffer.from("frame 31.2 ms render 12.8 ms\n".repeat(20)) }],
    } as IncomingMessage;

    expect(await manager.tryHandleIncoming(message)).toBe(true);
    const held = storage.findAwaitingApproval("c")!;
    expect(held.gddToConfirm).toBe(true);
    // The manager reads this field to tell an unapproved request from an approved design.
    expect(held.ideaText).toBeTruthy();
    expect(submitted).toEqual([]);

    expect(await manager.tryHandleCancel("c", "kampanya iptal")).toBe(true);
    expect(await manager.tryHandleRevive("c", "kampanya devam")).toBe(true);
    expect(storage.findAwaitingApproval("c")?.id).toBe(held.id);
    expect(submitted).toEqual([]);
  });
});

describe("two documents that could each be the design", () => {
  it("are held at the gate, and the gate names the other one", async () => {
    const text = "One storm each night, one ship to guide home. ".repeat(10);
    const message = {
      chatId: "c",
      channelType: "cli",
      userId: "u1",
      text: "Build the game from this",
      timestamp: new Date(),
      attachments: ["Lantern_GDD.txt", "Harbour_GDD.txt"].map((name) => ({ type: "document", name, data: Buffer.from(text) })),
    } as IncomingMessage;

    expect(await manager.tryHandleIncoming(message)).toBe(true);
    expect(storage.findAwaitingApproval("c")?.gddToConfirm).toBe(true);
    expect(told.join("\n")).toContain("You also attached `Harbour_GDD.txt`");
    expect(submitted).toEqual([]);
  });
});

describe("a document held at the gate, over a file of the same name", () => {
  const OWN = "MY OWN NOTES";
  const SENT = "The keeper trims the lamp before the tide turns. ".repeat(10);
  const share = (): IncomingMessage =>
    ({
      chatId: "c",
      channelType: "cli",
      userId: "u1",
      text: "(file attachment)",
      timestamp: new Date(),
      attachments: [{ type: "document", name: "notes.txt", data: Buffer.from(SENT) }],
    }) as IncomingMessage;
  const read = (relPath: string): string => readFileSync(join(dir, relPath), "utf8");

  it("overwrites nothing before or after the answer, and approves the document sent", async () => {
    writeFileSync(join(dir, "docs", "notes.md"), OWN);

    expect(await manager.tryHandleIncoming(share())).toBe(true);
    const held = storage.findAwaitingApproval("c")!;
    expect(read("docs/notes.md")).toBe(OWN);
    expect(held.gddPath).toBe("docs/notes-2.md");
    expect(read("docs/notes-2.md")).toBe(SENT);
    expect(told.join("\n")).toContain("`docs/notes-2.md`");

    expect(await manager.tryHandleCancel("c", "kampanya iptal")).toBe(true);
    expect(read("docs/notes.md")).toBe(OWN);

    // Sent again, the same document takes no further name.
    expect(await manager.tryHandleIncoming(share())).toBe(true);
    const again = storage.findAwaitingApproval("c")!;
    expect(again.gddPath).toBe("docs/notes-2.md");
    expect(readdirSync(join(dir, "docs")).sort()).toEqual(["notes-2.md", "notes.md"]);

    expect(await manager.tryHandleApproval("c", "evet")).toBe(true);
    expect(storage.get(again.id)?.gddText).toBe(SENT);
    expect(read("docs/notes.md")).toBe(OWN);
  });
});
