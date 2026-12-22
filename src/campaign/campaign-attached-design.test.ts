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

describe("an order to build and deliver is a clear request", () => {
  it.each([
    "Bu oyunu baştan sona geliştirip test edip build edip cihaza kur",
    "Develop this end to end, test it and install it on my phone",
    "Ekteki GDD'yi baştan sona geliştir",
    "GDD'yi baştan sona geliştir",
    "Oyunu baştan sona geliştirip cihaza kur",
    "Bunu baştan sona yap, test et ve telefonuma kur",
    "Develop it from scratch and ship it to my phone",
    "Build the whole thing from scratch",
    "Please implement the attached design document end to end",
    "Baştan sona yap",
    "Build it, test it and put it on my phone",
    "Develop this end to end, test it, fix any bugs and install it on my phone",
    "Here is the GDD, build it",
    "Here's our GDD. Please develop the whole game.",
    "I want this game built",
    "İşte GDD, bunu yap",
  ])("%s", (text) => {
    expect(shared(text, GDD)).toEqual(atOnce(GDD));
  });

  it.each([
    "Here is the GDD, build it",
    "Here's our GDD. Please develop the whole game.",
    "Bu oyunu baştan sona geliştirip test edip build edip cihaza kur",
    "I want this game built",
  ])("%s, under any file name", (text) => {
    expect(shared(text, "Harbor_Light.txt")).toEqual(atOnce("Harbor_Light.txt"));
  });
});

describe("an order that is not plainly about the design is confirmed", () => {
  it.each(["Develop this end to end, test it and install it on my phone", "Bunu baştan sona yap, test et ve telefonuma kur"])("%s (a file that does not say it is a design)", (text) => {
    expect(shared(text, "Harbor_Light.txt")).toEqual(atTheGate("Harbor_Light.txt"));
  });

  it.each([
    "Develop this end to end, make it feel great, test it and install it on my phone",
    "Ekteki tasarımdan baştan sona harika bir şey çıkar, test edip cihaza kur",
  ])("%s (more than the order)", (text) => {
    expect(shared(text, GDD)).toEqual(atTheGate(GDD));
  });

  it.each([
    "Add end-to-end tests for the inventory screen",
    "Rewrite the save system from scratch",
    "Did you build it",
    "Build this?",
    "Don't build it end to end yet",
  ])("%s → still no campaign", (text) => {
    expect(shared(text, GDD)).toBeUndefined();
  });

  it.each([
    ["Implement this", "feature.txt"],
    ["Oyunu test edip cihaza kur", "profile.txt"],
  ])("%s (%s) is no order to build the game, and stays a task", (text, name) => {
    expect(shared(text, name)).toBeUndefined();
  });
});

describe("finishing or elaborating the document is not plainly building it", () => {
  it.each([
    "Finish the GDD",
    "Complete this document",
    "Create the design document",
    "Develop the GDD",
    "GDD'yi tamamla",
    "GDD'yi geliştir",
    "Dokümanı bitir",
    "Tasarımı yap",
  ])("%s → asked about, never started", (text) => {
    expect(shared(text, GDD)).toEqual(atTheGate(GDD));
  });
});

describe("an order introduced by a word about the attachment is still an order", () => {
  it.each([
    "I've attached the GDD. Build the whole game and deploy it to my phone.",
    "Ekte GDD var, oyunu geliştirip telefonuma yükler misin",
    "Develop this GDD into a finished game and install it on my device",
    "Can you turn this GDD into a playable build on my phone?",
  ])("%s", (text) => {
    expect(shared(text, GDD)).toEqual(atOnce(GDD));
  });
});
