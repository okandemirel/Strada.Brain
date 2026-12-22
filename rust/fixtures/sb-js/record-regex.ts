// The regex oracle: every regular expression literal under src/, each run on invented inputs that
// match it and that do not. The original is Node's RegExp.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parseRegExpLiteral } from "@eslint-community/regexpp";
import type { AST } from "@eslint-community/regexpp";
import ts from "typescript";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const next = random(20261222);
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;

/** Every literal with the file it is first seen in. */
function literals(): Map<string, string> {
  const found = new Map<string, string>();
  const walk = (dir: string) => {
    for (const entry of readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (/\.(ts|tsx|js|mjs|cjs)$/.test(entry.name)) {
        const source = ts.createSourceFile(path, readFileSync(path, "utf8"), ts.ScriptTarget.Latest, true);
        const visit = (node: ts.Node) => {
          if (ts.isRegularExpressionLiteral(node) && !found.has(node.text)) found.set(node.text, path);
          ts.forEachChild(node, visit);
        };
        visit(source);
      }
    }
  };
  walk("src");
  return found;
}

// --- Inputs ------------------------------------------------------------------------------------
const POOL = [
  ..."abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
  ..." !\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~",
  "\t", "\n", "\r", "\u00a0", "\u2028", "\ufeff", "ç", "ğ", "ı", "İ", "ö", "ş", "ü", "é", "ß", "Σ", "ſ", "\u212a", "中",
  "٣", "—", "…", "“", "”", "’", "✓", "❌", "⚠", "🚀", "✅", "\u001b", "\u0000", "\ud800", "\udc00", "á", "ñ", "¿", "한",
];
const units = new Map<string, string[]>();
/** The characters of the pool one element of a pattern matches. */
function matching(raw: string, flags: string): string[] {
  const key = `${flags} ${raw}`;
  let list = units.get(key);
  if (!list) {
    const one = new RegExp(`^(?:${raw})$`, flags.replace(/[gymd]/g, ""));
    list = POOL.filter((c) => one.test(c));
    units.set(key, list);
  }
  return list;
}

/** The characters a class names, for those the pool lacks. */
function named(node: AST.Element): string[] {
  if (node.type !== "CharacterClass" || node.negate) return [];
  return node.elements.flatMap((e) =>
    e.type === "Character" ? [String.fromCodePoint(e.value)]
    : e.type === "CharacterClassRange" ? [String.fromCodePoint(e.min.value), String.fromCodePoint(e.max.value)]
    : [],
  );
}

/**
 * A string the pattern is likely to match; lookarounds and anchors are left to luck. A plain
 * sample repeats as little as it may and fills wildcards with a space, which keeps words apart.
 */
function sample(literal: AST.RegExpLiteral, plain = false): string {
  const flags = literal.flags.raw;
  const groups = new Map<AST.CapturingGroup, string>();
  const alternatives = (list: AST.Alternative[]): string => pick(list).elements.map(element).join("");
  const element = (node: AST.Element): string => {
    switch (node.type) {
      case "Character": {
        const c = String.fromCodePoint(node.value);
        return flags.includes("i") && next() < 0.4 ? (next() < 0.5 ? c.toUpperCase() : c.toLowerCase()) : c;
      }
      case "CharacterSet":
      case "CharacterClass":
      case "ExpressionCharacterClass": {
        let list = matching(node.raw, flags);
        if (list.length === 0) list = named(node);
        if (plain && list.includes(" ")) return " ";
        // Mostly the plain characters at the front of the pool.
        return list.length === 0 ? "" : next() < 0.7 ? list[int(Math.min(list.length, 12))]! : pick(list);
      }
      case "Group":
        return alternatives(node.alternatives);
      case "CapturingGroup": {
        const text = alternatives(node.alternatives);
        groups.set(node, text);
        return text;
      }
      case "Quantifier": {
        const most = Math.min(node.max, node.min + (plain ? pick([0, 0, 1]) : pick([0, 1, 1, 2, 3])));
        const count = node.min + int(most - node.min + 1);
        return Array.from({ length: Math.min(count, 200) }, () => element(node.element)).join("");
      }
      case "Backreference": {
        const group = Array.isArray(node.resolved) ? node.resolved[0]! : node.resolved;
        return groups.get(group) ?? "";
      }
      default:
        return "";
    }
  };
  return alternatives(literal.pattern.alternatives);
}

const NOISE = ["", "a", "the quick brown fox 42", "  \n\t ", "İstanbul şığ 🚀 — \u2028end", "x=1; y='two' (3) [4] {5}",
  "/usr/local/bin/x.cs:12:5: error CS0103: not found", "## Title\n- item\n```ts\ncode\n```\n", "AAAAAAAAAAAAAAAAAAAAAAAA"];

/** Text with the surroundings a lookaround wants, tried where no sample was accepted. */
const AROUND = ["One. Two! (three)? Four。Five", "intro\n## Next part\n      - item\n## Last", "see [Name](link) and @Person here",
  " 1.2. Title of it", "  public static int Count = 3;\n  private readonly List<int> items;", "snake_case-and--more",
  "first plan your approach before you touch it: show me your plan first"];

function mutate(s: string): string {
  if (s === "") return pick(POOL);
  const chars = [...s];
  const at = int(chars.length);
  pick([
    () => chars.splice(at, 1),
    () => chars.splice(at, 1, pick(POOL)),
    () => chars.splice(at, 0, pick(POOL)),
    () => chars.splice(at, chars.length),
    () => chars.splice(0, at + 1),
  ])();
  return chars.join("");
}

/** A sample Node's own engine accepts, if one turns up in sixty tries. */
function accepted(literal: AST.RegExpLiteral): string {
  const re = new RegExp(literal.pattern.raw, literal.flags.raw.replace(/[gy]/g, ""));
  let last = "";
  for (let attempt = 0; attempt < 60; attempt++) {
    last = sample(literal, attempt % 2 === 1);
    if (re.test(last)) return last;
  }
  return last;
}

function inputs(literal: AST.RegExpLiteral): string[] {
  const set = new Set<string>();
  const first = accepted(literal);
  const second = accepted(literal);
  set.add(first);
  set.add(`${pick(NOISE)}${pick([" ", "\n", ""])}${second}${pick([" ", "\n", ""])}${pick(NOISE)}`);
  set.add(`${first}${pick(["", " ", "\n"])}${second}${sample(literal)}`);
  set.add(mutate(first));
  set.add(mutate(second));
  set.add(mutate(mutate(sample(literal))));
  set.add(pick(NOISE));
  set.add(pick(NOISE));
  return [...set].map((s) => (s.length > 600 ? s.slice(0, 600) : s));
}

// --- The oracle --------------------------------------------------------------------------------
/**
 * An input made to match a secret pattern looks like a secret. A long run of token characters, or
 * the header of a key, is therefore kept in pieces of four, which no scanner reads;
 * `tests/regex.rs` does the same.
 */
const kept = (s: string): string | string[] =>
  /[A-Za-z0-9_+/=.-]{12}|-----BEGIN/.test(s) ? (s.match(/[\s\S]{1,4}/g) as string[]) : s;
const maybe = (s: string | undefined) => (s === undefined ? null : kept(s));

function observe(source: string, flags: string, input: string) {
  const fresh = () => new RegExp(source, flags);
  const re = fresh();
  const match = re.exec(input);
  const out: Record<string, unknown> = { last: re.lastIndex };
  if (!match) return out;
  out.at = match.index;
  out.groups = Array.from(match, maybe);
  if (match.groups) out.named = Object.entries(match.groups).map(([name, value]) => [name, maybe(value)]);
  if (re.global) out.all = [...input.matchAll(fresh())].map((m) => [m.index, kept(m[0])]);
  out.replaced = kept(input.replace(fresh(), "<$&|$1|$2|$$>"));
  out.split = input.split(fresh()).map(maybe);
  return out;
}

const out = recorder("sb-js-regex");
let matched = 0;
let unmatched = 0;
const never: string[] = [];
for (const [text, file] of literals()) {
  const literal = parseRegExpLiteral(text, { ecmaVersion: 2025 });
  const source = literal.pattern.raw;
  const flags = literal.flags.raw;
  const list = inputs(literal);
  const results = list.map((input) => observe(source, flags, input));
  if (!results.some((r) => "at" in r)) {
    list.push(...AROUND);
    results.push(...AROUND.map((input) => observe(source, flags, input)));
  }
  const hits = results.filter((r) => "at" in r).length;
  matched += hits;
  unmatched += results.length - hits;
  if (hits === 0) never.push(text);
  out.case(`${file} ${text}`, "regex", { source, flags, inputs: list.map(kept) }, () => results);
}
console.log(`inputs that match: ${matched}, that do not: ${unmatched}; literals never matched: ${never.length}`);
for (const text of never.slice(0, 25)) console.log(`  never: ${text}`);
out.write();
