// The harness's own proof: cases taken from a TypeScript source file of the app, the replay test
// running them against a Rust stand-in.
import { truncateText } from "../../../src/common/text-formatting.js";
import { recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-replay");
const inputs: Array<[string, number, string]> = [
  ["", 0, "..."],
  ["short", 10, "..."],
  ["exactly ten", 11, "..."],
  ["a long sentence that is cut", 10, "..."],
  ["ığüşöç İstanbul", 6, "…"],
  ["ab😀cd", 4, ""],
  ["ab😀cd", 6, "..."],
  ["tiny limit", 2, "..."],
  ["spaces   here   too", 9, " [more]"],
];
for (const [text, max, marker] of inputs) {
  record.case(`truncate ${JSON.stringify(text)} to ${max}`, "truncateText", [text, max, marker], () =>
    truncateText(text, max, { marker }),
  );
}

// The `truncateText` tests of `src/common/text-formatting.test.ts`, their inputs as they are.
type Options = Parameters<typeof truncateText>[2];
const test = (name: string, text: string, max: number, options: Options) =>
  record.case(
    name,
    "truncateText",
    [
      text,
      max,
      options.marker,
      options.reserveMarkerSpace === true,
      (options.boundaries ?? []).map((b) => [b.marker, b.minRatio ?? null]),
    ],
    () => truncateText(text, max, options),
  );
test("returns text under the limit unchanged", "short", 100, { marker: "..." });
test("hard-cuts and appends the marker in plain mode", "a".repeat(150), 100, { marker: "..." });
test("keeps result within maxLength when reserveMarkerSpace is set (Discord)", "a".repeat(150), 100, {
  marker: "...",
  reserveMarkerSpace: true,
});
const slack = {
  marker: "\n\n...(truncated)",
  boundaries: [{ marker: "\n\n", minRatio: 0.8 }, { marker: "\n", minRatio: 0.8 }, { marker: " " }],
};
const boundaryTest = "prefers boundaries in order, honoring per-boundary minRatio (Slack)";
test(`${boundaryTest}: paragraph`, "a".repeat(90) + "\n\n" + "b".repeat(50), 100, slack);
test(`${boundaryTest}: newline`, "a".repeat(10) + "\n\n" + "c".repeat(73) + "\n" + "b".repeat(50), 100, slack);
test(`${boundaryTest}: space`, "a".repeat(5) + " " + "b".repeat(150), 100, slack);
test(`${boundaryTest}: none`, "b".repeat(150), 100, slack);
test("supports an empty marker (Discord addEllipsis=false)", "a".repeat(150), 100, {
  marker: "",
  reserveMarkerSpace: true,
});
// A negative budget: `lastIndexOf` still looks at the start.
test("reserved marker longer than the limit", " abcdef", 2, {
  marker: "...",
  reserveMarkerSpace: true,
  boundaries: [{ marker: " " }],
});
record.write();
