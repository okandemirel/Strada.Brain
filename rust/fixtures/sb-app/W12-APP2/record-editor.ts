// Records what the original's `readline/promises` interface writes and answers, key by key, when
// its output is a terminal (unit W12-APP2, F220.3). It is the interface `terminal-wizard.ts` and
// `launcher.ts` ask with; the input is a stream the script feeds, so no pseudo-terminal is needed.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-app/W12-APP2/record-editor.ts \
//     rust/fixtures/sb-app/W12-APP2/editor.json
// `SB_SEED=<n>` draws other random cases than the fixture holds.
import { EventEmitter } from "node:events";
import { writeFileSync } from "node:fs";
import { createInterface } from "node:readline/promises";
import { PassThrough } from "node:stream";

// What a case does: asks a question, types one chunk, waits, resizes or ends the input.
type Step = { ask: string } | { type: string } | { wait: number } | { columns: number } | { end: true };
type Case = { name: string; columns?: number; dumb?: boolean; steps: Step[] };
type Event = ["write" | "answer" | "line" | "close", string];

const ask = (text = "> "): Step => ({ ask: text });
const type = (...chunks: string[]): Step[] => chunks.map((chunk) => ({ type: chunk }));
const wait = (ms: number): Step => ({ wait: ms });

const ESC = "\x1b";
const UP = `${ESC}[A`, DOWN = `${ESC}[B`, RIGHT = `${ESC}[C`, LEFT = `${ESC}[D`;
const HOME = `${ESC}[H`, END = `${ESC}[F`, DEL = `${ESC}[3~`, BS = "\x7f", CR = "\r";
const ctrl = (letter: string) => String.fromCharCode(letter.charCodeAt(0) - 96);

const cases: Case[] = [
  { name: "typing one key at a time", steps: [ask("? Unity project path: "), ...type("/", "a", "b", CR)] },
  { name: "cursor keys edit the middle", steps: [ask(), ...type("a", "c", LEFT, "b", HOME, "0", END, "d", LEFT, LEFT, DEL, BS, RIGHT, RIGHT, RIGHT, LEFT, CR)] },
  { name: "the other codes of the same keys", steps: [ask(), ...type("abcdef", `${ESC}OD`, `${ESC}OD`, `${ESC}OC`, `${ESC}[1~`, `${ESC}[4~`, `${ESC}[7~`, `${ESC}[8~`, `${ESC}OH`, `${ESC}OF`, `${ESC}[1;2D`, `${ESC}[5~`, `${ESC}[2~`, `${ESC}[Z`, `${ESC}OP`, `${ESC}[24~`, `${ESC}[99X`, CR)] },
  { name: "ctrl letters move", steps: [ask(), ...type("one two", ctrl("a"), ctrl("f"), ctrl("f"), ctrl("b"), "x", ctrl("e"), "y", CR)] },
  { name: "ctrl d deletes on a line that has text", steps: [ask(), ...type("abc", HOME, ctrl("d"), RIGHT, ctrl("d"), ctrl("d"), ctrl("d"), CR)] },
  { name: "ctrl d on an empty line closes", steps: [ask("Choose: "), ...type("a", BS, ctrl("d"), "zz", CR)] },
  { name: "ctrl d at the start of a line with text", steps: [ask(), ...type("ab", HOME, ctrl("d"), ctrl("d"), ctrl("d"), "c", CR)] },
  { name: "ctrl c closes", steps: [ask("Choose: "), ...type("half", LEFT, ctrl("c"), "more", CR)] },
  { name: "history", steps: [ask("1? "), ...type("alpha", CR), ask("2? "), ...type("beta", CR), ask("3? "), ...type("beta", CR), ask("4? "), ...type("   ", CR), ask("5? "), ...type(CR), ask("6? "), ...type(UP, UP, UP, UP, DOWN, DOWN, DOWN, DOWN, UP, CR), ask("7? "), ...type(ctrl("p"), ctrl("p"), ctrl("n"), CR)] },
  { name: "history searches what stands before the cursor", steps: [ask(), ...type("apple", CR), ask(), ...type("banana", CR), ask(), ...type("apricot", CR), ask(), ...type("ap", UP, UP, UP, DOWN, DOWN, DOWN, UP, LEFT, UP, UP, DOWN, CR), ask(), ...type("zz", UP, DOWN, "q", UP, CR)] },
  { name: "history keeps thirty lines", steps: [...Array.from({ length: 33 }, (_, i) => [ask(""), ...type(`n${i}`, CR)]).flat(), ask(""), ...type(...Array.from({ length: 34 }, () => UP), CR)] },
  { name: "history of a line that was edited", steps: [ask(), ...type("first", CR), ask(), ...type("second", CR), ask(), ...type("draft", UP, "!", UP, DOWN, DOWN, DOWN, CR), ask(), ...type(UP, CR)] },
  { name: "words", steps: [ask(), ...type("one two-three  four_5 ++ six", ctrl("w"), ctrl("w"), `${ESC}b`, `${ESC}b`, `${ESC}f`, `${ESC}d`, `${ESC}${BS}`, `${ESC}[1;5D`, `${ESC}[1;5D`, `${ESC}[1;5C`, `${ESC}[3;5~`, HOME, `${ESC}[1;5C`, `${ESC}${DEL}`, "\b", END, `${ESC}[3^`, CR)] },
  { name: "lines killed and yanked", steps: [ask(), ...type("hello world", LEFT, LEFT, LEFT, ctrl("u"), END, ctrl("y"), ctrl("a"), RIGHT, ctrl("k"), ctrl("y"), ctrl("y"), `${ESC}y`, `${ESC}y`, "x", `${ESC}y`, CR), ask(), ...type(ctrl("y"), `${ESC}y`, CR)] },
  { name: "killed to either end by shift", steps: [ask(), ...type("abcdef", LEFT, LEFT, `${ESC}[3;6~`, LEFT, `${ESC}[3$`, CR)] },
  { name: "undo and redo", steps: [ask(), ...type("abc", BS, ctrl("u"), "\x1f", "\x1f", "\x1f", "\x1e", "\x1e", "\x1e", CR), ask(), ...type("\x1f", "\x1e", CR)] },
  { name: "ctrl l clears the screen", steps: [ask("Path: "), ...type("abc", LEFT, ctrl("l"), CR)] },
  { name: "tab and other control keys are text", steps: [ask(), ...type("a", "\t", "b", LEFT, LEFT, "\t", "\x1c", "\x1d", "\x00", ctrl("g"), ctrl("o"), ctrl("r"), ctrl("t"), CR)] },
  { name: "wide, joined and combining characters", steps: [ask("ü 漢? "), ...type("漢", "字", "é", "e", "́", "😀", "👨‍👩‍👧", "­", "​", LEFT, LEFT, LEFT, LEFT, "x", LEFT, LEFT, LEFT, RIGHT, BS, DEL, END, BS, BS, CR), ask(), ...type(UP, CR)] },
  { name: "a long line wraps", columns: 12, steps: [ask("p> "), ...type("abcdefgh", "i", "j", "k", LEFT, LEFT, LEFT, "Z", HOME, "Y", END, BS, BS, BS, CR)] },
  { name: "a line that ends at the edge", columns: 10, steps: [ask("> "), ...type("12345678", LEFT, RIGHT, "9", BS, BS, "89012345678", CR)] },
  { name: "a wide character at the edge", columns: 8, steps: [ask("> "), ...type("abcde", "漢", "字", HOME, END, LEFT, LEFT, LEFT, CR)] },
  { name: "a prompt of several lines", columns: 30, steps: [ask("\n⚠ .env already exists. Update it? Keys you added by hand are kept. [y/N]: "), ...type("y", LEFT, "n", CR), ask("next: "), ...type("ok", CR)] },
  { name: "a coloured prompt", columns: 10, steps: [ask("\x1b[36mname\x1b[0m: "), ...type("abcdefg", LEFT, CR)] },
  { name: "resize", columns: 40, steps: [ask("path: "), ...type("abcdefghijklmnop"), { columns: 10 }, ...type("q", LEFT), { columns: 50 }, ...type("r", CR), { columns: 12 }] },
  { name: "a pasted chunk with several lines", steps: [ask("a: "), ...type("one\rtwo\rthree"), ask("b: "), ...type(CR), ask("c: "), ...type("four\nfive\r\nsix\u2028seven\u2029", "eight\r", "\n"), ask("d: "), ...type(`ab${LEFT}c${CR}`)] },
  { name: "typed before the question", steps: [...type("early"), ask("q: "), ...type("X", CR), ...type("dropped", CR), ask("r: "), ...type(CR)] },
  { name: "return and newline", steps: [ask(), ...type("a\r", "\n"), ask(), ...type("b\n"), ask(), ...type("c\r"), wait(150), ...type("\n"), ask(), ...type("d\r", "x", "\n")] },
  { name: "escape alone", steps: [ask(), ...type("ab", ESC), wait(700), ...type("b", ESC, "b", ESC, ESC), wait(700), ...type("c", `${ESC}${ESC}[D`, "d", ESC, "[", "D", "e", `${ESC}.`, `${ESC} `, `${ESC}1`, `${ESC}B`, "f", CR)] },
  { name: "the input ends with text on the line", steps: [ask(), ...type("left over"), { end: true }] },
  { name: "the input ends on an empty line", steps: [ask(), { end: true }] },
  { name: "a dumb terminal", dumb: true, steps: [...type("ty"), ask("name: "), ...type("pe", LEFT, "x", CR), ask("more: "), ...type(UP, CR)] },
];

// Random cases over the same keys.
let seed = Number(process.env.SB_SEED ?? 20270102);
const below = (n: number) => {
  seed = (seed * 48271) % 2147483647;
  return seed % n;
};
const keys = ["a", "b", "c", " ", " ", "-", "_", "1", "é", "漢", "😀", "́", "\t", LEFT, LEFT, LEFT, RIGHT, RIGHT, HOME, END, UP, UP, DOWN, DOWN, BS, BS, DEL, ctrl("d"), ctrl("w"), ctrl("u"), ctrl("k"), ctrl("y"), `${ESC}y`, `${ESC}b`, `${ESC}f`, `${ESC}d`, `${ESC}[1;5D`, `${ESC}[1;5C`, "\x1f", "\x1e", CR, CR, CR];
for (let n = 0; n < 60; n += 1) {
  const columns = [80, 7, 11, 20][below(4)]!;
  const steps: Step[] = [ask(`q${n}: `)];
  for (let i = 0; i < 90; i += 1) {
    const chunk = below(6) === 0 ? Array.from({ length: 2 + below(5) }, () => keys[below(keys.length)]!).join("") : keys[below(keys.length)]!;
    steps.push({ type: chunk });
    if (chunk.includes(CR) || below(12) === 0) steps.push(ask(below(4) === 0 ? "a longer question than the others? " : "> "));
  }
  cases.push({ name: `random ${n}`, columns, steps });
}

const turn = () => new Promise((resolve) => setImmediate(resolve));

async function record(one: Case) {
  process.env.TERM = one.dumb ? "dumb" : "xterm-256color";
  const events: Event[] = [];
  const push = (kind: Event[0], text: string) => {
    const last = events.at(-1);
    if (kind === "write" && last?.[0] === "write") last[1] += text;
    else events.push([kind, text]);
  };
  const input = new PassThrough();
  const output = Object.assign(new EventEmitter(), {
    isTTY: true,
    columns: one.columns ?? 80,
    write(text: string) {
      push("write", text);
      return true;
    },
  });
  const rl = createInterface({ input, output: output as never });
  let waiting = false;
  rl.on("line", (line) => push("line", line));
  rl.on("close", () => push("close", ""));
  const steps: { step: Step; events: Event[] }[] = [];
  let closed = false;
  rl.on("close", () => (closed = true));
  for (const step of one.steps) {
    if ("ask" in step) {
      // A question already waits, or the interface is gone: the wizard asks neither.
      if (waiting || closed) continue;
      waiting = true;
      rl.question(step.ask).then(
        (answer) => {
          waiting = false;
          push("answer", answer);
        },
        () => {},
      );
    } else if ("type" in step) input.write(step.type);
    else if ("wait" in step) await new Promise((resolve) => setTimeout(resolve, step.wait));
    else if ("columns" in step) {
      output.columns = step.columns;
      output.emit("resize");
    } else input.end();
    await turn();
    await turn();
    steps.push({ step, events: events.splice(0) });
  }
  rl.close();
  return { name: one.name, columns: one.columns ?? 80, dumb: one.dumb ?? false, steps };
}

const recorded = [];
for (const one of cases) recorded.push(await record(one));
writeFileSync(process.env.SB_REPLAY_OUT!, `${JSON.stringify(recorded)}\n`);
