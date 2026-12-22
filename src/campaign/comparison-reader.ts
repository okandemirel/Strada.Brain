/**
 * Which way a figure bounds: the one place a comparison and its negation are
 * read, in a design document's own words.
 *
 * Each reader kept its own list and looked only for the listed phrase before
 * the number, so "never drop below 30 fps" read as a ceiling of 30, "no fewer
 * than 20 levels" as at most 19, and "asla 5'ten fazla olmamalı" not at all.
 * A comparison has a direction, a strictness and possibly a negation, and the
 * three are read apart: English, German, Spanish and French put them before
 * the figure, Turkish after it.
 *
 * Nothing here knows a game's words.
 */
import { negationBefore } from "./negation-scope.js";

export type BoundSide = "min" | "max" | "eq";

export interface Bound {
  /** "unclear": a comparison is there and its direction cannot be told. */
  readonly side: BoundSide | "unclear";
  /** The figure itself is outside the bound ("more than 5" excludes 5). */
  readonly strict: boolean;
}

interface Phrases {
  readonly side: BoundSide;
  readonly strict: boolean;
  readonly words: readonly string[];
}

/** Comparisons written before the figure. */
const BEFORE: readonly Phrases[] = [
  {
    side: "min",
    strict: true,
    words: [
      ">", "more\\s+than", "greater\\s+than", "longer\\s+than", "higher\\s+than", "later\\s+than", "over", "above", "beyond",
      "exceed(?:s|ed|ing)?", "in\\s+excess\\s+of", "mehr\\s+als", "über", "más\\s+de", "por\\s+encima\\s+de", "plus\\s+de",
    ],
  },
  {
    side: "max",
    strict: true,
    words: [
      "<", "less\\s+than", "fewer\\s+than", "shorter\\s+than", "lower\\s+than", "earlier\\s+than", "under", "below", "beneath",
      "weniger\\s+als", "unter", "menos\\s+de", "por\\s+debajo\\s+de", "moins\\s+de",
    ],
  },
  {
    side: "min",
    strict: false,
    words: ["≥", ">=", "at\\s+least", "minimum", "min\\.?", "en\\s+az", "asgari", "mindestens", "wenigstens", "al\\s+menos", "como\\s+mínimo", "au\\s+moins", "au\\s+minimum"],
  },
  {
    side: "max",
    strict: false,
    words: ["≤", "<=", "at\\s+most", "up\\s+to", "maximum", "max\\.?", "within", "en\\s+fazla", "en\\s+çok", "azami", "höchstens", "maximal", "bis\\s+zu", "como\\s+máximo", "hasta", "au\\s+plus", "au\\s+maximum", "jusqu['’]à"],
  },
  { side: "eq", strict: false, words: ["==", "=", "exactly", "precisely", "tam\\s+olarak", "tam", "genau", "exactamente", "exactement"] },
];

/** What may stand between the words and the figure: "a minimum duration of about 90". */
const FILLER = String.raw`(?:\s*(?:of|duration|length|time|for|a|an|full|about|around|roughly|approximately|only|just)(?![\p{L}])|\s*[~≈%])*\s*`;

const BEFORE_RES = BEFORE.map((p) => ({
  side: p.side,
  strict: p.strict,
  re: new RegExp(
    `(?:${p.words.map((w) => (/^[<>≤≥=]/u.test(w) ? w : `(?<![\\p{L}\\p{N}_])${w}`)).join("|")})${FILLER}$`,
    "iu",
  ),
}));

/**
 * "60 seconds and UP TO 4 players", "12 levels and MORE THAN 40 enemies": the
 * words after "and" open the next figure's bound, not "60 or more".
 */
const OPENS_THE_NEXT_BOUND_RE = new RegExp(
  String.raw`^(?:(?:up\s+to|(?:more|greater|higher|longer)\s+than)(?!\p{L})|(?:${BEFORE.flatMap((p) => p.words).join("|")})${FILLER}\d)`,
  "iu",
);

/** A unit or counted noun standing between the figure and what follows it, with any case suffix. */
const UNIT_AFTER = String.raw`(?:['’]\p{L}+)?(?:\s*(?:%|fps|frames?\s+per\s+second|ms|sn|s|secs?|seconds?|min(?:ute)?s?|hours?|levels?|stages?|kare|saniye\p{L}*|dakika\p{L}*|bölüm\p{L}*|seviye\p{L}*)(?![\p{L}])(?:['’]\p{L}+)?)?`;
/** Not the prefix of the NEXT figure: in "12 levels at least 3 of which…" "at least" belongs to 3. */
const NOT_BEFORE_A_FIGURE = String.raw`(?![\p{L}])(?!\s*(?:of\s+)?\d)`;

const suffix = (body: string): RegExp => new RegExp(`^${UNIT_AFTER}\\s*(?:${body})`, "iu");

/** Comparisons written after the figure, negation already inside the phrase. */
const AFTER_RES: ReadonlyArray<Bound & { readonly side: BoundSide; readonly re: RegExp }> = [
  { side: "min", strict: false, re: suffix(`(?:(?:or|and)\\s+(?:more|higher|above|over|greater|longer|up)|at\\s+least|minimum)${NOT_BEFORE_A_FIGURE}`) },
  { side: "max", strict: false, re: suffix(`(?:or\\s+(?:fewer|less|lower|below|under|shorter)|at\\s+most|maximum|max|tops)${NOT_BEFORE_A_FIGURE}`) },
  { side: "min", strict: false, re: suffix(String.raw`(?:ve\s+(?:üzeri|üstü|yukarısı)|(?:veya|ya\s+da)\s+daha\s+(?:fazla|çok|uzun|yüksek))(?!\p{L})`) },
  { side: "max", strict: false, re: suffix(String.raw`(?:ve\s+(?:altı|aşağısı)|(?:veya|ya\s+da)\s+daha\s+(?:az|kısa|düşük))(?!\p{L})`) },
  { side: "max", strict: false, re: suffix(String.raw`(?:nicht|niemals|nie)\s+überschreiten`) },
  { side: "min", strict: false, re: suffix(String.raw`(?:nicht|niemals|nie)\s+unterschreiten`) },
];

const JOINED_RE = suffix(String.raw`(?:or|and)\s+`);

/** Turkish: the comparison follows the figure and its verb may negate it. */
const TURKISH_ABLATIVE = String.raw`(?:['’]?[dt][ae]n|(?:['’]\p{L}+)?\s*[\p{L}%]+?['’]?[dt][ae]n)\s+(?:daha\s+)?`;
const TURKISH_NOUN = String.raw`${UNIT_AFTER}(?:\s+(?:sınır|değer)\p{L}*)?\s+`;
const TURKISH_RES: ReadonlyArray<{ readonly side: "min" | "max"; readonly re: RegExp }> = [
  { side: "min", re: new RegExp(`^${TURKISH_ABLATIVE}(?:fazla|çok|uzun|yüksek|büyük|geç)(?!\\p{L})`, "iu") },
  { side: "max", re: new RegExp(`^${TURKISH_ABLATIVE}(?:az|kısa|düşük|küçük|erken)(?!\\p{L})`, "iu") },
  { side: "min", re: new RegExp(`^${TURKISH_NOUN}(?:üstün|üzerin)(?:de(?!n)|e)\\p{L}*`, "iu") },
  { side: "max", re: new RegExp(`^${TURKISH_NOUN}altın[ad]\\p{L}*`, "iu") },
];

/** "geçmemeli", "aşamaz": to pass the figure, denied. "geçmeli", "aşması": demanded. Not "aşama", a stage. */
const TURKISH_PASS_RE = new RegExp(
  `^${UNIT_AFTER}\\s+(?=(?!aşama(?![zm]))(?:geç|aş)(?:[ae]?m[ae]z|m[ae](?:l[ıi]|m[ae]|s[ıi]|d[ae]n|y[ae]|y[ıi]n)))`,
  "iu",
);
/**
 * A negative verb on any stem: olmamalı, düşmemesi, gösterilmez, tutulamaz,
 * sürmeyecek, düşmesin — or "değil". Never "olmalı" or "olması".
 */
const TURKISH_NEGATIVE_RE =
  /(?<!\p{L})(?:\p{L}{2,}?(?:m[ae]z(?!\p{L})|m[ae]zl[ae]r(?!\p{L})|m[ae]m[ae](?:l[ıi]|s[ıi])|m[ae]s[ıi]n(?:l[ae]r)?(?!\p{L})|m[ae]y(?:[ae]c[ae]|[ıi]n)|m[ıiuü]yor)\p{L}*|değil\p{L}*)/iu;
/** "düşmeden", "kısa olmayan": negative only as the comparison's own verb, the word beside it. */
const TURKISH_NEGATIVE_BESIDE_RE = /^\s*(?:asla\s+)?\p{L}{2,}?(?:m[ae]d[ae]n|m[ae]yan|m[ae]yen|m[ae]ks[ıi]z[ıi]n)(?!\p{L})/iu;
/**
 * Where the comparison's clause ends: punctuation, a figure, a condition, a new
 * subject's participle, "ama", or a "ve" after a finished verb ("sürer ve …";
 * "kart ve jeton olmamalı" joins two nouns).
 */
const TURKISH_CLAUSE_END_RE =
  /[.;,!?\n]|\d|(?<!\p{L})(?:ise|alan|olan|kalan|ama|fakat|ancak|çünkü|\p{L}+(?:[ıiuüae]rs[ae]|[ıiuü]nc[ae]|rken))(?!\p{L})|(?<=(?<!\p{L})(?:olur|sürer|kalır|çalışır|çıkar|geçer|gelir|aşar|düşer|\p{L}+(?:m[ae]l[ıi]|yor|[ae]c[ae]k|[ıiuü]l[ıi]r))\s+)ve(?!\p{L})/iu;

/** "30 altına satılır" sells for thirty gold: a bare figure's "altına" needs a verb of falling. */
const GOLD_RE = /^\s+altına(?!\s+(?:asla\s+)?(?:düş|in))/iu;

function turkishAfter(after: string): Bound | undefined {
  if (GOLD_RE.test(after)) return undefined;
  let found: { side: "min" | "max"; rest: string } | undefined;
  for (const { side, re } of TURKISH_RES) {
    const m = re.exec(after);
    if (m) { found = { side, rest: after.slice(m[0].length) }; break; }
  }
  const pass = found ? null : TURKISH_PASS_RE.exec(after);
  if (pass) found = { side: "min", rest: after.slice(pass[0].length) };
  if (!found) return undefined;
  const end = TURKISH_CLAUSE_END_RE.exec(found.rest)?.index;
  const clause = found.rest.slice(0, end);
  if (!TURKISH_NEGATIVE_RE.test(clause) && !TURKISH_NEGATIVE_BESIDE_RE.test(clause)) return { side: found.side, strict: true };
  return { side: found.side === "min" ? "max" : "min", strict: false };
}

/**
 * The bound the words around a figure put on it, or undefined when they state
 * no comparison. `before` ends where the figure starts, `after` starts where
 * it ends.
 */
export function readBound(before: string, after: string): Bound | undefined {
  let found: { side: BoundSide; strict: boolean; at: number } | undefined;
  for (const { side, strict, re } of BEFORE_RES) {
    const at = re.exec(before)?.index;
    // The longest phrase is the one that starts first: ">=" before "=".
    if (at !== undefined && (found === undefined || at < found.at)) found = { side, strict, at };
  }
  if (found) {
    const { negated, adjacent } = negationBefore(before.slice(0, found.at));
    if (negated && found.side !== "eq" && found.strict) {
      return { side: found.side === "min" ? "max" : "min", strict: false };
    }
    // "not at least 5" says neither which way nor how far.
    if (negated && adjacent) return { side: "unclear", strict: false };
    return { side: found.side, strict: found.strict };
  }
  const joined = JOINED_RE.exec(after);
  if (joined && OPENS_THE_NEXT_BOUND_RE.test(after.slice(joined[0].length))) return turkishAfter(after);
  const stated = AFTER_RES.find((p) => p.re.test(after));
  if (stated) return { side: stated.side, strict: stated.strict };
  return turkishAfter(after);
}
