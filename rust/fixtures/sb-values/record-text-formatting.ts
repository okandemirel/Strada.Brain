// Records `src/common/text-formatting.ts` at its exports.
//
// Where a step of `splitAtBoundaries` takes nothing off the text, it adds empty chunks until
// its array is full and throws "Invalid array length": over a minute and 1 to 2 GB a case, on a
// heap large enough (a smaller one ends the process first). So the random inputs keep
// `maxLength` at 1 or more with positive ratios, and only three cases written by hand do it.
import {
  fenceCodeBlock,
  formatChannelMention,
  formatUserMention,
  prefixLines,
  splitAtBoundaries,
  truncateText,
  type FenceOptions,
  type SplitOptions,
  type TruncateOptions,
} from "../../../src/common/text-formatting.js";
import { random, recorder } from "../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-values/text-formatting");
const rand = random(Number(process.env.SB_SEED ?? 20261222));
const pick = <T>(items: readonly T[]): T => items[Math.floor(rand() * items.length)]!;

const split = (name: string, text: string, max: number, options: SplitOptions) =>
  record.case(name, "split", [text, max, options], () => splitAtBoundaries(text, max, options));
const truncate = (name: string, text: string, max: number, options: TruncateOptions) =>
  record.case(name, "truncate", [text, max, options], () => truncateText(text, max, options));
const fence = (name: string, code: string, language?: string, options?: FenceOptions) =>
  record.case(name, "fence", [code, language, options], () =>
    fenceCodeBlock(code, language, options),
  );
const escape = (line: string): string =>
  line.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const prefix = (name: string, text: string, lead: string, escaped = false) =>
  record.case(name, "prefix", [text, lead, escaped], () =>
    prefixLines(text, lead, escaped ? escape : undefined),
  );

// The option sets the two channel formatters pass.
const DISCORD: SplitOptions = {
  paragraphRatio: 0.5,
  newlineRatio: 0.7,
  sentenceRatio: 0.8,
  spaceRatio: 0.8,
  trimChunks: true,
  sentenceSplitOffset: 1,
  keepEmptyInput: true,
};
const SLACK: SplitOptions = {
  paragraphRatio: 0.5,
  newlineRatio: 0.5,
  sentenceRatio: 0.5,
  trimChunks: false,
  inclusiveRatioGate: true,
};
const SLACK_CUT: TruncateOptions = {
  marker: "\n\n...(truncated)",
  boundaries: [{ marker: "\n\n", minRatio: 0.8 }, { marker: "\n", minRatio: 0.8 }, { marker: " " }],
};
const DISCORD_CUT: TruncateOptions = { marker: "...", reserveMarkerSpace: true };

const a = (n: number) => "a".repeat(n);
const b = (n: number) => "b".repeat(n);

// The tests of `text-formatting.test.ts`, their inputs as they are.
split("test: passes through", "short", 100, DISCORD);
split("test: passes through (Slack)", "  short  ", 100, SLACK);
split("test: empty kept", "", 100, DISCORD);
split("test: empty dropped", "", 100, SLACK);
split("test: paragraph", a(60) + "\n\n" + b(80), 100, DISCORD);
split("test: newline", a(10) + "\n\n" + "c".repeat(67) + "\n" + b(80), 100, DISCORD);
split("test: sentence (Discord)", "x".repeat(89) + ". " + "y".repeat(60), 100, DISCORD);
split("test: sentence (Slack)", "x".repeat(89) + ". " + "y".repeat(60), 100, SLACK);
split("test: hard cut", "z".repeat(250), 100, DISCORD);
split("test: trim chunks", a(59) + " \n\n" + b(80), 100, { ...DISCORD, trimChunks: true });
split("test: keep chunks", a(59) + " \n\n" + b(80), 100, { ...DISCORD, trimChunks: false });
split("test: strict gate", a(50) + "\n\n" + b(40) + " " + "c".repeat(40), 100, DISCORD);
split("test: inclusive gate", a(50) + "\n\n" + b(40) + " " + "c".repeat(40), 100, SLACK);
split("test: sentence at the limit", "x".repeat(2000) + ". " + "y".repeat(500), 2000, DISCORD);
split("test: no space boundary (Slack)", "w".repeat(85) + " " + "v".repeat(60), 100, SLACK);
split("test: space boundary (Discord)", "w".repeat(85) + " " + "v".repeat(60), 100, DISCORD);
truncate("test: under the limit", "short", 100, { marker: "..." });
truncate("test: plain cut", a(150), 100, { marker: "..." });
truncate("test: reserved marker", a(150), 100, DISCORD_CUT);
truncate("test: boundaries paragraph", a(90) + "\n\n" + b(50), 100, SLACK_CUT);
truncate("test: boundaries newline", a(10) + "\n\n" + "c".repeat(73) + "\n" + b(50), 100, SLACK_CUT);
truncate("test: boundaries space", a(5) + " " + b(150), 100, SLACK_CUT);
truncate("test: boundaries none", b(150), 100, SLACK_CUT);
truncate("test: empty marker", a(150), 100, { marker: "", reserveMarkerSpace: true });
const nested = 'console.log("hi");\n```\nnested fence\n```';
fence("test: fence trimmed", "  padded  ", "ts", { trimCode: true });
fence("test: fence trimmed nested", nested, "js", { trimCode: true });
fence("test: fence newlines", "  padded  ", undefined, { surroundingNewlines: true });
fence("test: fence newlines nested", nested, "js", { surroundingNewlines: true });
fence("test: fence defaults", " x ");
prefix("test: prefix", "Line 1\nLine 2", "> ");
prefix("test: prefix transform", "a < b\nc & d", ">", true);
prefix("test: prefix trailing line", "a\n", "> ");
record.case("test: user mention", "userMention", "U123", () => formatUserMention("U123"));
record.case("test: channel mention", "channelMention", "C9", () => formatChannelMention("C9"));

// Surrogate pairs at the cut, at the channels' own limits.
for (const at of [1996, 1997, 1998, 1999, 2000]) {
  const text = "x".repeat(at) + "😀" + "y".repeat(40);
  truncate(`pair at ${at}, Discord truncate`, text, 2000, DISCORD_CUT);
  split(`pair at ${at}, Discord split`, text, 2000, DISCORD);
}
for (const at of [8, 9, 10, 11]) {
  const text = "x".repeat(at) + "😀" + "y".repeat(40);
  truncate(`pair at ${at}, Slack truncate`, text, 10, SLACK_CUT);
  split(`pair at ${at}, Slack split`, text, 10, SLACK);
}
split("all pairs, odd limit", "😀".repeat(20), 5, DISCORD);
split("all pairs, limit 1", "😀".repeat(4), 1, SLACK);
split("pair before the space", "ab 😀😀😀 cd 😀", 4, { ...DISCORD, spaceRatio: 0.1 });
split("lone halves in the input", "\ud83d\ud83d \ude00\n\ude00\ud83d. \ud83d", 3, DISCORD);

// Numbers that are not the ordinary positive integer.
const LIMITS = [NaN, -Infinity, -5, -1, -0, 0, 0.5, 1, 2.7, 6, 7.999, 8, 1e20, Infinity];
for (const max of LIMITS) {
  const text = "ab cd. ef\ngh\n\nij";
  truncate(`limit ${Object.is(max, -0) ? "-0" : max}, plain`, text, max, { marker: "..." });
  truncate(`limit ${Object.is(max, -0) ? "-0" : max}, reserved`, text, max, DISCORD_CUT);
  truncate(`limit ${Object.is(max, -0) ? "-0" : max}, boundaries`, text, max, SLACK_CUT);
  if (max >= 1) {
    split(`limit ${max}, Discord split`, text, max, DISCORD);
    split(`limit ${max}, Slack split`, text, max, SLACK);
  }
}
for (const keepEmptyInput of [true, false]) {
  // Empty text is over a negative limit, and the loop then has nothing to do.
  split(`empty over the limit, keep ${keepEmptyInput}`, "", -1, { ...DISCORD, keepEmptyInput });
  split(`empty at limit 0, keep ${keepEmptyInput}`, "", 0, { ...DISCORD, keepEmptyInput });
  split(`empty at limit NaN, keep ${keepEmptyInput}`, "", NaN, { ...DISCORD, keepEmptyInput });
}
// A gate below -1 lets "not found" through: with an offset of 3 the text still shrinks, with
// Discord's offset of 1 the second case stops shrinking and never ends.
split("negative sentence ratio, no sentence", "abcdefghij", 4, {
  ...SLACK,
  sentenceRatio: -1,
  sentenceSplitOffset: 3,
});
split("negative sentence ratio, sentence", "ab. cdefgh. ij", 4, { ...DISCORD, sentenceRatio: -1 });
split("NaN ratios", "ab cd. ef\ngh\n\nij", 4, {
  ...DISCORD,
  paragraphRatio: NaN,
  newlineRatio: NaN,
  sentenceRatio: NaN,
  spaceRatio: NaN,
});
split("fractional offset", "ab. cdefgh. ijklm", 6, { ...SLACK, sentenceSplitOffset: 1.9 });
split("infinite offset", "ab. cdefgh. ijklm", 6, { ...SLACK, sentenceSplitOffset: Infinity });
split("zero ratios, strict", ". ab. cdefgh\n\nij", 3, {
  ...DISCORD,
  paragraphRatio: 0,
  newlineRatio: 0,
  sentenceRatio: 0,
  spaceRatio: 0,
});
// A split point of 0 gives an empty chunk, and the trim still shortens the text: it goes on.
split("split at 0, the trim takes the break", "\n\nabcdefgh", 5, { ...SLACK, paragraphRatio: 0 });
// The loop takes nothing off the text.
split("never ends: limit 0", "ab", 0, DISCORD);
split("never ends: limit NaN", "ab", NaN, SLACK);
for (const minRatio of [undefined, -10, -1, 0, 0.5, 1, 2, NaN, Infinity]) {
  for (const marker of ["", " ", "\n", "zz", "a longer boundary than the text"]) {
    for (const max of [0, 3, NaN]) {
      truncate(`boundary ${JSON.stringify(marker)} at ${minRatio}, limit ${max}`, "a b\nc d", max, {
        marker: "~",
        boundaries: [{ marker, minRatio }],
      });
    }
  }
}
truncate("marker longer than the limit", " abcdef", 2, {
  ...DISCORD_CUT,
  boundaries: [{ marker: " " }],
});
truncate("marker with a pair, reserved", a(20), 6, { marker: "😀😀", reserveMarkerSpace: true });
// The ratio of a boundary is of the budget, not of the limit: here the two disagree.
truncate("boundary ratio of the reserved budget", "aaaaaa bbbbbbbbbb", 10, {
  ...DISCORD_CUT,
  boundaries: [{ marker: " ", minRatio: 0.8 }],
});

// Every JavaScript space, and two characters that are none, at the cuts.
const SPACES = "\t\n\v\f\r \u00a0\u1680\u2000\u200a\u2028\u2029\u202f\u205f\u3000\ufeff";
for (const space of [...SPACES, "\u0085", "\u200b"]) {
  const code = space.charCodeAt(0).toString(16);
  const text = `ab${space}${space}cd${space}${space}ef`;
  split(`space U+${code}, split`, text, 3, DISCORD);
  split(`space U+${code}, split untrimmed`, text, 3, SLACK);
  fence(`space U+${code}, fence`, text + space, "t", { trimCode: true });
}

// Random text of the characters that steer the cuts, pairs and lone halves among them.
const ALPHABET = [
  "a", "b", "word", " ", " ", "  ", "\n", "\n", "\n\n", ". ", ".", "😀", "😀", "𝕏",
  "\ud83d", "\ude00", "é", "。", "\t", "\r\n", "\u00a0", "\u2028", "\ufeff", "\u0085",
];
const text = () => Array.from({ length: Math.floor(rand() * 40) }, () => pick(ALPHABET)).join("");
const ratio = () => pick([0.05, 0.25, 0.5, 0.7, 0.8, 1, 1.5]);
for (let i = 0; i < 1500; i++) {
  const options =
    i % 3 === 0
      ? DISCORD
      : i % 3 === 1
        ? SLACK
        : {
            paragraphRatio: ratio(),
            newlineRatio: ratio(),
            sentenceRatio: ratio(),
            spaceRatio: pick([undefined, ratio()]),
            trimChunks: rand() < 0.5,
            inclusiveRatioGate: pick([undefined, true, false]),
            sentenceSplitOffset: pick([undefined, 0, 1, 2]),
            keepEmptyInput: pick([undefined, true, false]),
          };
  split(`random split ${i}`, text(), pick([1, 2, 3, 4, 5, 8, 13, 21, 34, 7.5, 1e9]), options);
}
for (let i = 0; i < 1500; i++) {
  const value = text();
  const options =
    i % 3 === 0
      ? DISCORD_CUT
      : i % 3 === 1
        ? SLACK_CUT
        : {
            marker: pick(["", "...", "…", "\n\n...(truncated)"]),
            reserveMarkerSpace: pick([undefined, true]),
            boundaries: pick([
              undefined,
              [],
              [{ marker: pick([" ", "\n", ". ", "😀"]), minRatio: pick([undefined, ratio()]) }],
            ]),
          };
  const max = pick([0, 1, 2, 3, 5, 8, value.length - 1, value.length, value.length + 1, 7.5]);
  truncate(`random truncate ${i}`, value, max, options);
}
for (let i = 0; i < 150; i++) {
  // The `&str` functions: text a Rust string can hold.
  const whole = () => text().replace(/\p{Surrogate}/gu, "?");
  fence(`random fence ${i}`, whole(), pick([undefined, "", "ts", "diff"]), {
    trimCode: rand() < 0.5,
    surroundingNewlines: rand() < 0.5,
  });
  prefix(`random prefix ${i}`, whole(), pick(["", ">", "> ", "- "]), rand() < 0.3);
}
record.write();
