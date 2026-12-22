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
const FILLER = String.raw`(?:\s*(?:of|duration|length|time|for|a|an|full|about|around|roughly|approximately|only|just)(?![\p{L}])|\s*[~≈%])*\s*$`;

const BEFORE_RES = BEFORE.map((p) => ({
  side: p.side,
  strict: p.strict,
  re: new RegExp(
    `(?:${p.words.map((w) => (/^[<>≤≥=]/u.test(w) ? w : `(?<![\\p{L}\\p{N}_])${w}`)).join("|")})${FILLER}`,
    "iu",
  ),
}));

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

/** Turkish: the comparison follows the figure and its verb may negate it. */
const TURKISH_ABLATIVE = String.raw`(?:['’]?[dt][ae]n|(?:['’]\p{L}+)?\s*[\p{L}%]+?['’]?[dt][ae]n)\s+(?:daha\s+)?`;
const TURKISH_NOUN = String.raw`${UNIT_AFTER}(?:\s+(?:sınır|değer)\p{L}*)?\s+`;
const TURKISH_RES: ReadonlyArray<{ readonly side: "min" | "max"; readonly re: RegExp }> = [
  { side: "min", re: new RegExp(`^${TURKISH_ABLATIVE}(?:fazla|çok|uzun|yüksek|büyük|geç)(?!\\p{L})`, "iu") },
  { side: "max", re: new RegExp(`^${TURKISH_ABLATIVE}(?:az|kısa|düşük|küçük|erken)(?!\\p{L})`, "iu") },
  { side: "min", re: new RegExp(`^${TURKISH_NOUN}(?:üstün|üzerin)(?:de(?!n)|e)\\p{L}*`, "iu") },
  { side: "max", re: new RegExp(`^${TURKISH_NOUN}altın[ad]\\p{L}*`, "iu") },
];

/** "geçmemeli", "aşamaz": to pass the figure, denied. "geçmeli", "aşmalı": demanded. */
const TURKISH_PASS_RE = new RegExp(`^${UNIT_AFTER}\\s+(?=(?:geç|aş)(?:[ae]?m[ae]z|m[ae]m[ae]l[ıi]|m[ae]s[ıi]n|m[ae]y[ae]c[ae]|m[ae]l[ıi]))`, "iu");
/** A negative verb, or "değil": olmamalı, olamaz, düşmesin, inmemeli, çıkmaz — never "olmalı". */
const TURKISH_NEGATIVE_RE =
  /(?<!\p{L})(?:(?:ol|düş|in|çık|sür|kal|bulun|geç|aş)(?:[ae]?m[ae]z|m[ae]m[ae]l[ıi]|m[ae]s[ıi]n|m[ae]y[ae]c[ae]|m[ıiuü]yor)\p{L}*|değil\p{L}*)/iu;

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
  const verbs = (found.rest.split(/[.;,!?\n]/)[0] ?? "").trim().split(/\s+/).slice(0, 4).join(" ");
  if (!TURKISH_NEGATIVE_RE.test(verbs)) return { side: found.side, strict: true };
  return { side: found.side === "min" ? "max" : "min", strict: false };
}

/** Where a negation stops reaching: another clause, or another figure. */
const SCOPE_BREAK_RE =
  /[.;:!?\n,()[\]|—–]|\d|(?<![\p{L}])(?:and|or|but|if|when|while|unless|who|that|which|where|because|then|until|ve|ama|und|aber|pero|mais)(?![\p{L}])/giu;
const NEGATOR_RE = /^(?:not|no|never|cannot|without|nor|nicht|nie|niemals|kein\p{L}*|nunca|jamás|sin|pas|jamais|sans|\p{L}+n['’]t)$/iu;
/** "Players with no boosters need more than 5" denies the boosters, not the figure. */
const DENIES_A_NOUN_RE = /^(?:with|in|on|for|of|by|at|after|before)$/iu;

/**
 * Is the phrase that ends `before` denied? `adjacent` when the denial stands
 * directly against it.
 */
export function negationBefore(before: string): { negated: boolean; adjacent: boolean } {
  const plain = before
    .replace(/,\s*(?:ever|at\s+any\s+(?:point|time)|under\s+any\s+circumstances|for\s+any\s+reason)\s*,/giu, " ")
    .replace(/\bnot\s+(?:only|just)\b/giu, " ");
  let from = 0;
  for (const m of plain.matchAll(SCOPE_BREAK_RE)) from = m.index + m[0].length;
  const words = plain.slice(from).split(/[^\p{L}\p{N}'’-]+/u).filter((w) => w !== "").slice(-7);
  for (let i = words.length - 1; i >= 0; i--) {
    const word = words[i]!;
    if (!NEGATOR_RE.test(word)) continue;
    const adjacent = i === words.length - 1;
    if (!adjacent && /^no$/iu.test(word) && DENIES_A_NOUN_RE.test(words[i - 1] ?? "")) continue;
    // "without boosters" is a circumstance; "without ever exceeding" is a denial.
    if (!adjacent && /^without$/iu.test(word) && !words.slice(i + 1).some((w) => /ing$/iu.test(w))) continue;
    return { negated: true, adjacent };
  }
  return { negated: false, adjacent: false };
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
  const stated = AFTER_RES.find((p) => p.re.test(after));
  if (stated) return { side: stated.side, strict: stated.strict };
  return turkishAfter(after);
}
