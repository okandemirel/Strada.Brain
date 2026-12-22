/**
 * Does a negation GOVERN a phrase, or only stand near it?
 *
 * "Is there a negator in this clause" turned "a player who has not died earns
 * more than 50" into a ceiling, and "do not modify code just run the check"
 * into a prohibition. A negator reaches its own predicate: auxiliaries, at
 * most the verb the phrase belongs to, and a verb coordinated by "or"/"nor" —
 * never the next verb.
 */

/**
 * What the phrase is: a comparison ("more than"), a verb that is itself the
 * instruction ("run"), or the means of one ("using").
 */
export type Governed = "bound" | "verb" | "method";

/** Where a negation stops reaching: another clause, or another figure. */
const SCOPE_BREAK_RE =
  /[.;:!?\n,()[\]|—–]|\d|(?<![\p{L}])(?:and|but|so|still|just|if|when|while|unless|who|that|which|where|because|then|until|ve|ama|und|aber|pero|mais)(?![\p{L}])/giu;
const NEGATOR_RE = /^(?:not|no|never|cannot|without|nor|neither|avoid(?:s|ing)?|nicht|nie|niemals|kein\p{L}*|nunca|jamás|sin|pas|jamais|sans|\p{L}+n['’]t)$/iu;

const AUXILIARY_RE = /^(?:be|been|being|is|are|am|was|were|do|does|did|have|has|had|can|could|may|might|must|shall|should|will|would)$/iu;
/** Adverbs, and the verbs that only hand the action on to the next one. */
const PASSED_OVER_RE =
  /^(?:ever|even|actually|really|again|also|yet|now|\p{L}+ly|need(?:s|ed)?|try|tries|want(?:s)?|going|able|allowed|supposed|forced|required|permitted|expected|acceptable|okay|ok|possible|attempt|plan|bother|to)$/iu;
const PREPOSITION_RE = /^(?:at|for|with|by|in|on|of|into|onto|past|up|down|from)$/iu;
const DETERMINER_RE = /^(?:a|an|the|your|its|their|his|her|our|this|these|those|any|each)$/iu;
/** Verbs whose object is the counted thing: "must not contain rounds longer than". */
const TAKES_THE_COUNTED_RE =
  /^(?:contain|include|hold|show|feature|spawn|keep|offer|leave|give|put|place|require|make|create|add|use|have|see|watch|face|display)(?:s|d|ed|ing)?$/iu;
const CAUSATIVE_RE = /^(?:let(?:s|ting)?|allow(?:s|ing)?)$/iu;
/** "No round is shorter than": the negator opens the subject. */
const BEFORE_A_SUBJECT_RE = /^(?:there|is|are|be|will|must|should|can|may|shall|would|could)$/iu;

/** What is left of the gap once the words that carry no other action are gone. */
function actions(gap: readonly string[], governed: Governed): string[] {
  const out: string[] = [];
  for (let i = 0; i < gap.length; i++) {
    const word = gap[i]!;
    if (AUXILIARY_RE.test(word) || PASSED_OVER_RE.test(word)) continue;
    if (governed !== "verb") {
      if (PREPOSITION_RE.test(word)) continue;
      if (DETERMINER_RE.test(word)) { i++; continue; }
    }
    out.push(word);
  }
  return out;
}

function governs(negator: string, prior: readonly string[], gap: readonly string[], governed: Governed): boolean {
  if (gap.length === 0) return true;
  // "no two of THE more than 100 levels": the phrase describes a named set.
  if (/^(?:the|these|those)$/iu.test(gap.at(-1)!)) return false;
  // "do not build OR run": the denial carries to the coordinated verb.
  const or = gap.reduce((last, w, i) => (/^(?:or|nor)$/iu.test(w) ? i : last), -1);
  if (or >= 0) return or <= 4 && actions(gap.slice(or + 1), governed).length <= (governed === "verb" ? 0 : 1);
  if (gap.some((w) => CAUSATIVE_RE.test(w))) return true;
  const rest = actions(gap, governed);
  if (/^no$/iu.test(negator)) {
    if (governed === "verb") return rest.length === 0;
    // "with no boosters need more than" denies the boosters, not the figure.
    const opensSubject = prior.length === 0 || BEFORE_A_SUBJECT_RE.test(prior.at(-1)!);
    return opensSubject ? rest.length <= 3 : gap.length <= 1;
  }
  // "without boosters" is a circumstance; "without ever exceeding" is a denial.
  if (/^without$/iu.test(negator) && !/ing$/iu.test(rest[0] ?? "")) return false;
  if (governed === "verb") return rest.length === 0;
  if (governed === "method") return rest.length <= 3;
  return rest.length <= 1 || (rest.length <= 3 && TAKES_THE_COUNTED_RE.test(rest[0]!));
}

/**
 * Is the phrase that ends `before` denied? `adjacent` when the denial stands
 * directly against it.
 */
export function negationBefore(before: string, governed: Governed = "bound"): { negated: boolean; adjacent: boolean } {
  const plain = before
    .replace(/,\s*ever\s*,/giu, " ")
    .replace(/,?\s*\b(?:at\s+any\s+(?:point|time)|under\s+any\s+circumstances|for\s+any\s+reason)\b\s*,?/giu, " ")
    .replace(/\b(?:under\s+no\s+circumstances|at\s+no\s+(?:point|time)|on\s+no\s+account|in\s+no\s+case)\b/giu, "never")
    .replace(/\b(?:instead\s+of|rather\s+than)\b/giu, "avoid")
    .replace(/\bnot\s+(?:only|just)\b/giu, " ")
    // A tool's name is one object, whatever it is spelled with.
    .replace(/[`'"*]*\bunity_[a-z0-9_]+[`'"*]*/giu, "it");
  let from = 0;
  for (const m of plain.matchAll(SCOPE_BREAK_RE)) from = m.index + m[0].length;
  const words = plain.slice(from).split(/[^\p{L}\p{N}'’-]+/u).filter((w) => w !== "").slice(-10);
  for (let i = words.length - 1; i >= 0; i--) {
    if (!NEGATOR_RE.test(words[i]!)) continue;
    const gap = words.slice(i + 1);
    if (governs(words[i]!, words.slice(0, i), gap, governed)) return { negated: true, adjacent: gap.length === 0 };
  }
  return { negated: false, adjacent: false };
}
