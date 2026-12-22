/**
 * Campaign Intake: what a caption says beside an attached document, apart from
 * the build requests campaign-intake.ts reads. A file name is no request to
 * build: it made "What is the win condition again?" with a design attached a
 * multi-day build.
 */

import { FILE_ATTACHMENT_PLACEHOLDERS } from "../common/attachment-placeholders.js";

/** Words a caption that only labels its document is made of ("here is the GDD", "işte tasarım dokümanı"). */
const LABEL_WORDS = new Set(
  (
    "here s is it this the our my a attached attachment file doc document gdd game design for you please pls thanks thank hi hey hello see " +
    "işte ekte ektedir ek bu şu bizim benim dosya dosyası dosyam belge belgesi doküman dokümanı dokümanımız oyun oyunun oyunumuzun tasarım tasarımı bak al buyur buyurun selam merhaba lütfen teşekkürler si"
  ).split(" "),
);

/** A short order about the attached document itself: "build it", "implement this", "bunu yap". */
const ORDER_RES = [
  /^(?:(?:hey|hi|ok|okay|so|now|please|pls)[\s,!]+)*(?:(?:(?:can|could|would|will)\s+you|i\s+(?:want|need)\s+you\s+to|let['’]?s)\s+(?:please\s+)?)?(?:build|make|develop|implement|do)\s+(?:(?:it|this|that)(?:\s+one)?|(?:this|the|the\s+attached)\s+(?:gdd|design|document|doc|game))(?:\s+(?:please|now|for\s+me|from\s+scratch|end[- ]?to[- ]?end))*\s*[.!?]*$/u,
  /^(?:lütfen\s+)?(?:bunu|şunu)(?:\s+(?:baştan\s+sona|sıfırdan))?\s+(?:yap|yapar\s+mısın|geliştir|uygula|kodla|inşa\s+et|hayata\s+geçir)(?:\s+lütfen)?\s*[.!?]*$/u,
];
/** "build this?" asks about the build; only a polite opener makes its question mark a request. */
const POLITE_OPENER_RE = /(?:^|\s)(?:(?:can|could|would|will)\s+you|mısın)/u;

/**
 * A caption that says something of its own: a question, a report, a "not yet"
 * or other work. Its message stays the user's task; it starts no campaign.
 */
export const SAYS_SOMETHING_ELSE_RE = new RegExp(
  String.raw`\?|^\s*(?:what|how|why|when|where|which|who|is|are|does|do|did|can|could|should|would|will|any)(?![\p{L}])` +
    String.raw`|(?<![\p{L}])(?:not|never|dont|\p{L}+n['’]t|wait|hold\s+off|later|yet|broken|bug|crash\p{L}*|fail\p{L}*|errors?|freez\p{L}*|slow\p{L}*|stutter\p{L}*|sluggish|lag\p{L}*` +
    String.raw`|add|change|remove|delete|improve|optimi[sz]e|refactor|run|test|debug|investigate|explain|tell|compare|answer|look)(?![\p{L}])` +
    String.raw`|(?<![\p{L}])(?:m[ıiuü](?:s[ıiuü]n(?:[ıiuü]z)?|y[ıiuü]z)?|ne|neden|nasıl|niye|kaç|hangi|nerede|henüz|bekle|başlama\p{L}*|yapma\p{L}*|bozuk|hata\p{L}*|çök\p{L}*|donuyor|çalışmıyor|açılmıyor|taşıyor|yavaş\p{L}*` +
    String.raw`|ekle\p{L}*|değiştir\p{L}*|kaldır\p{L}*|iyileştir\p{L}*|hızlandır\p{L}*|çalıştır\p{L}*|anlat\p{L}*|açıkla\p{L}*|karşılaştır\p{L}*)(?![\p{L}])`,
  "iu",
);

/**
 * The caption's shape: nothing at all (or the portal's file-only placeholder),
 * a label for the file, a short order about it, or something of its own.
 */
export function captionForm(text: string, fileName: string): "empty" | "label" | "order" | "other" {
  // "İ" lower-cases to two characters; read it as the plain "i" the words above are written with.
  const lower = (value: string): string => value.replace(/İ/g, "i").toLowerCase();
  let caption = lower(text).trim();
  if (FILE_ATTACHMENT_PLACEHOLDERS.includes(caption)) return "empty";
  const file = lower(fileName);
  const stem = file.replace(/\.[^.]+$/, "");
  caption = caption.split(file).join(" ");
  if (/[_-]/.test(stem)) caption = caption.split(stem).join(" ");
  caption = caption.trim();
  if (ORDER_RES.some((re) => re.test(caption)) && (!caption.endsWith("?") || POLITE_OPENER_RE.test(caption))) return "order";
  if (caption.includes("?")) return "other";
  const words = caption.match(/[\p{L}\p{N}]+/gu) ?? [];
  if (words.length === 0) return "empty";
  return words.every((word) => LABEL_WORDS.has(word)) ? "label" : "other";
}
