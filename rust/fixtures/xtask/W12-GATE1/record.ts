// Records what the original checker says of changes to TypeScript tests and pins. Each case also
// carries the same change written in Rust; the replay judges that one and expects the same words.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/xtask/W12-GATE1/record.ts \
//     rust/fixtures/xtask/W12-GATE1/cases.json
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const guard: any = await import(pathToFileURL(join(process.cwd(), "scripts/ci/check-test-integrity.mjs")).href);
const record = recorder("xtask/W12-GATE1");

type Pair = [string, string]; // TypeScript, Rust
const file = (cases: Pair[]): Pair => [
  cases.map(([ts]) => ts).join("\n") + "\n",
  cases.map(([, rs]) => rs).join("\n") + "\n",
];
const test = (name: string, checks: Pair[], mark: Pair = ["", ""]): Pair => [
  `it${mark[0]}("${name}", () => {\n${checks.map(([ts]) => `  ${ts}\n`).join("")}});`,
  `#[test]\n${mark[1]}fn ${name}() {\n${checks.map(([, rs]) => `    ${rs}\n`).join("")}}`,
];
const equals = (n: number): Pair => [`expect(f()).toBe(${n});`, `assert_eq!(f(), ${n});`];
const holds: Pair = ["expect(g()).toBeTruthy();", "assert!(g());"];
const skipped: Pair = [".skip", "#[ignore]\n"];
const commented: Pair = ["// expect(g()).toBeTruthy();", "// assert!(g());"];

const both = file([test("a", [equals(1), holds]), test("b", [equals(2)])]);
const changes: Array<[string, Pair | null, Pair | null]> = [
  ["a case removed", both, file([test("a", [equals(1), holds])])],
  ["an assertion removed", both, file([test("a", [equals(1)]), test("b", [equals(2)])])],
  ["a skip added", both, file([test("a", [equals(1), holds], skipped), test("b", [equals(2)])])],
  ["an assertion commented out", both, file([test("a", [equals(1), commented]), test("b", [equals(2)])])],
  ["an expected value rewritten", both, file([test("a", [equals(3), holds]), test("b", [equals(2)])])],
  ["a case added", both, file([test("a", [equals(1), holds]), test("b", [equals(2)]), test("c", [holds])])],
  ["the file deleted", both, null],
  ["a new file", null, both],
  ["a new file that skips", null, file([test("a", [holds], skipped)])],
  ["nothing changed", both, both],
];

const removed = (before: string | null, after: string | null): number => {
  if (before === null || after === null) return 0;
  // The assertion lines of the old text that the new one no longer holds.
  const left = after.split("\n").map((line) => line.trim());
  let gone = 0;
  for (const line of before.split("\n").map((l) => l.trim()).filter((l) => l.startsWith("expect("))) {
    const at = left.indexOf(line);
    if (at < 0) gone += 1;
    else left.splice(at, 1);
  }
  return gone;
};

let count = 0;
for (const [what, before, after] of changes) {
  for (const sourceChanged of [false, true]) {
    const input = {
      before: before?.[1] ?? null,
      after: after?.[1] ?? null,
      sourceChanged,
    };
    record.case(`${what}, source ${sourceChanged ? "changed" : "unchanged"} ${++count}`, "weakening", input, () =>
      guard.findWeakening({
        files: [{
          path: "F",
          before: before?.[0] ?? null,
          after: after?.[0] ?? null,
          removedAssertions: removed(before?.[0] ?? null, after?.[0] ?? null),
        }],
        sourceChanged,
      }),
    );
  }
}

// A pin written as the original writes it, and as the Rust tree writes a list of its own.
const entries = (pairs: Array<[string, number]>): Pair => [
  `const BASELINE: Record<string, number> = {\n${pairs.map(([k, n]) => `  "${k}": ${n},\n`).join("")}};\n`,
  `const BASELINE: &[(&str, usize)] = &[\n${pairs.map(([k, n]) => `    ("${k}", ${n}),\n`).join("")}];\n`,
];
const lists: Array<[string, Array<[string, number]>]> = [
  ["as it was", [["a.rs", 2], ["b/c.rs", 5]]],
  ["a number raised", [["a.rs", 3], ["b/c.rs", 5]]],
  ["a number lowered", [["a.rs", 1], ["b/c.rs", 5]]],
  ["a line added", [["a.rs", 2], ["b/c.rs", 5], ["d.rs", 1]]],
  ["a line removed", [["a.rs", 2]]],
  ["empty", []],
];
const base = entries(lists[0]![1]);
for (const direction of ["up", "down"]) {
  for (const [what, pairs] of lists) {
    const after = entries(pairs);
    const pin = { file: "F", name: "BASELINE", shape: "record", direction };
    record.case(`pin ${direction}: ${what} ${++count}`, "pin", { before: base[1], after: after[1], direction, name: "BASELINE" }, () =>
      guard.pinLoosening(pin, guard.readPin(base[0], pin), guard.readPin(after[0], pin)),
    );
  }
}
const number = (n: number | null): Pair =>
  n === null ? ["\n", "\n"] : [`const PINNED_NONE = ${n};\n`, `const PINNED_NONE: usize = ${n};\n`];
for (const [before, after] of [[3, 3], [3, 4], [3, 2], [3, null], [null, 3]] as const) {
  const pin = { file: "F", name: "PINNED_NONE", shape: "number", direction: "up" };
  record.case(`number ${before} to ${after} ${++count}`, "pin", { before: number(before)[1], after: number(after)[1], direction: "up", name: "PINNED_NONE" }, () =>
    guard.pinLoosening(pin, guard.readPin(number(before)[0], pin), guard.readPin(number(after)[0], pin)),
  );
}

record.write();
