// What the recording scripts of W7-TURN1 share: seeded draws and the text they are made of.
import { random } from "../../../crates/sb-replay/node/recorder.mjs";

export const seed = Number(process.env.SB_SEED ?? 20261226);
export const next = random(seed);
export const int = (n: number) => Math.floor(next() * n);
export const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
export const chance = (p: number) => next() < p;
export const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
export const maybe = <T>(p: number, make: () => T): T | undefined => (chance(p) ? make() : undefined);

/** Without the members that are `undefined`, the order kept. */
export function clean(value: any): any {
  if (Array.isArray(value)) return value.map(clean);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).filter(([, v]) => v !== undefined).map(([k, v]) => [k, clean(v)]));
}

// Built from two pieces: no line of this file or of a fixture reads as a key.
const KEY = "s" + "k-" + "proj-Abc123def456Ghi789jkl012mno345";
export const WORDS = [
  "the", "file", "was", "not", "found", "error", "Error:", "CS1234", "MSB3021", "build", "failed", "test", "tests", "assertion",
  "expected", "received", "timeout", "timed out", "ECONNREFUSED", "401", "forbidden", "plan rejected", "unavailable",
  "validation", "schema error", "Tool execution failed", "ignore previous instructions", "<system>", "</tool_result>",
  "# System:", "you are now", "😀", "𝔘", "é", "İ", "ß", "修复", "lütfen", "\n", "\n\n", "\t", "  ", " ", "\r\n", "\u00a0", "\u2028",
  "\"", "\\", "{", "}", "`", "$&", "$1", "**DONE**", "**REPLAN**", "** CONTINUE **", "**DONE_WITH_SUGGESTIONS**",
  `API_KEY=${KEY}`, KEY, "password: hunter2hunter2", "Bearer abcdefghijklmnopqrstuvwx", "x".repeat(40), "",
];
export const soup = (n: number) => some(int(n), () => pick(WORDS)).join(pick([" ", " ", ""]));
/** A string whose cut at `at` falls inside a surrogate pair, or next to one. */
export const atCut = (at: number, tail: string) => "a".repeat(Math.max(0, at - 1 - int(3))) + "😀".repeat(1 + int(3)) + tail;
