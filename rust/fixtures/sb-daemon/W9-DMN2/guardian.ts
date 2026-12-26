// Records scripted lives of the original real-tree guardian over invented projects: after each
// step its snapshot, what it asked of the task manager, the verifiers and the chat, and what it
// logged. Also the two pure readers of a verdict.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { compactCompileDetail, countCompileErrors, RealTreeGuardian } from "../../../../src/daemon/real-tree-guardian.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { BASE, advance, flush, install, now, pick, plain, seed } from "./clock.js";

type Json = Record<string, any>;
const rec = recorder("W9-DMN2");
const folder = mkdtempSync(join(tmpdir(), "sb-dmn2-"));
const logger: any = createLogger("debug", join(folder, "daemon.log"));
let logs: Json[] = [];
for (const transport of logger.transports) transport.silent = true;
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: Json) => {
    logs.push(Object.fromEntries(Object.entries(plain({ level, message, ...(meta ?? {}) })).sort(([a], [b]) => (a < b ? -1 : 1))));
  };
}

const rnd = random(seed(9201));
const chance = (p: number) => rnd() < p;

const MESSAGES = [
  "Assets/Game/Board.cs(12,8): error CS0101: The namespace already contains a definition for 'Board'",
  "Assets/Game/Score.cs(3,1): error CS1061: 'Score' does not contain a definition for 'Reset'",
  "Assets/Game/Score.cs(3,1):   error   CS1061: 'Score'  does not contain a definition for 'reset'",
  "Assets/Game/Tile.cs(7,7): warning CS0414: the field is assigned but never used",
  "Assets/Game/Tile.cs(9,7): warning CS0618: obsolete; this error is deliberate",
  "NullReferenceException: İstanbul ΟΔΟΣ 😀",
  "   ",
  "Assertion failed",
  "warning BC1234: x",
  "error NU1101: unable to find package",
];
const TYPES = ["error", "Error", "EXCEPTION", "assert", "warning", "Warning", "log", "", null, 7];

function payload(): string {
  const entries: unknown[] = [];
  const count = Math.floor(rnd() * (chance(0.06) ? 60 : 6));
  for (let i = 0; i < count; i++) {
    const message = chance(0.04) ? pick(rnd, [5, null, true, ["a", null, "b"], { a: 1 }, 1e21]) : pick(rnd, MESSAGES) + (chance(0.5) ? ` #${Math.floor(rnd() * 90)}` : "");
    entries.push(chance(0.03) ? pick(rnd, ["text", null, 3, []]) : { type: pick(rnd, TYPES), message });
  }
  if (chance(0.015)) entries.push({ type: "error", message: { toString: 1 } });
  const body: Json = { status: "failed", compile: { diagnostics: { entries } } };
  if (chance(0.6)) body.reason = pick(rnd, ["Headless compile failed with 2 error(s)", "", "Derleme başarısız", 4]);
  if (chance(0.4)) body.compileErrors = Math.floor(rnd() * 6);
  return JSON.stringify(body);
}

function detail(): string {
  switch (Math.floor(rnd() * 8)) {
    case 0: return payload();
    case 1: return `Headless compile failed with ${Math.floor(rnd() * 9)} error(s)\n` + pick(rnd, MESSAGES);
    case 2: return `${Math.floor(rnd() * 4)} errors found`;
    case 3: return "compile succeeded";
    case 4: return "x".repeat(pick(rnd, [299, 499, 1499])) + "😀 tail " + pick(rnd, MESSAGES);
    case 5: return `{"compileErrors": ${pick(rnd, ["3", "0", "9".repeat(320), "-1", "\"2\""])}}`;
    case 6: return pick(rnd, ["", "Connection lost", "[1,2]", "null", "{\"compile\":{\"diagnostics\":{\"entries\":{}}}}", "12ERRORS 4 errorstorm 6error(s)"]);
    default: return pick(rnd, MESSAGES);
  }
}

// The pure readers.
for (let i = 0; i < 300; i++) {
  const text = detail();
  rec.case(`compact ${i}`, "compact", { detail: text }, () => compactCompileDetail(text));
  rec.case(`count ${i}`, "count", { detail: text }, () => countCompileErrors(text) ?? null);
}

function verdict(): Json {
  const roll = rnd();
  if (roll < 0.1) return { throws: "Connection lost" };
  if (roll < 0.22) return { ok: true, ran: false, detail: pick(rnd, ["unity_verify_change is not registered — verification skipped", "bridge down " + "y".repeat(400)]) };
  if (roll < 0.5) return { ok: true, ...(chance(0.7) ? { ran: true } : {}), detail: "compile succeeded" };
  // A small pool, so that the same list comes back.
  return { ok: false, ran: true, detail: chance(0.6) ? pick(rnd, POOL) : detail() };
}
let POOL: string[] = [];

function world(index: number): Json {
  POOL = [detail(), detail(), "Headless compile failed with 3 error(s)", "Headless compile failed with 2 error(s)", "boom"];
  const options: Json = {
    play: chance(0.65),
    messenger: chance(0.85),
    ...(chance(0.5) ? { chatId: "chat-7" } : {}),
    intervalMs: pick(rnd, [420_007, 900_000 + 11, 61_003]),
    firstCheckDelayMs: 120_003,
    writeBackCheckDelayMs: 5_001,
  };
  const steps: Json[] = [];
  steps.push({ op: "verify", verdict: verdict() });
  if (chance(0.7)) steps.push({ op: "start" });
  const length = 30 + Math.floor(rnd() * 50);
  for (let i = 0; i < length; i++) {
    const roll = rnd();
    if (roll < 0.17) steps.push({ op: "verify", verdict: verdict() });
    else if (roll < 0.25) steps.push({ op: "playVerdict", verdict: pick(rnd, [{ ok: true, ran: true, detail: "PLAY-THROUGH OK" }, { ok: true, ran: false, detail: "unity_playthrough is not registered" }, { ok: false, ran: true, detail: "the session never ends" }, { ok: false, detail: "driver not registered " + "z".repeat(1600) + "😀" }, { throws: "the editor went away" }]) });
    else if (roll < 0.45) steps.push({ op: "tick", ignoreForeground: chance(0.25) });
    else if (roll < 0.55) steps.push({ op: "status", status: pick(rnd, ["pending", "pending", "planning", "executing", "completed", "failed", "blocked", "cancelled", "paused", "waiting_for_input", null]) });
    else if (roll < 0.78) steps.push({ op: "advance", ms: 1000 * pick(rnd, [1, 6, 130, 600, 660, 1300, 2760, 3600, 22_000]) });
    else if (roll < 0.86) steps.push({ op: "writeBack", source: `write-back of t${i}` });
    else if (roll < 0.9) steps.push({ op: "foreground", value: chance(0.5) });
    else if (roll < 0.93) steps.push({ op: "messengerFails", value: chance(0.5) });
    else if (roll < 0.95) steps.push({ op: "cancelThrows", value: chance(0.5) });
    else if (roll < 0.97) steps.push({ op: "stop" });
    else if (roll < 0.985) steps.push({ op: "start" });
    else steps.push({ op: "restart" });
  }
  return { options, steps, root: `/invented/project-${index}` };
}

async function run(spec: Json): Promise<Json[]> {
  install(BASE);
  let trace: Json[] = [];
  const tasks = new Map<string, Json>();
  let last: string | undefined;
  let foreground = false, fails = false, cancelThrows = false;
  let answer: Json = { ok: true, ran: true, detail: "compile succeeded" };
  let playAnswer: Json = { ok: true, ran: true, detail: "PLAY-THROUGH OK" };
  const taskManager: any = {
    submit: (chatId: string, channelType: string, prompt: string, options: Json) => {
      last = `task-${tasks.size + 1}`;
      tasks.set(last, { id: last, status: "pending" });
      trace.push({ submit: { chatId, channelType, prompt, options: plain(options) } });
      return tasks.get(last);
    },
    getStatus: (id: string) => { trace.push({ getStatus: id }); return tasks.get(id) ?? null; },
    cancel: (id: string) => {
      trace.push({ cancel: id });
      if (cancelThrows) throw new Error("already settled");
      const task = tasks.get(id);
      if (task) task.status = "cancelled";
    },
    hasActiveForegroundTasks: () => foreground,
  };
  const verifier = (kind: string, read: () => Json) => async (root: string) => {
    trace.push({ [kind]: root });
    const a = read();
    if (a.throws) throw new Error(a.throws);
    return plain(a) as any;
  };
  const make = () => new RealTreeGuardian({
    taskManager,
    projectRoot: spec.root,
    verify: verifier("verify", () => answer),
    ...(spec.options.play ? { play: verifier("play", () => playAnswer) } : {}),
    ...(spec.options.messenger ? { messenger: async (chatId: string, text: string) => { trace.push({ note: [chatId, text] }); if (fails) throw new Error("send failed"); } } : {}),
    ...(spec.options.chatId ? { chatId: spec.options.chatId } : {}),
    intervalMs: spec.options.intervalMs,
    firstCheckDelayMs: spec.options.firstCheckDelayMs,
    writeBackCheckDelayMs: spec.options.writeBackCheckDelayMs,
    now,
  });
  let guardian = make();
  const out: Json[] = [];
  for (const step of spec.steps) {
    trace = [];
    logs = [];
    let error: string | undefined;
    if (step.op === "verify") answer = step.verdict;
    else if (step.op === "playVerdict") playAnswer = step.verdict;
    else if (step.op === "start") guardian.start();
    else if (step.op === "stop") guardian.stop();
    else if (step.op === "restart") { guardian.stop(); guardian = make(); guardian.start(); }
    else if (step.op === "tick") await guardian.tick({ ignoreForeground: step.ignoreForeground }).catch((e) => { error = e.message; });
    else if (step.op === "status") { if (last) { if (step.status === null) tasks.delete(last); else tasks.set(last, { id: last, status: step.status }); } }
    else if (step.op === "advance") await advance(step.ms);
    else if (step.op === "writeBack") guardian.noteWriteBack(step.source);
    else if (step.op === "foreground") foreground = step.value;
    else if (step.op === "messengerFails") fails = step.value;
    else if (step.op === "cancelThrows") cancelThrows = step.value;
    await flush();
    out.push(plain({ trace, logs, snapshot: guardian.snapshot(), ...(error === undefined ? {} : { error }) }));
  }
  guardian.stop();
  return out;
}

// Lives that keep failing the same way: fix after fix, until the guardian escalates or recovers.
function grind(index: number): Json {
  const spec = world(index);
  const same = { ok: false, ran: true, detail: pick(rnd, ["boom", "the tree is red", "Headless compile failed with 3 error(s)", payload()]) };
  const failing = { ok: false, ran: true, detail: "the session never ends " + index };
  const playing = chance(0.5);
  spec.options.play = spec.options.play || playing;
  const steps: Json[] = [{ op: "verify", verdict: playing ? { ok: true, ran: true, detail: "compile succeeded" } : same }, { op: "playVerdict", verdict: failing }];
  for (let i = 0; i < 16; i++) {
    steps.push({ op: "tick", ignoreForeground: false });
    if (chance(0.15)) steps.push({ op: "writeBack", source: "grind" });
    steps.push({ op: "status", status: chance(0.8) ? "completed" : "failed" });
    steps.push({ op: "advance", ms: 1000 * pick(rnd, [660, 1300, 1300, 22_000]) });
    if (chance(0.08)) steps.push({ op: "verify", verdict: verdict() });
    if (chance(0.1)) steps.push({ op: "verify", verdict: same });
    if (playing && chance(0.12)) {
      steps.push({ op: "playVerdict", verdict: chance(0.5) ? { ok: true, ran: true, detail: "PLAY-THROUGH OK" } : failing });
      steps.push({ op: "writeBack", source: "grind play" });
    }
  }
  spec.steps = steps;
  return spec;
}

for (let i = 0; i < 90; i++) {
  const spec = i % 3 === 0 ? grind(i) : world(i);
  await rec.caseAsync(`world ${i}`, "world", spec, () => run(spec));
}
rmSync(folder, { recursive: true, force: true });
rec.write();
