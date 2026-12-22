/**
 * What starts paid work: an adverb ("from scratch", "end-to-end") or a
 * causative ("make the game faster") is no request for a game.
 */

import { describe, it, expect } from "vitest";
import { detectCampaignIntent } from "./campaign-intake.js";
import type { IncomingMessage } from "../channels/channel-messages.interface.js";

const OUTPUT = "frame 0142 update 31.2 ms render 12.8 ms gc 4.1 ms\n".repeat(8);

function msg(text: string, attached?: string): IncomingMessage {
  return {
    chatId: "c",
    channelType: "cli",
    userId: "u1",
    text,
    timestamp: new Date(),
    ...(attached ? { attachments: [{ type: "document", name: attached, data: Buffer.from(OUTPUT) }] } : {}),
  } as IncomingMessage;
}

describe("a performance or test request with a log attached is an ordinary task", () => {
  it.each([
    ["Make the game run faster on low end phones, profiler output attached", "profile.txt"],
    ["Add end-to-end tests for this, the current output is attached", "output.txt"],
  ])("%s (%s)", (text, name) => {
    expect(detectCampaignIntent(msg(text, name))).toBeUndefined();
  });
});

describe("a feature, refactor or performance request is no new game idea", () => {
  it.each([
    "Rewrite the auth module from scratch, the current one leaks sockets under load",
    "Add end-to-end tests for the inventory screen and run them on the CI runners",
    "Ayarlar ekranını sıfırdan tasarla, şimdiki hali küçük telefonlarda taşıyor",
    "Can you make the game faster on older phones? It stutters a lot right now",
    "Develop the game further, the combat still feels sluggish on phones",
    "I rebuilt the database from scratch yesterday and now the login page is blank",
    "Oyuna sıfırdan bir ayarlar ekranı ekle, eskisi küçük telefonlarda taşıyor",
  ])("%s", (text) => {
    expect(detectCampaignIntent(msg(text))).toBeUndefined();
    // …and an unrelated attachment does not turn it into an unreadable design.
    expect(detectCampaignIntent(msg(text, "output.log"))).toBeUndefined();
  });
});

describe("a game the message describes is still drafted", () => {
  it.each([
    "Build this game from scratch: a town of bakeries where every loaf sold buys another oven",
    "Make a game like a lighthouse keeper's ledger, one storm each night and one ship to guide",
    "From scratch, a small game where a beekeeper moves her hives as the seasons turn",
    "Sıfırdan bir bahçe oyunu istiyorum: her mevsim yeni bir tarh açılıyor",
    "Bir oyun yap: köyün hekimi her gece gelen hastaları iyileştiriyor ve ilaç satıyor",
    "Oyun yap: köyün hekimi her gece gelen hastaları iyileştiriyor ve ilaç satıyor",
    "Şu oyunu yap: bir tamirci bozuk robotları onarıyor ve her gece yeni bir atölye açıyor",
  ])("%s", (text) => {
    expect(detectCampaignIntent(msg(text))).toEqual({ kind: "idea", ideaText: text });
  });
});
