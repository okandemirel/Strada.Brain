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
record.write();
