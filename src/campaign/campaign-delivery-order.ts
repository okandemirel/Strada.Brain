/**
 * Campaign Intake: an order to build what is attached, delivery steps
 * included. "Develop this end to end, test it and install it on my phone" is
 * one clear request; read as an adverb beside other work it started nothing.
 *
 * A closed vocabulary: EVERY part of the caption must be a build, a delivery
 * step or a label, and at least one a build. A word outside it ("faster",
 * "tests", "not", "later") makes the caption something else, which the other
 * rules read.
 */

const OPENER =
  String.raw`(?:(?:hey|hi|hello|ok|okay|so|now|please|pls|plz|kindly|just|(?:can|could|would|will) you|i (?:want|need|would like) you to|i d like you to|let s) )*`;
const OBJECT =
  String.raw`(?:it|this|that|(?:(?:this|that|the|our|my) )?(?:attached )?(?:(?:whole|entire|full|complete) )?` +
  String.raw`(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc|game|thing|project|attachment))(?: one)?`;
const FINISHED = String.raw`into an? (?:(?:finished|playable|complete|working|full) )?(?:game|build|app)`;
const EXTENT =
  String.raw`(?:${FINISHED}|end to end|from scratch|from start to finish|all the way(?: through)?|for me|please|pls|now|today|completely|fully|` +
  String.raw`(?:from|in|per|using|following|based on|according to) ${OBJECT}|` +
  String.raw`(?:on|to|onto) (?:my|the|a|our|this) (?:(?:android|ios) )?(?:phone|device|iphone|ipad|tablet))`;

const BUILD_RE = new RegExp(String.raw`^${OPENER}(?:build|make|develop|implement|do)(?: ${OBJECT})?(?: ${EXTENT})*$`, "u");
const TURNED_INTO_RE = new RegExp(String.raw`^${OPENER}turn ${OBJECT} ${FINISHED}(?: ${EXTENT})*$`, "u");
/** A step that only says the document is there: "I've attached the GDD", "ekte GDD var". */
const ATTACHED_RE = new RegExp(String.raw`^(?:(?:i (?:have )?)?attached ${OBJECT}|ekte (?:gdd|tasarım(?: dokümanı)?) var)$`, "u");
const WANTED_BUILT_RE = new RegExp(
  String.raw`^(?:i (?:want|need|would like)|i d like) ${OBJECT} (?:built|made|developed|implemented|created)(?: ${EXTENT})*$`,
  "u",
);
const DELIVERY_RE = new RegExp(
  String.raw`^${OPENER}(?:(?:test|install|ship|deploy|put|load|run|launch|build|deliver)(?: ${OBJECT})?|fix (?:(?:any|all|the) )?bugs)(?: ${EXTENT})*$`,
  "u",
);
const EXTENT_ONLY_RE = new RegExp(String.raw`^${EXTENT}(?: ${EXTENT})*$`, "u");

/** Turkish puts the verb last and chains steps with "-ip" ("geliştirip test edip cihaza kur"). */
const TR_BUILD =
  "(?:yap|yapıp|yapar mısın|yapabilir misin|geliştir|geliştirip|geliştirir misin|geliştirebilir misin|kodla|kodlayıp|uygula|uygulayıp|" +
  "inşa et|inşa edip|hayata geçir|hayata geçirip)";
const TR_DELIVERY =
  "(?:test et|test edip|build et|build edip|derle|derleyip|kur|kurup|kurar mısın|yükle|yükleyip|yükler misin|çalıştır|hataları düzelt|hataları düzeltip)";
const TR_AROUND =
  "(?:bunu|şunu|onu|bu|şu|oyunu|oyunun|oyunumuzu|oyun|gdd|yi|yı|deki|ye|göre|işte|ekteki|tasarımı|tasarım|dokümanı|dokümandaki|dosyayı|belgeyi|" +
  "hepsini|tamamını|baştan sona|sıfırdan|lütfen|hemen|tamamen|eksiksiz|artık|şimdi|bana|benim|cihaza|cihazıma|telefona|telefonuma|telefonumda|telefonda)";

const whole = (part: string): RegExp => new RegExp(`^(?:${part} )+$`, "u");
const TR_CLAUSE_RE = whole(`(?:${TR_BUILD}|${TR_DELIVERY}|${TR_AROUND})`);
const TR_HAS_VERB_RE = new RegExp(`(?:^| )(?:${TR_BUILD}|${TR_DELIVERY})(?= |$)`, "u");
const TR_HAS_BUILD_RE = new RegExp(`(?:^| )${TR_BUILD}(?= |$)`, "u");

/**
 * "Develop the GDD", "GDD'yi geliştir", "tasarımı yap": alone, these can ask
 * for more of the document rather than the game, as BUILD_GDD_TR allows for.
 */
const MAY_ELABORATE_THE_DOCUMENT_RE = new RegExp(
  String.raw`^(?:(?:please|lütfen) )*(?:develop (?:(?:this|that|the|our|my) )?(?:attached )?(?:gdd|game design doc(?:ument)?|design doc(?:ument)?|design|document|doc)|` +
    String.raw`(?:(?:bu|şu|ekteki) )?(?:gdd(?: yi)?|tasarımı|dokümanı|dosyayı|belgeyi) (?:yap|geliştir|geliştirir misin|geliştirebilir misin))(?: (?:please|lütfen))*$`,
  "u",
);

/** "build this?" asks about the build; only a polite opener makes its question mark a request. */
const POLITE_RE = /(?:^|\s)(?:(?:can|could|would|will)\s+you|mısın|misin)/u;
/** What parts one step of an order from the next. */
const STEP_BREAK_RE = /[.,;:!?()\n—–&+]+|(?<![\p{L}])(?:and|then|also|ve|sonra|ardından)(?![\p{L}])/u;

/**
 * Whether the caption, lower-cased and without the file's name, is an order
 * to build and deliver. `isLabel` says a part only names the attachment
 * ("here is the GDD").
 */
export function isDeliveryOrder(caption: string, isLabel: (words: string[]) => boolean): boolean {
  if (caption.includes("?") && !POLITE_RE.test(caption)) return false;
  const steps = caption
    .replace(/['’]ve(?![\p{L}])/gu, " have") // "I've": "ve" alone is Turkish "and"
    .replace(/['’-]/g, " ")
    .replace(/(?<![\p{L}])go ahead and(?![\p{L}])/gu, " ")
    .split(STEP_BREAK_RE)
    .map((step) => step.trim().replace(/\s+/g, " "))
    .filter((step) => step !== "");
  if (steps.length === 1 && MAY_ELABORATE_THE_DOCUMENT_RE.test(steps[0]!)) return false;
  let builds = false;
  for (const step of steps) {
    const turkish = TR_CLAUSE_RE.test(`${step} `) && TR_HAS_VERB_RE.test(step);
    if ([BUILD_RE, TURNED_INTO_RE, WANTED_BUILT_RE].some((re) => re.test(step)) || (turkish && TR_HAS_BUILD_RE.test(step))) builds = true;
    else if (!turkish && !DELIVERY_RE.test(step) && !EXTENT_ONLY_RE.test(step) && !ATTACHED_RE.test(step) && !isLabel(step.split(" "))) return false;
  }
  return builds;
}

/**
 * The delivery steps of a build are no other work: read past them, or "test
 * it and install it" made an unclear order look like a task about the file.
 */
export const DELIVERY_STEPS_RE =
  /(?<![\p{L}])(?:test\s+(?:it|everything|edip|et)|test(?=\s*(?:,|and(?![\p{L}])|$))|(?:run|check)\s+(?:it\s+)?on\s+(?:my|the)\s+(?:phone|device)|fix\s+(?:(?:any|all|the)\s+)?bugs|hataları\s+düzelt(?:ip)?)(?![\p{L}])/giu;
