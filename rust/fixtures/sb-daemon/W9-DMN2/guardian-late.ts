// Records more lives of the original real-tree guardian: verifiers and chats that answer late or
// reject late, looks that overlap, a task manager that throws, the default delays, and the order
// of all of it within one turn. Also the two pure readers over odder payloads.
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { compactCompileDetail, countCompileErrors, RealTreeGuardian } from "../../../../src/daemon/real-tree-guardian.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { BASE, advance, flush, install, now, pick, plain, seed } from "./clock.js";

type Json = Record<string, any>;
const rec = recorder("W9-DMN2");
const scale = Number(process.env.SB_SEED ?? 0) ? 8 : 1;
const folder = mkdtempSync(join(tmpdir(), "sb-dmn2-"));
const logger: any = createLogger("debug", join(folder, "daemon.log"));
let logs: Json[] = [];
let trace: Json[] = [];
for (const transport of logger.transports) transport.silent = true;
for (const level of ["debug", "info", "warn", "error"]) {
  logger[level] = (message: string, meta?: Json) => {
    logs.push(Object.fromEntries(Object.entries(plain({ level, message, ...(meta ?? {}) })).sort(([a], [b]) => (a < b ? -1 : 1))));
  };
}
const rnd = random(seed(9301));
const chance = (p: number) => rnd() < p;
const n = (max: number) => Math.floor(rnd() * max);

const BITS = ["error", "ERROR", " ", "\u00a0", "\ufeff", "\n", "CS0101", "cs12345", "NU1101", "BC30001", "warning", "Warning\u2003", "ſ", "K", "İ", "Σ", "ΑΣ", "\ud83d", "\ude00", "😀", "error(s)", "3", "12 ", "٣", ":", "\"compileErrors\"", "terror", "_error", "é", "\u0085", "\u180e", "errors"];
const phrase = () => Array.from({ length: 1 + n(7) }, () => pick(rnd, BITS)).join(chance(0.6) ? " " : "");
const ODD = [[], [[]], [[1, [2, null]], "x"], {}, { toString: null }, { valueOf: 1 }, [{ toString: 1 }], [{}], -0, 1e-7, 0.1, 123456789012345680000, false, "", [null], { message: "error CS0001" }];

function entry(): unknown {
  if (chance(0.06)) return pick(rnd, [null, 0, "error CS0001: x", [], ["error"], true]);
  const out: Json = {};
  if (chance(0.92)) out.message = chance(0.12) ? pick(rnd, ODD) : phrase();
  if (chance(0.85)) out.type = chance(0.08) ? pick(rnd, ODD) : pick(rnd, ["error", "ERROR", "warning", "WARNİNG", "Exception", "assert ", "log", ["error"], [["warning"]]]);
  return out;
}
function detail(): string {
  const roll = rnd();
  if (roll < 0.2) return phrase();
  if (roll < 0.3) return pick(rnd, ["", " ", "\ufeff{}", "{\"compile\":[]}", "{\"compile\":{\"diagnostics\":[]}}", "{\"compile\":null}", "\"compile\"", "7", "{\"compile\":{\"diagnostics\":{\"entries\":[{\"type\":\"error\",\"message\":\"a\"}],\"entries\":[]}}}", "{\"__proto__\":{\"compile\":{}}}", "{\"compile\":{\"diagnostics\":{\"entries\":[{\"__proto__\":{\"message\":\"error CS0001\"},\"type\":\"error\"}]}}}", "{\"compileErrors\" :\n 007}", "{'compile':1}", "[1,]"]);
  const body: Json = { compile: { diagnostics: { entries: Array.from({ length: n(chance(0.15) ? 70 : 7) }, entry) } } };
  if (chance(0.5)) body.reason = pick(rnd, ["", phrase(), null, ["r"], 3]);
  if (chance(0.3)) body.compileErrors = pick(rnd, [0, 1, 4, "4", null, 2.5]);
  const spaced = JSON.stringify(body, null, pick(rnd, [0, 1, "\t"]) as any);
  return chance(0.03) ? spaced + "," : spaced;
}
for (let i = 0; i < 120 * scale; i++) {
  const text = detail();
  rec.case(`compact ${i}`, "compact", { detail: text }, () => compactCompileDetail(text));
  rec.case(`count ${i}`, "count", { detail: text }, () => countCompileErrors(text) ?? null);
}

// ---- lives. `delay` is how late an answer comes: 0 at once, below 0 that many turns of the
// microtask queue, above 0 that many milliseconds.
const DELAYS = [0, 0, -1, -2, -5, 137, 1_013, 61_007, 700_001];
let POOL: string[] = [];
function verdict(red: number): Json {
  const roll = rnd();
  const delay = pick(rnd, DELAYS);
  if (roll < 0.08) return { throws: pick(rnd, ["", "Connection lost", "é".repeat(400)]), delay };
  if (roll < 0.2) return { ok: chance(0.5), ran: false, detail: pick(rnd, ["bridge down", "", "x".repeat(299) + "😀"]), delay };
  if (roll < 1 - red) return { ok: true, ...(chance(0.5) ? { ran: true } : {}), detail: "compile succeeded", delay };
  return { ok: false, ...(chance(0.5) ? { ran: true } : {}), detail: pick(rnd, POOL), delay };
}
function world(index: number): Json {
  POOL = [detail(), detail(), "3 error(s)", "2 errors", "5 errors in \ud83d", "boom"];
  const red = pick(rnd, [0.2, 0.5, 0.75]);
  const options: Json = {
    play: chance(0.75),
    messenger: chance(0.85),
    ...(chance(0.4) ? { chatId: pick(rnd, ["chat-7", ""]) } : {}),
    ...(chance(0.5) ? { intervalMs: pick(rnd, [420_007, 61_003, 90_001.5]) } : {}),
    ...(chance(0.4) ? { firstCheckDelayMs: pick(rnd, [0, 119]) } : {}),
    ...(chance(0.4) ? { writeBackCheckDelayMs: pick(rnd, [0, 307]) } : {}),
  };
  const steps: Json[] = chance(0.6) ? [{ op: "start" }] : [];
  const length = 40 + n(50);
  for (let i = 0; i < length; i++) {
    const roll = rnd();
    if (roll < 0.14) steps.push({ op: "verify", verdict: verdict(red) });
    else if (roll < 0.22) steps.push({ op: "playVerdict", verdict: verdict(0.6) });
    else if (roll < 0.44) steps.push({ op: "looks", ignore: Array.from({ length: 1 + n(3) }, () => chance(0.6)), turns: n(5), ...(chance(0.3) ? { status: pick(rnd, ["executing", "pending", "completed", "failed"]) } : {}) });
    else if (roll < 0.55) steps.push({ op: "status", status: pick(rnd, ["pending", "pending", "pending", "planning", "executing", "completed", "failed", "blocked", "cancelled", "paused", "waiting_for_input", null]) });
    else if (roll < 0.8) steps.push({ op: "advance", ms: pick(rnd, [100, 1_009, 6_011, 130_003, 601_019, 1_260_007, 2_760_011, 3_600_013, 21_600_011]) });
    else if (roll < 0.86) steps.push({ op: "writeBack", source: phrase().toWellFormed() });
    else if (roll < 0.89) steps.push({ op: "foreground", value: chance(0.4) });
    else if (roll < 0.92) steps.push({ op: "messengerFails", value: chance(0.5) });
    else if (roll < 0.94) steps.push({ op: "messengerDelay", value: pick(rnd, DELAYS) });
    else if (roll < 0.95) steps.push({ op: "cancelThrows", value: chance(0.5) });
    else if (roll < 0.97) steps.push({ op: "managerThrows", value: pick(rnd, ["submit", "getStatus", "foreground", "", "", ""]) });
    else if (roll < 0.98) steps.push({ op: "stop" });
    else if (roll < 0.99) steps.push({ op: "start" });
    else steps.push({ op: "restart" });
  }
  return { late: true, options, steps, root: `/invented/ağaç-${index}` };
}
async function wait(delay: number) {
  if (delay < 0) for (let i = 0; i < -delay; i++) await null;
  else if (delay > 0) await new Promise<void>((resolve) => { setTimeout(resolve, delay); });
}
async function run(spec: Json): Promise<Json[]> {
  install(BASE);
  trace = [];
  const tasks = new Map<string, Json>();
  let last: string | undefined;
  let foreground = false, fails = false, cancelThrows = false, throwing = "", noteDelay = 0;
  let answer: Json = { ok: true, ran: true, detail: "compile succeeded" };
  let playAnswer: Json = { ok: true, ran: true, detail: "PLAY-THROUGH OK" };
  const guard = (kind: string) => { if (throwing === kind) throw new Error(`${kind} refused`); };
  const taskManager: any = {
    submit: (chatId: string, channelType: string, prompt: string, options: Json) => {
      guard("submit");
      last = `task-${tasks.size + 1}`;
      tasks.set(last, { id: last, status: "pending" });
      trace.push({ submit: { chatId, channelType, prompt: prompt.toWellFormed(), options: plain(options) } });
      return tasks.get(last);
    },
    getStatus: (id: string) => { trace.push({ getStatus: id }); guard("getStatus"); return tasks.get(id) ?? null; },
    cancel: (id: string) => {
      trace.push({ cancel: id });
      if (cancelThrows) throw new Error("already settled");
      const task = tasks.get(id);
      if (task) task.status = "cancelled";
    },
    hasActiveForegroundTasks: () => { guard("foreground"); return foreground; },
  };
  const verifier = (kind: string, read: () => Json) => async (root: string) => {
    trace.push({ [kind]: root });
    const { delay = 0, throws, ...rest } = read();
    await wait(delay);
    if (throws !== undefined) throw new Error(throws);
    return rest as any;
  };
  const o = spec.options;
  const make = () => new RealTreeGuardian({
    taskManager,
    projectRoot: spec.root,
    verify: verifier("verify", () => answer),
    ...(o.play ? { play: verifier("play", () => playAnswer) } : {}),
    ...(o.messenger ? { messenger: async (chatId: string, text: string) => { trace.push({ note: [chatId, text] }); const bad = fails; await wait(noteDelay); if (bad) throw new Error("send failed"); } } : {}),
    chatId: o.chatId,
    intervalMs: o.intervalMs,
    firstCheckDelayMs: o.firstCheckDelayMs,
    writeBackCheckDelayMs: o.writeBackCheckDelayMs,
    now,
  });
  let guardian = make();
  const setStatus = (status: string | null) => { if (last) { if (status === null) tasks.delete(last); else tasks.set(last, { id: last, status }); } };
  const out: Json[] = [];
  for (const step of spec.steps) {
    trace = [];
    logs = [];
    if (step.op === "verify") answer = step.verdict;
    else if (step.op === "playVerdict") playAnswer = step.verdict;
    else if (step.op === "start") guardian.start();
    else if (step.op === "stop") guardian.stop();
    else if (step.op === "restart") { guardian.stop(); guardian = make(); guardian.start(); }
    else if (step.op === "looks") {
      const at = guardian;
      const seen = trace;
      void (async () => { for (let k = 0; k < 12; k++) { await null; trace.push({ turn: k }); } })();
      for (const [k, ignoreForeground] of step.ignore.entries()) {
        void at.tick({ ignoreForeground }).then(() => { trace.push({ looked: k }); }, (e) => { trace.push({ looked: k, error: e.message }); });
      }
      for (let k = 0; k < step.turns; k++) await null;
      seen.push({ snapshot: at.snapshot().lastVerdict });
      if (step.status) setStatus(step.status);
    } else if (step.op === "status") setStatus(step.status);
    else if (step.op === "advance") await advance(step.ms);
    else if (step.op === "writeBack") guardian.noteWriteBack(step.source);
    else if (step.op === "foreground") foreground = step.value;
    else if (step.op === "messengerFails") fails = step.value;
    else if (step.op === "messengerDelay") noteDelay = step.value;
    else if (step.op === "cancelThrows") cancelThrows = step.value;
    else if (step.op === "managerThrows") throwing = step.value;
    await flush();
    out.push(plain({ trace, logs, snapshot: guardian.snapshot() }));
  }
  guardian.stop();
  return out;
}
for (let i = 0; i < 25 * scale; i++) {
  const spec = world(i);
  await rec.caseAsync(`late ${i}`, "world", spec, () => run(spec));
}
rmSync(folder, { recursive: true, force: true });
rec.write();
