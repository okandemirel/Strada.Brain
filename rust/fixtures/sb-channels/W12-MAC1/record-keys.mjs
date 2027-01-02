// Records what Node 26.15's `readline` does, for the tests of `channels/cli`:
//   node record-keys.mjs keys <count> <seed>      (keys.json: 230 5, and with TERM=dumb 50 6)
//   node --expose-internals record-keys.mjs widths > widths.txt
import { createRequire } from "node:module";
import { PassThrough } from "node:stream";
import * as callbacks from "node:readline";
import * as promises from "node:readline/promises";

const [what, count, seed] = process.argv.slice(2);

if (what === "widths") {
  const { getStringWidth } = createRequire(import.meta.url)("internal/util/inspect");
  const runs = [];
  for (let code = 0; code <= 0x10ffff; code++) {
    if (code >= 0xd800 && code <= 0xdfff) continue;
    const width = getStringWidth(String.fromCodePoint(code), false);
    const last = runs.at(-1);
    if (last?.[2] === width) last[1] = code;
    else runs.push([code, code, width]);
  }
  console.log(runs.map((run) => run.join(" ")).join("\n"));
  process.exit(0);
}

let state = Number(seed);
const below = (n) => {
  state = (Math.imul(state, 1103515245) + 12345) >>> 0;
  return (state >>> 8) % n;
};
const pick = (list) => list[below(list.length)];

const TEXT = ["a", "B", "7", "_", " ", "  ", ".", "-/", "foo bar", "x, y;", "abcdefghijklmnop", "\t", "ı", "é", "e\u0301",
  "\u4e2d\u6587", "か\u3099", "\u1112\u1161\u11ab", "😀", "👍🏽", "👨‍👩‍👧", "❤️", "©", "\u00ad", "\u200b", "\u00a0", "\ufeff", "\u0085", "\u2028", "\u2029", "\x1c", "\x00",
  "\u{1d161}", "🇹🇷", "\ufffd", "\u{20000}"];
const CONTROL = Array.from("\x01\x02\x04\x05\x06\x08\x0b\x0c\x0e\x10\x15\x17\x19\x1a\x1e\x1f\x7f\x07\x11\x14", String);
const ENDS = ["\r", "\n", "\r\n", "\r\n\n", "\n\r"];
const ESCAPED = ["b", "f", "d", "y", "\x7f", "\b", "\r", "\n", "\t", " ", "B", "D", "x", "é", "\x01", "\x1b", "\x1b\x1b", "\x1b[D", "\x1b[A", "\x1bb",
  "OA", "OB", "OC", "OD", "OF", "OH", "Oa", "Oc", "Od", "O5C", "O0D", "O9A", "OP"];
const FINAL = ["A", "B", "C", "D", "F", "H", "Z", "a", "b", "c", "d", "P", "~", "^", "$", ";", "\x1b", "x"];
const arrows = ["\x1b[A", "\x1b[B", "\x1b[D", "\x1b[C", "\x1b[H", "\x1b[F", "\x1b[3~"];

function sequence() {
  if (below(2)) return pick(arrows);
  if (below(3) === 0) return "\x1b" + pick(ESCAPED);
  const digits = pick(["", "", "1", "3", "3", "7", "8", "4", "20", "200", "2001"]);
  const modifier = pick(["", "", "", ";2", ";3", ";5", ";5", ";6", ";0", ";9", ";", ";55"]);
  return `\x1b${pick(["[", "[", "[", "[["])}${digits}${modifier}${pick(FINAL)}`;
}

function key() {
  const kind = below(20);
  if (kind < 9) return pick(TEXT);
  if (kind < 13) return pick(CONTROL);
  if (kind < 18) return sequence();
  if (kind < 19) return pick(ENDS);
  return below(8) ? "" : "\x03";
}

function makeSteps() {
  const steps = [];
  for (let n = 3 + below(14); n > 0; n--) {
    const kind = below(24);
    if (kind === 0) steps.push({ do: "wait" });
    else if (kind === 1) steps.push({ do: "prompt", text: pick(["you> ", "Choice: ", "\nChoose [1/2]\n中: ", ""]) });
    else if (kind === 2) steps.push({ do: "ask", text: pick(["? Name: ", "two\nrows: ", "a long question (default: none): "]) });
    else if (kind === 3) steps.push({ do: "resize", text: String(pick([0, 1, 5, 9, 20, 80])) });
    else {
      let text = "";
      for (let keys = pick([1, 1, 1, 2, 5]); keys > 0; keys--) text += key();
      // A sequence typed over several chunks.
      const cut = text.length > 1 && below(4) === 0 ? 1 + below(text.length - 1) : 0;
      const whole = !/[\udc00-\udfff]/.test(text[cut]);
      for (const part of cut && whole ? [text.slice(0, cut), text.slice(cut)] : [text]) {
        if (part) steps.push({ do: "type", text: part });
      }
    }
  }
  return steps;
}

async function record(steps, columns, prompts, promised) {
  const input = new PassThrough();
  const output = { isTTY: true, columns, on: (_, listener) => (resized = listener), removeListener() {}, write: (text) => (drawn += text) };
  let resized;
  let drawn = "";
  let told = [];
  let closed = false;
  // A tenth of the real 500 ms, so that a `wait` that is over `crlfDelay` is over this too.
  const rl = (promised ? promises : callbacks).createInterface({ input, output, escapeCodeTimeout: 50 });
  const heard = (line) => {
    told.push(line);
    if (prompts) rl.prompt();
  };
  rl.on("line", heard);
  rl.on("SIGTSTP", () => told.push("<suspend>"));
  rl.on("close", () => {
    closed = true;
    told.push("<close>");
  });
  const done = [];
  for (const step of steps) {
    if (!closed) {
      if (step.do === "type") input.emit("data", Buffer.from(step.text));
      if (step.do === "wait") await new Promise((go) => setTimeout(go, 150));
      if (step.do === "ask") rl.question(step.text, heard);
      if (step.do === "prompt") {
        rl.setPrompt(step.text);
        rl.prompt();
      }
      if (step.do === "resize") {
        output.columns = Number(step.text);
        resized();
      }
    }
    if (promised) await new Promise(setImmediate);
    done.push({ ...step, drawn, told });
    drawn = "";
    told = [];
  }
  return { columns, ...(process.env.TERM === "dumb" && { dumb: true }), ...(promised && { promises: true }), prompts, steps: done };
}

// What the made up cases seldom reach. Each text is typed by itself; `null` is a wait.
const CHOSEN = [
  // An Escape that nothing follows is a key after a while; a longer sequence waits on.
  [80, ["one\x15", "two\x15", "\x19", "\x1b", null, "\x1by", "\x19", "\x1by"]],
  [80, ["ab\r", "ac\r", "a", "\x1b[A", "\x1b", null, "\x1b[A", "\x1b[A"]],
  [80, ["abc\x1b[", null, "D", "x"]],
  [80, ["abc", "\x1b", "\x1b", null, "[D", "x"]],
  // rxvt's keys, and a modifier of 0.
  [80, ["ab\r", "cd ef\r", "\x1b[a", "\x1b[a", "\x1b[b", "\x1b[d", "\x1b[d", "\x1b[c", "\x1b[7$", "\x1b[8$"]],
  [80, ["ab cd", "\x1bOd", "\x1b[3^", "ef gh\x1b[H\x1b[C", "\x1b[3;0~", "\x1b[1;0A", "\r", "\x1b[1;0A", "\x1bO0A", "\x1b[A"]],
  ...["Oa", "Ob", "Oe", "[2^", "[5^", "[6^", "[7^", "[8^"].map((key) => [80, ["ab\r", `\x1b${key}\n`]]),
  // Letters that a Mac's file names hold apart, where the line ends in the row.
  [11, ["\u1112\u1161\u11ab\u1100\u1173\u11af", "\u1112\u1161\u11ab", "\x1b[D"]],
  [11, ["か\u3099き\u3099", "か\u3099", "\x1b[D", "\x7f"]],
  // A prompt shown between a yank and the next one.
  [80, ["one\x15", "twelve\x15", "x\x19", { do: "prompt", text: "> " }, "\x1by", "\x1by"]],
  // The line separators, and the undo after one.
  [80, ["a\u2028b", "\x1f", "\x1f", "\x1f", "\u2029"]],
  // More lines than the history holds.
  [80, [Array.from({ length: 33 }, (_, i) => `${i}\r`).join(""), "\x1b[A".repeat(34), "\x1b[B"]],
];

const cases = CHOSEN.map(([columns, texts]) => {
  const step = (text) => (text === null ? { do: "wait" } : typeof text === "string" ? { do: "type", text } : text);
  return [texts.map(step), columns, false, false];
});
for (let i = 0; i < Number(count); i++) {
  const promised = below(4) === 0;
  const steps = makeSteps();
  // An answer of a promise comes after the lines of its chunk: only plain lines are compared.
  if (promised) steps.forEach((step) => step.do === "ask" && (step.do = "prompt"));
  cases.push([steps, pick([0, 7, 10, 20, 80]), !promised && below(2) === 1, promised]);
}
const recorded = [];
// Each case runs up to its first wait without another in between.
for (let i = 0; i < cases.length; i += 400) {
  recorded.push(...(await Promise.all(cases.slice(i, i + 400).map((one) => record(...one)))));
}
process.stdout.write(`[\n${recorded.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`, () => process.exit(0));
