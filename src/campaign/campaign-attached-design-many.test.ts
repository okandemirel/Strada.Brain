/**
 * Several attachments: the design is chosen by what each one is and by what
 * the caption says about it, never by which came first.
 */

import { describe, it, expect } from "vitest";
import { detectCampaignIntent, type CampaignIntent } from "./campaign-intake.js";
import type { IncomingMessage } from "../channels/channel-messages.interface.js";

const TEXT = "One storm each night, one ship to guide home. ".repeat(10);
/** A document whose text the extractor cannot read. */
const SCANNED = Buffer.from("%PDF-1.4\n%%EOF\n", "latin1");

function shared(text: string, ...names: Array<string | [string, Buffer]>): CampaignIntent | undefined {
  return detectCampaignIntent({
    chatId: "c",
    channelType: "cli",
    userId: "u1",
    text,
    timestamp: new Date(),
    attachments: names.map((entry) =>
      typeof entry === "string" ? { type: "document", name: entry, data: Buffer.from(TEXT) } : { type: "document", name: entry[0], data: entry[1] },
    ),
  } as IncomingMessage);
}

const atOnce = (name: string): unknown => ({ kind: "gdd-attachment", gddText: TEXT, sourceName: name });
const atTheGate = (name: string, ...others: string[]): unknown => ({
  ...(atOnce(name) as object),
  confirm: true,
  ...(others.length > 0 ? { others } : {}),
});

describe("the design among several attachments", () => {
  it.each([
    ["Build the game from this", ["art-style.txt", "Lantern_GDD.txt"]],
    ["Build the game from this", ["Lantern_GDD.txt", "art-style.txt"]],
    ["", ["notes.txt", "Lantern_GDD.txt"]],
    ["Build the game, ignore the attached notes", ["notes.txt", "Lantern_GDD.txt"]],
    ["notes.txt'yi dikkate alma, oyunu yap", ["notes.txt", "Lantern_GDD.txt"]],
  ])("%s (%j) → the design, at once", (text, names) => {
    expect(shared(text, ...names)).toEqual(atOnce("Lantern_GDD.txt"));
  });

  it.each([
    ["Ignore the attached notes and build the game in the GDD", "notes.txt"],
    ["Skip notes.txt and build the game in the GDD", "notes.txt"],
    ["notes.txt'yi kullanma, GDD'deki oyunu yap", "notes.txt"],
    ["Ignore the attachment and build the game in the GDD", "notes.txt"],
  ])("%s → the repository's design, not the document turned away", (text, name) => {
    expect(shared(text, name)).toEqual({ kind: "gdd-from-docs" });
  });

  it("asks when more than one could be the design, and names the others", () => {
    expect(shared("Build the game from this", "Lantern_GDD.txt", "Harbour_GDD.txt")).toEqual(atTheGate("Lantern_GDD.txt", "Harbour_GDD.txt"));
    expect(shared("Build the game from this", "meeting.txt", "agenda.txt")).toEqual(atTheGate("meeting.txt", "agenda.txt"));
  });

  it("asks when the only document is one that sits beside a design", () => {
    expect(shared("Build the game from this", "art-style.txt")).toEqual(atTheGate("art-style.txt"));
    expect(shared("", "CHANGELOG.md")).toEqual(atTheGate("CHANGELOG.md"));
  });

  it("does not build from a style sheet when the design beside it could not be read", () => {
    expect(shared("Build the game from this", ["Lantern_GDD.pdf", SCANNED], "art-style.txt")).toMatchObject({
      kind: "gdd-unreadable",
      sourceName: "Lantern_GDD.pdf",
    });
  });

  it("a word of the design's own name does not turn it away", () => {
    expect(shared("Build the game from this, no lantern puzzles", "Lantern_GDD.txt")).toEqual(atOnce("Lantern_GDD.txt"));
  });

  it.each([
    "Build the game in this GDD. Don't make the quarry levels too long.",
    "Build the game from this, ignore the quarry levels for now",
    "Build the game from this, no quarry timers please",
  ])("%s → a word of the file's name in the design talk does not drop the file", (text) => {
    expect(shared(text, "Quarry.txt")).toEqual(atOnce("Quarry.txt"));
  });

  it("a file turned away at its second mention is still turned away", () => {
    expect(shared("The notes are attached for context. Ignore the notes and build the game in the GDD.", "notes.txt")).toEqual({ kind: "gdd-from-docs" });
  });

  it("a question about them is still no build", () => {
    expect(shared("What is in these?", "art-style.txt", "Lantern_GDD.txt")).toBeUndefined();
  });
});

describe("a caption that says not to skip or forget the attachment keeps it", () => {
  it.each([
    "Don't forget the attachment and build the game",
    "Don't skip anything in the attachment, build the game",
    "Do not ignore the attached file, build the game",
    "Build the game, skip nothing in the attachment",
    "Don't forget Lantern_GDD.txt and build the game",
    "Lantern_GDD.txt dosyasını unutma, oyunu yap",
  ])("%s", (text) => {
    expect(shared(text, "Lantern_GDD.txt")).toEqual(atOnce("Lantern_GDD.txt"));
  });

  it.each([
    "Without more questions build the game from the attachment",
    "No need to ask anything build the game in the attachment",
  ])("%s → the attachment is the design", (text) => {
    expect(shared(text, "Lantern_GDD.txt")).toMatchObject({ kind: "gdd-attachment", sourceName: "Lantern_GDD.txt" });
  });

  it.each([
    "Build the game without the attachment, use the GDD in docs",
    "Build the game in the GDD, not the attachment",
    "Use the GDD in docs instead of the attachment and build the game",
    "Ignore everything in the attachment and build the game in the GDD",
    "Forget about the attachment and build the game in the GDD",
    "The attachment is outdated, build the game in the GDD",
    "Build the game in the GDD, not from the attachment",
    "Don't use anything from the attachment, build the game in the GDD",
    "Do not build from the attached file, build the game in the GDD",
  ])("%s → still turned away", (text) => {
    expect(shared(text, "notes.txt")).not.toMatchObject({ kind: "gdd-attachment" });
  });
});
