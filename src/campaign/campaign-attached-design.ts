/**
 * Campaign Intake, step 1: the design a message ATTACHED, and whether its
 * caption asks to build from it. The text rules live in campaign-intake.ts,
 * which calls this first; the two modules use each other only inside functions.
 */

import type { IncomingMessage, Attachment } from "../channels/channel-messages.interface.js";
import { extractDocumentText } from "../agents/tools/document-text.js";
import { BUILD_INTENT_RE, nameSaysDesign, proseOf, speaksOfTheGdd, wholeGameRequest, withoutMarkup, type CampaignIntent } from "./campaign-intake.js";
import { captionForm, SAYS_SOMETHING_ELSE_RE } from "./campaign-caption.js";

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
      const asksForWork = WORK_ON_DOCUMENT_RE.test(text);
      const prose = proseOf(withoutMarkup(text));
      // ONLY A CLEAR REQUEST BUILDS AT ONCE: a whole-game build, or, beside a
      // document that is plainly the design, no words of one's own — nothing,
      // a label, or "build it". A GDD in the file's name was enough before, so
      // a question or a report with the design attached started the build.
      // …AND ONLY A WHOLE-GAME BUILD IS ONE. An adverb or a causative is none:
      // "Add end-to-end tests" and "Make the game run faster" with a log
      // attached planned a build from the log.
      const request = wholeGameRequest(prose);
      const form = captionForm(text, attachment.name);
      const isDesign = nameSaysDesign(attachment.name) || speaksOfTheGdd(prose);
      const built: CampaignIntent = { kind: "gdd-attachment", gddText: extractedText, sourceName: attachment.name };
      if (request === "firm" || (isDesign && form !== "other")) return built;
      // …ONE ASKED FOR TENTATIVELY, OR REPORTED, IS CONFIRMED AT THE GATE, and
      // so is a document sent with no words that does not say it is a design.
      if ((request === "tentative" && !asksForWork) || form === "empty") return { ...built, confirm: true };
      // The message is about the document it carried, which was read: the
      // rules below would draft its caption as an idea, or call it unreadable.
      // A build turned down or asked about ("Don't build it from this yet") is
      // one of these.
      if (asksForWork || BUILD_INTENT_RE.test(prose)) return undefined;
      // …AND WHAT IS LEFT BESIDE A DESIGN IS UNCLEAR, SO IT IS ASKED ABOUT,
      // unless it is a question, a report or other work.
      if (isDesign) return SAYS_SOMETHING_ELSE_RE.test(prose) ? undefined : { ...built, confirm: true };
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
