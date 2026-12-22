/**
 * Campaign Intake, step 1: the design a message ATTACHED, and whether its
 * caption asks to build from it. The text rules live in campaign-intake.ts,
 * which calls this first; the two modules use each other only inside functions.
 */

import type { IncomingMessage, Attachment } from "../channels/channel-messages.interface.js";
import { extractDocumentText } from "../agents/tools/document-text.js";
import { BUILD_INTENT_RE, buildRequest, proseOf, refersToGdd, wholeGameRequest, withoutMarkup, type CampaignIntent } from "./campaign-intake.js";

/**
 * A caption asking for work on the document itself — fix, proofread,
 * summarize, translate, review, update; düzelt, özetle, çevir, incele,
 * güncelle — not for the game it describes. Turkish verbs take suffixes
 * ("düzeltir misin"), so only their start is bounded.
 */
const WORK_ON_DOCUMENT_RE = new RegExp(
  String.raw`(?<![\p{L}])(?:fix|correct|proofread|typos?|review|summari[sz]e|summary|translate|update|edit|check|read|reword|rewrite|shorten|comment\s+on|feedback)(?![\p{L}])` +
    String.raw`|(?<![\p{L}])(?:düzelt|güncelle|özet|çevir|[iİ]ncele|kontrol\s+e|gözden\s+geçir|kısalt|düzenle|yazım\s+hata|yeniden\s+yaz|oku(?:r|yun(?:uz)?|yabilir|yup)?(?![\p{L}]))`,
  "iu",
);

function isExtractableDocument(attachment: Attachment): boolean {
  if (attachment.type !== "document" && attachment.type !== "file") return false;
  return /\.(docx|odt|rtf|pdf|md|markdown|txt)$/i.test(attachment.name);
}

/**
 * What the attached document means for this message: a campaign intent,
 * `undefined` for an ordinary task about it, or `null` when no attachment
 * settles it and the text rules read the message.
 */
export function attachedDesignIntent(msg: IncomingMessage, text: string): CampaignIntent | undefined | null {
  for (const attachment of msg.attachments ?? []) {
    if (!isExtractableDocument(attachment) || !attachment.data) continue;
    const extractedText = extractDocumentText(attachment.name, attachment.data);
    if (extractedText && extractedText.trim().length >= 200) {
      // A document with real prose + (build intent OR a GDD-shaped name or no text at all).
      // …UNLESS THE CAPTION ASKS FOR WORK ON THE DOCUMENT: "fix the typo in
      // this" with Foo_GDD.md attached was an immediate build of the game.
      const asksForWork = WORK_ON_DOCUMENT_RE.test(text);
      const prose = proseOf(withoutMarkup(text));
      // …AND AN ADVERB BESIDE THAT WORK IS NO BUILD: "Read it end to end",
      // "Rewrite this from scratch" and "bunu baştan sona oku" built the game
      // from the document they asked to have read or rewritten.
      const whole = wholeGameRequest(prose);
      const request = whole === "firm" || asksForWork ? whole : buildRequest(prose);
      const buildsGame = request === "firm";
      // …NOR IS A BUILD THE CAPTION TURNS DOWN OR ASKS ABOUT: "Don't build the
      // game from this yet" built it, through the GDD in the file's name.
      const declined = !buildsGame && BUILD_INTENT_RE.test(prose);
      if (!text || buildsGame || (!asksForWork && !declined && (refersToGdd(attachment.name) || refersToGdd(text)))) {
        return { kind: "gdd-attachment", gddText: extractedText, sourceName: attachment.name };
      }
      // …AND ONE ASKED FOR TENTATIVELY, OR REPORTED, IS CONFIRMED AT THE GATE:
      // "Can we build the game from this?" started nothing, and "When I build
      // the game from this GDD, Unity crashes" nothing either.
      if (request === "tentative" && !asksForWork) {
        return { kind: "gdd-attachment", gddText: extractedText, sourceName: attachment.name, confirm: true };
      }
      // The message is about the document it carried, which was read: the
      // rules below would draft its caption as an idea, or call it unreadable.
      if (asksForWork || declined) return undefined;
    }
  }
  return null;
}

/** The first document the message carried bytes for, and why no design came out of it. */
export function unreadDocumentIn(msg: IncomingMessage): Extract<CampaignIntent, { kind: "gdd-unreadable" }> | undefined {
  for (const attachment of msg.attachments ?? []) {
    if ((attachment.type !== "document" && attachment.type !== "file") || !attachment.data) continue;
    if (!isExtractableDocument(attachment)) {
      return { kind: "gdd-unreadable", sourceName: attachment.name, reason: "it is not a format a design is read from (PDF, TXT, Markdown, Word, ODT or RTF)" };
    }
    const readable = extractDocumentText(attachment.name, attachment.data)?.trim().length ?? 0;
    return {
      kind: "gdd-unreadable",
      sourceName: attachment.name,
      reason: readable === 0 ? "no text could be read from it" : `only ${readable} characters of text could be read from it`,
    };
  }
  return undefined;
}
