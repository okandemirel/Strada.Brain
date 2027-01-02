// A list handed to a channel as the details of a question: how the terminal channel prints it
// (`console.log`) and how Telegram's template joins it. Lists made at random, with texts that are
// wide, long or quoted, names that need quoting and deep nesting.
import { format } from "node:util";
import { random, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";

const rec = recorder("W12-NULL1-checker-list-wording");
const next = random(77);
const pick = <T>(from: readonly T[]): T => from[Math.floor(next() * from.length)]!;
const texts = [
  "", "a", "ab", "plan B", "it's", 'say "hi"', "it's \"both\"", "`tick` it's \"all\"", "tab\there", "line\nbreak",
  "back\\slash", "漢字", "漢字かな交じり文", "\u{1F600}", "\u{1F469}\u200d\u{1F4BB}", "\u{1F1F9}\u{1F1F7}", "\u{1F44D}\u{1F3FD}", "\u2764\ufe0f", "\u306f\u3099", "a\u302a", "a\u00adb", "e\u0301", "ünïcode", "\u001b[31mred\u001b[0m",
  "\u0007", "\u007f", "\u0085", "\u200b", "\ufeff", "한국어", "ｆｕｌｌ", "\ud800", "x\udc00y",
  "one\ntwo\n" + "three ".repeat(15), "x".repeat(75), "x".repeat(76), "y".repeat(120), "漢".repeat(40),
];
const names = ["a", "b2", "_c", "$d", "two words", "3", "10", "é", "__proto__", "it's", "", "x-y", "constructor"];
function value(depth: number): unknown {
  const kind = next();
  if (kind < 0.5) return pick(texts);
  if (kind < 0.65) return pick([0, -0, 1, -7, 3.25, 1e21, 1e-7, 123456789, NaN]);
  if (kind < 0.75) return pick([null, true, false]);
  if (depth > 4) return pick(texts);
  if (kind < 0.88) return list(depth + 1);
  const out: Record<string, unknown> = {};
  for (let i = Math.floor(next() * 5); i > 0; i--) {
    Object.defineProperty(out, pick(names), { value: value(depth + 1), enumerable: true, configurable: true, writable: true });
  }
  return out;
}
function list(depth: number): unknown[] {
  const length = pick([0, 1, 2, 3, 5, 7, 8, 12, 20]);
  // Lists of one kind are the ones set in columns.
  const same = next();
  if (same < 0.2) return Array.from({ length: length * 3 }, () => Math.floor(next() * 10 ** Math.floor(next() * 7)));
  if (same < 0.45) return Array.from({ length: length * 2 }, () => pick(texts.slice(0, 33)));
  return Array.from({ length }, () => value(depth));
}
const lists: unknown[][] = [
  Array.from({ length: 101 }, (_, i) => i), Array.from({ length: 200 }, (_, i) => `k${i % 13}`),
  Array.from({ length: 100 }, () => "漢字"), Array.from({ length: 102 }, (_, i) => i - 50),
  Array.from({ length: 130 }, (_, i) => (i < 120 ? i : "late")), Array.from({ length: 130 }, (_, i) => (i < 100 ? i : "late")),
  ["z".repeat(10_001)], ["z".repeat(10_000)], ["z\n".repeat(5_002)], ["z".repeat(16), "q".repeat(68)],
  [[[[]]]], [[[["deep"]]]], [{ a: { b: { c: {} } } }], [{ a: { b: { c: { d: 1 } } } }], [[[[1, 2, 3, 4, 5, 6, 7]]]],
];
while (lists.length < 400) lists.push(list(0));
lists.forEach((details, i) => {
  rec.case(`${i} printed`, "printed", details, () => format(details));
  rec.case(`${i} joined`, "joined", details, () => `${details}`);
});
rec.write();
