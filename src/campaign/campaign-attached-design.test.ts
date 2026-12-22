/**
 * An attached document starts paid work only on a clear request to build: a
 * question or a report is the user's own task, and what is unclear waits at
 * the confirmation gate.
 */

import { describe, it, expect } from "vitest";
import { detectCampaignIntent, type CampaignIntent } from "./campaign-intake.js";
import type { IncomingMessage } from "../channels/channel-messages.interface.js";
import { FILE_ATTACHMENT_PLACEHOLDERS } from "../common/attachment-placeholders.js";

const DOCUMENT = `# Lighthouse Ledger\n\n${"One storm each night, one ship to guide home. ".repeat(10)}`;
const GDD = "Lantern_GDD.pdf";

/** A one-page literal-string PDF, or plain text, holding DOCUMENT's words. */
function bytes(name: string): Buffer {
  if (!name.endsWith(".pdf")) return Buffer.from(DOCUMENT);
  return Buffer.from(`%PDF-1.4\n4 0 obj\n<< /Length 9 >>\nstream\nBT (${DOCUMENT.replace(/\n/g, " ")}) Tj ET\nendstream\nendobj\n%%EOF\n`, "latin1");
}

function shared(text: string, name: string): CampaignIntent | undefined {
  return detectCampaignIntent({
    chatId: "c",
    channelType: "cli",
    userId: "u1",
    text,
    timestamp: new Date(),
    attachments: [{ type: "document", name, data: bytes(name) }],
  } as IncomingMessage);
}

const atOnce = (name: string): unknown => ({ kind: "gdd-attachment", gddText: expect.any(String), sourceName: name });
const atTheGate = (name: string): unknown => ({ ...(atOnce(name) as object), confirm: true });

describe("a question, a report or a 'not yet' beside a design is no build", () => {
  it.each([
    ["What is the win condition again?", GDD],
    ["What do you think of this?", GDD],
    ["How long would this take to build?", GDD],
    ["Here is the GDD for reference. Don't start anything yet.", GDD],
    ["Bunu nasıl buldun, sence eksik bir şey var mı?", GDD],
    ["Şimdilik başlama, sadece sakla", GDD],
    ["The menu from our GDD is broken on tablets, screenshot notes attached", "notes.txt"],
    ["Add a pause button to the harbour screen", GDD],
  ])("%s (%s)", (text, name) => {
    expect(shared(text, name)).toBeUndefined();
  });
});

describe("what does not plainly ask to build is confirmed first", () => {
  it.each([
    ["This is the game we want to make next", GDD],
    ["Yeni projemiz bu", GDD],
    ["", "profile.txt"],
    ...FILE_ATTACHMENT_PLACEHOLDERS.map((placeholder): [string, string] => [placeholder, "profile.txt"]),
  ])("%s (%s)", (text, name) => {
    expect(shared(text, name)).toEqual(atTheGate(name));
  });
});

describe("a clear request still starts at once", () => {
  it.each([
    ["", GDD],
    ...FILE_ATTACHMENT_PLACEHOLDERS.map((placeholder): [string, string] => [placeholder, GDD]),
    ["Here is the GDD", GDD],
    ["Here's our game design document, thanks!", GDD],
    ["İşte oyunun tasarım dokümanı", GDD],
    ["bak", GDD],
    ["işte gdd", "notes.txt"],
    ["Lantern_GDD.pdf", GDD],
    ["Here is the design", "design.md"],
    ["Build it", GDD],
    ["Please implement this", GDD],
    ["Can you build this from scratch?", GDD],
    ["Do it end to end", GDD],
    ["Bunu baştan sona yap", GDD],
    ["Build the game from this", GDD],
    ["Build the game from this", "notes.txt"],
  ])("%s (%s)", (text, name) => {
    expect(shared(text, name)).toEqual(atOnce(name));
  });
});
