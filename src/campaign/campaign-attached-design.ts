/**
 * Campaign Intake, step 1: the design a message ATTACHED, and whether its
 * caption asks to build from it. The text rules live in campaign-intake.ts,
 * which calls this first; the two modules use each other only inside functions.
 */

import type { IncomingMessage, Attachment } from "../channels/channel-messages.interface.js";
import { extractDocumentText } from "../agents/tools/document-text.js";
import {
  BUILD_INTENT_RE,
  documentWords,
  isNeverTheDesign,
  isSupportDocument,
  nameSaysDesign,
  proseOf,
  speaksOfTheGdd,
  turnedAway,
  wholeGameRequest,
  withoutMarkup,
  type CampaignIntent,
} from "./campaign-intake.js";
import { captionForm, SAYS_SOMETHING_ELSE_RE } from "./campaign-caption.js";
import { DELIVERY_STEPS_RE } from "./campaign-delivery-order.js";

/** An order to build "the game" is clear whatever the file that came with it is called. */
const NAMES_THE_GAME_RE = /(?<![\p{L}])(?:game|oyun\p{L}*)(?![\p{L}])/iu;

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

/** An attachment with bytes, and the text read from it when there is enough of it to be a design. */
interface Attached {
  name: string;
  gddText: string | undefined;
}

/** Words of a file name that are no name for it in a caption: "the GDD" and "the game" speak of the design itself. */
const GENERIC_NAME_WORDS = new Set(["the", "gdd", "game", "design", "doc", "document", "oyun", "tasarım"]);

/** A verb or preposition that drops the object right after it: "ignore the …", "not the attached …". */
const DROPS_NEXT_RE =
  /(?<![\p{L}])(?:ignore|disregard|skip|forget(?:\s+about)?|except|excluding|without|no|not|instead\s+of|rather\s+than|(?:do\s+not|don['’]?t)\s+(?:use|read|open|build|work|start))\s+(?:(?:everything|anything|all|what(?:ever)?\s+is)\s+(?:in|of|inside|from)\s+|from\s+)?(?:(?:the|that|this|my|our|these|those)\s+)?(?:(?:attached|other)\s+)?$/u;
/** …which keeps it when denied: "don't forget the …", "do not skip anything in the …". */
const DENIED_RE = /(?<![\p{L}])(?:do\s+not|don['’]?t|never)\s+$/u;
/** …which ends there: "ignore the quarry levels" speaks of the game, not of Quarry.txt. */
const ENDS_THE_OBJECT_RE = /^(?:\s+(?:file|document|doc|attachment))?\s*(?:$|[.,;:!?)—–]|(?:and|but|then)(?![\p{L}]))/u;
/** …and in Turkish the verb follows: "notları dikkate alma". */
const DROPS_PREVIOUS_RE = /^(?:['’]\p{L}+)?(?:\s+(?:dosya|belge|doküman)\p{L}*)?\s+(?:kullanma|dikkate\s+alma|yok\s*say|görmezden|hariç)/u;

/** Whether the words just before `at` drop what stands there. */
function droppedBefore(caption: string, at: number): boolean {
  const before = caption.slice(Math.max(0, at - 80), at);
  const drop = DROPS_NEXT_RE.exec(before);
  return drop !== null && !DENIED_RE.test(before.slice(0, drop.index));
}

/**
 * Whether what names the file itself is turned away: dropped by the words
 * right before it, or by what its own clause says after it ("… is outdated").
 * Every "not", "no" or "skip" earlier in the clause was read as said of the
 * file, so "Don't forget the attachment" lost the design it pointed at.
 */
function turnsTheFileAway(caption: string, at: number, end: number): boolean {
  // Only what follows is judged, and in a window: a message can name the file
  // thousands of times. "unutma" is "don't forget".
  const after = caption.slice(end, end + 256).replace(/unutma\p{L}*/gu, " ");
  return droppedBefore(caption, at) || DROPS_PREVIOUS_RE.test(after) || turnedAway(after, { at: 0, end: 0 });
}

/** Where `word` stands in `text` as a word of its own. */
function wordStarts(text: string, word: string): number[] {
  const starts: number[] = [];
  const joins = (char: string | undefined): boolean => char !== undefined && /[\p{L}\p{N}_]/u.test(char);
  for (let at = text.indexOf(word); at >= 0; at = text.indexOf(word, at + word.length)) {
    if (!joins(text[at - 1]) && !joins(text[at + word.length])) starts.push(at);
  }
  return starts;
}

/**
 * Whether the caption turns this attachment away, at any mention of it. What
 * names the file itself ("notes.txt", "the attached notes", "the attachment")
 * is read by turnsTheFileAway. A bare word of its name is as often the design's own content ("don't make the quarry levels too long"),
 * so only a verb that drops exactly that word turns the file away. A design is
 * turned away by its file name only.
 */
function turnedAwayByName(text: string, name: string): boolean {
  const caption = text.toLowerCase();
  const file = name.toLowerCase();
  const stem = file.replace(/\.[^.]+$/, "");
  const words = nameSaysDesign(name) ? [] : documentWords(name);
  const joined = /[_\s\d-]/u.test(stem);
  const itself = [file, ...(joined ? [stem] : []), "attachment", "attached file", ...words.map((word) => `attached ${word}`)];
  const bare = [...(joined ? [] : [stem]), ...words].filter((word) => word.length > 2 && !GENERIC_NAME_WORDS.has(word));
  return (
    itself.some((call) => wordStarts(caption, call).some((at) => turnsTheFileAway(caption, at, at + call.length))) ||
    bare.some((word) =>
      wordStarts(caption, word).some((at) => {
        const after = caption.slice(at + word.length, at + word.length + 40);
        return (droppedBefore(caption, at) && ENDS_THE_OBJECT_RE.test(after)) || DROPS_PREVIOUS_RE.test(after);
      }),
    )
  );
}

/**
 * The attachment that is the design, and the others that could be — chosen as
 * among named paths: one that sits beside a design (a style sheet, a
 * changelog, build instructions, a readme) only when nothing else is there,
 * a GDD before any other design name, a design name before any other. It is
 * `sure` only when exactly one could be it.
 */
function designAmongAttached<T extends Attached>(docs: readonly T[]): { design: T; sure: boolean; others: string[] } {
  const holding = docs.filter((doc) => !isNeverTheDesign(doc.name));
  const plain = holding.filter((doc) => !isSupportDocument(doc.name));
  const pool = plain.length > 0 ? plain : holding.length > 0 ? holding : docs;
  const gdds = pool.filter((doc) => speaksOfTheGdd(doc.name));
  const named = gdds.length > 0 ? gdds : pool.filter((doc) => nameSaysDesign(doc.name));
  const could = named.length > 0 ? named : pool;
  const design = could[0]!;
  return { design, sure: could.length === 1 && holding.length > 0, others: could.slice(1).map((doc) => doc.name) };
}

/**
 * What the attached documents mean for this message: a campaign intent,
 * `undefined` for an ordinary task about them, or `null` when none was read
 * and the text rules read the message.
 */
export function attachedDesignIntent(msg: IncomingMessage, text: string): CampaignIntent | undefined | null {
  const attached: Attached[] = [];
  for (const attachment of msg.attachments ?? []) {
    if (!attachment.data || turnedAwayByName(text, attachment.name)) continue;
    if (attachment.type !== "document" && attachment.type !== "file") continue;
    const extracted = isExtractableDocument(attachment) ? extractDocumentText(attachment.name, attachment.data) : undefined;
    attached.push({ name: attachment.name, gddText: extracted && extracted.trim().length >= 200 ? extracted : undefined });
  }
  const readable = attached.filter((doc): doc is Attached & { gddText: string } => doc.gddText !== undefined);
  if (readable.length === 0) return null;
  const { design, sure, others } = designAmongAttached(readable);
  const intent = captionIntent(design, text);
  if (!intent) return undefined;
  // A design that arrived and could not be read is not replaced by the document beside it.
  const unread = nameSaysDesign(design.name) ? undefined : attached.find((doc) => doc.gddText === undefined && nameSaysDesign(doc.name));
  if (unread) return unreadDocumentIn({ ...msg, attachments: msg.attachments?.filter((a) => a.name === unread.name) });
  return sure ? intent : { ...intent, confirm: true, ...(others.length > 0 ? { others } : {}) };
}

/** What the caption asks of the design it carried: a build, a confirmation, or (undefined) something else. */
function captionIntent(design: { name: string; gddText: string }, text: string): Extract<CampaignIntent, { kind: "gdd-attachment" }> | undefined {
  const prose = proseOf(withoutMarkup(text));
  // ONLY A CLEAR REQUEST BUILDS AT ONCE: a whole-game build, an order to
  // build the game, or, beside a document that is plainly the design, no
  // words of one's own — nothing, a label, or an order to build it. A GDD in the file's name was enough
  // before, so a question or a report with the design attached started the
  // build.
  // …AND ONLY A WHOLE-GAME BUILD IS ONE. An adverb or a causative is none:
  // "Add end-to-end tests" and "Make the game run faster" with a log
  // attached planned a build from the log.
  const request = wholeGameRequest(prose);
  const form = captionForm(text, design.name);
  const isDesign = nameSaysDesign(design.name) || speaksOfTheGdd(prose);
  const built: CampaignIntent = { kind: "gdd-attachment", gddText: design.gddText, sourceName: design.name };
  if (request === "firm" || (isDesign && form !== "other") || (form === "order" && NAMES_THE_GAME_RE.test(prose))) return built;
  // …AN ORDER THAT SAYS HOW FAR TO GO BUT NOT WHAT "THIS" IS, beside a file
  // that does not say it is the design, is confirmed: "Implement this" stays
  // the user's task.
  const ordersToTheEnd = form === "order" && BUILD_INTENT_RE.test(prose);
  // What the message says beyond the delivery steps of a build it asks for.
  const said = BUILD_INTENT_RE.test(prose) ? prose.replace(DELIVERY_STEPS_RE, " ") : prose;
  const asksForWork = WORK_ON_DOCUMENT_RE.test(said);
  // …ONE ASKED FOR TENTATIVELY, OR REPORTED, IS CONFIRMED AT THE GATE, and
  // so is a document sent with no words that does not say it is a design.
  if (ordersToTheEnd || (request === "tentative" && !asksForWork) || form === "empty") return { ...built, confirm: true };
  // …AND WHAT IS LEFT BESIDE A DESIGN IS UNCLEAR, SO IT IS ASKED ABOUT,
  // unless it is work on the document, a question, a report, a build turned
  // down ("Don't build it from this yet") or other work. Anything else beside
  // another file is the message about that file: the rules below would draft
  // its caption as an idea, or call it unreadable.
  return isDesign && !asksForWork && !SAYS_SOMETHING_ELSE_RE.test(said) ? { ...built, confirm: true } : undefined;
}

/** The first document the message carried bytes for, and why no design came out of it. */
export function unreadDocumentIn(msg: IncomingMessage): Extract<CampaignIntent, { kind: "gdd-unreadable" }> | undefined {
  for (const attachment of msg.attachments ?? []) {
    if ((attachment.type !== "document" && attachment.type !== "file") || !attachment.data) continue;
    // One the caption turned away is no design that went missing.
    if (turnedAwayByName(msg.text, attachment.name)) continue;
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
