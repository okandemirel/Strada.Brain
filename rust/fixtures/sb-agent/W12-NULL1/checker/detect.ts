// Random chat texts through the original's `detectCommand`: what is a command and which words it
// was given, lone surrogates, odd spaces and letters that change length with their case included.
import { random, recorder } from "../../../../crates/sb-replay/node/recorder.mjs";
import { detectCommand } from "../../../../../src/tasks/command-detector.js";

const rec = recorder("W12-NULL1-checker-detect");
const next = random(505);
const pick = <T>(from: readonly T[]): T => from[Math.floor(next() * from.length)]!;
const heads = [
  "/goal", "/GOAL", "/\u0130ptal", "/iptal", "/IPTAL", "/\u00e7al\u0131\u015ft\u0131r", "/\u00c7ALI\u015eTIR", "/\u00f6l\u00e7", "/\u00d6L\u00c7",
  "/model", "/campaign", "/bek\u00e7i", "/nothing", "/goal\ud800", "\ud800/goal", "/", "cancel", "cancel it", "Cancel the task",
  "iptal et", "\u0130PTAL ET", "\u0131ptal et", "pause this task", "resume task", "devam et", "duraklat", "what's the status",
  "show my tasks", "g\u00f6revleri g\u00f6ster", "durum ne", "task status", "constructor", "__proto__", "toString",
];
const spaces = [" ", "  ", "\t", "\n", "\u00a0", "\ufeff", "\u0085", "\u2003", "\u200b", ", ", "! "];
const words = [
  "a", "a\ud800", "\udc00b", "\ud800", "\udbff\ud83d\ude00", "task_ab-1", "task_x\ud800", "please", "l\u00fctfen", "hemen", "now", "bunu",
  "for now", "\u{1F600}", "\u0130", "\u03a3\ud800", "older", ".", "!", "art\u0131k", "\u015fimdilik",
];
for (let i = 0; i < 3000; i++) {
  let text = next() < 0.2 ? pick(spaces) : "";
  text += pick(heads);
  for (let n = Math.floor(next() * 4); n > 0; n--) text += pick(spaces) + pick(words);
  if (next() < 0.2) text += pick(spaces);
  rec.case(`detect ${i}`, "detect", text, () => {
    const found = detectCommand(text) as unknown as Record<string, unknown>;
    return typeof found["command"] === "string" || found["type"] !== "command" ? found : { type: "member", args: found["args"] };
  });
}
rec.write();
