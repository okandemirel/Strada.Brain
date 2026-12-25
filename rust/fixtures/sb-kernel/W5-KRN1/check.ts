// Cases apart from record.ts: callbacks that call back in, budgets that follow awaits, closes and
// revives that settle later, and text and numbers at the edges.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-kernel/W5-KRN1/check.ts \
//     rust/fixtures/sb-kernel/W5-KRN1/check.json
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { classifyFailure } from "../../../../src/agents/failure-classifier.js";
import { IterationHealthTracker } from "../../../../src/agents/iteration-health-tracker.js";
import { createBudget } from "../../../../src/agent-core/control/budget.js";
import { runBudget, withRunBudget } from "../../../../src/agent-core/control/budget-scope.js";
import { classifyToolError, guardExecute } from "../../../../src/agent-core/control/capability-guard.js";
import { CapabilityRegistry } from "../../../../src/agent-core/control/capability-registry.js";
import { createCancelToken } from "../../../../src/agent-core/control/cancel-token.js";
import { describeCancelReason } from "../../../../src/agent-core/control/cancel-reason.js";
import { FakeClock } from "../../../../src/agent-core/control/clock.js";
import { resolveRunBudgetPolicy } from "../../../../src/agent-core/control/policy.js";
import { openRunClock, type CallScope } from "../../../../src/agent-core/control/run-clock.js";
import { instinctScopeKey } from "../../../../src/agent-core/engine/instinct-scope.js";
import { createBoundedSink } from "../../../../src/agent-core/events/bounded-sink.js";
import { createAgentRunEventBus } from "../../../../src/agent-core/events/event-bus.js";
import { guardedSleep } from "../../../../src/agent-core/events/heartbeat-guard.js";

const seed = Number(process.env.SB_SEED ?? 7070);
const next = random(seed);
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));
pin({ now: 1_800_000_000_000, seed });
const rec = recorder("W5-KRN1");
const S = String;

function ticking(trace: string[], turns: number): Promise<void> {
  return new Promise((done) => {
    let n = 0;
    const tick = () => {
      trace.push(`t${n++}`);
      if (n < turns) void Promise.resolve().then(tick);
      else done();
    };
    void Promise.resolve().then(tick);
  });
}
const ticks = async (n: number) => { for (let i = 0; i < n; i++) await null; };
const macrotask = () => new Promise((r) => setImmediate(r));

// ─── the run clock, whose abort listeners call back into it ──────────────────
const ACTS = ["leave", "touch", "first", "enter", "dispose", "cancel", "leave-enter", "none"];
for (let c = 0; c < 200; c++) {
  const input = {
    hard: pick([Infinity, 700, 1500, 4000]),
    inactivity: pick([500, 2000]),
    onTask: pick(ACTS),
    steps: some(3 + int(9), () => ({
      op: pick(["enter", "enter", "advance", "advance", "touch", "first", "leave", "dispose", "cancel"]),
      act: pick(ACTS), first: pick([100, 500, Infinity]), stall: pick([50, 300, 1000]), hard: pick([400, 900, Infinity]), ms: pick([40, 100, 300, 500, 1000]),
    })),
  };
  rec.case(`reenter clock ${c}`, "clock", input, () => {
    const trace: string[] = [];
    const fake = new FakeClock(50);
    const run = openRunClock(fake, { mode: "delegate", taskHardMs: input.hard, taskInactivityMs: input.inactivity, callFirstResponseMs: 1, callStallMs: 1, callHardMs: 1, outputTokenCap: 1, costCapUsd: 1 });
    const calls: CallScope[] = [];
    const enter = (s: { act: string; first: number; stall: number; hard: number }) => {
      if (calls.length >= 10) return;
      const scope = run.enterCall({ firstResponseMs: s.first, stallMs: s.stall, hardMs: s.hard });
      const n = calls.push(scope);
      trace.push(`entered ${n}`);
      scope.token.onAbort((r) => { trace.push(`${n} ${describeCancelReason(r)} ${fake.now()}`); act(s.act, n); trace.push(`${n} heard`); });
    };
    const act = (what: string, n: number) => {
      const call = calls[n - 1];
      if (what === "leave") call?.leave();
      else if (what === "touch") call?.touch();
      else if (what === "first") call?.firstTokenSeen();
      else if (what === "enter") enter({ act: "leave", first: 100, stall: 50, hard: 400 });
      else if (what === "dispose") run.dispose();
      else if (what === "cancel") run.taskToken.cancel({ kind: "user-cancel" });
      else if (what === "leave-enter") { call?.leave(); enter({ act: "none", first: 200, stall: 50, hard: 400 }); }
    };
    run.taskToken.onAbort((r) => { trace.push(`task ${describeCancelReason(r)}`); act(input.onTask, calls.length); });
    for (const s of input.steps) {
      if (s.op === "enter") enter(s);
      else if (s.op === "advance") fake.advance(s.ms);
      else act(s.op, calls.length);
      trace.push(`= ${s.op} ${S(run.view.remainingTaskMs())} ${run.accumulatedSilentMs()} ${run.silenceCeilingExceeded()} ${run.hardTaskExpired()} ${fake.pendingTimers()} ${calls.map((x) => (x.token.reason ? describeCancelReason(x.token.reason) : "-")).join(";")}`);
    }
    return trace;
  });
}

// ─── the bounded sink, whose flush calls back into it ────────────────────────
const cap = () => S(runBudget()?.outputTokenCap() ?? "-");
for (let c = 0; c < 150; c++) {
  const input = {
    maxQueue: pick([1, 2, 512]),
    flushes: some(5, () => pick(["void", "gate", "deliver", "deliver-gate", "close", "close-gate", "throw"])),
    steps: some(3 + int(9), () => ({ op: pick(["deliver", "deliver", "deliver", "tick", "release", "close"]), kind: pick(["answer", "reasoning", "beat"]), text: pick(["a", "\ud83d", "\ude00"]), budget: pick([null, null, 1, 2]) })),
  };
  await rec.caseAsync(`reenter sink ${c}`, "sink", input, async () => {
    const trace: string[] = [];
    const gates: (() => void)[] = [];
    let calls = 0;
    let seq = 0;
    let inner = 0;
    const event = (kind: string, text: string) => (kind === "beat" ? { type: "heartbeat", source: "loop-yield", seq: ++seq, ts: 0, runId: "r" } : { type: "model.delta", channel: kind, text, seq: ++seq, ts: 0, runId: "r" }) as never;
    const close = () => { void Promise.resolve(sink.close!()).then(() => trace.push("closed")); };
    const sink = createBoundedSink({
      id: "s",
      maxQueue: input.maxQueue,
      flush: (batch) => {
        const how = input.flushes[calls++ % 5]!;
        trace.push(`flush ${how} in ${cap()}: ${batch.map((e) => `${e.seq}${e.type === "model.delta" ? e.text : ""}`).join(",")}`);
        if (how === "throw") throw new Error("no");
        if (how.startsWith("deliver") && inner++ < 6) { sink.deliver(event("answer", "i")); sink.deliver(event("beat", "")); sink.deliver(event("beat", "")); }
        if (how.startsWith("close")) close();
        trace.push("flushed");
        return how.endsWith("gate") ? new Promise<void>((r) => gates.push(r)) : undefined;
      },
    });
    const done = ticking(trace, 30);
    for (const s of input.steps) {
      if (s.op === "deliver") {
        const deliver = () => sink.deliver(event(s.kind, s.text));
        if (s.budget === null) deliver(); else withRunBudget(createBudget(s.budget, 1), deliver);
        trace.push("delivered");
      } else if (s.op === "tick") await null;
      else if (s.op === "release") gates.shift()?.();
      else close();
    }
    for (let i = 0; i < 8; i++) { gates.shift()?.(); await macrotask(); }
    await done;
    return trace;
  });
}

// ─── closing a bus over sinks that close later ───────────────────────────────
for (let c = 0; c < 80; c++) {
  const input = { sinks: some(int(5), () => ({ how: pick(["now", "ticks", "ticks", "reject", "void", "none"]), ticks: int(6) })), during: pick(["emit", "add", "close", "off"]), at: int(5) };
  await rec.caseAsync(`close ${c}`, "close", input, async () => {
    const trace: string[] = [];
    const bus = createAgentRunEventBus({ runId: "r", clock: new FakeClock(0) });
    const offs = input.sinks.map((s, i) => bus.addSink({
      id: `s${i}`,
      deliver: (e) => { trace.push(`${i} got ${e.seq}`); },
      ...(s.how === "none" ? {} : { close: () => {
        trace.push(`${i} closing ${bus.emit({ type: "heartbeat", source: "loop-yield" })}`);
        if (s.how === "void") return undefined;
        return (async () => { if (s.how !== "now") await ticks(s.ticks); trace.push(`${i} done`); if (s.how === "reject") throw new Error("no"); })();
      } }),
    }));
    bus.emit({ type: "heartbeat", source: "loop-yield" });
    const done = ticking(trace, 14);
    void bus.close().then(() => trace.push("closed"));
    trace.push("called");
    await ticks(input.at);
    if (input.during === "emit") trace.push(`emitted ${bus.emit({ type: "heartbeat", source: "loop-yield" })}`);
    else if (input.during === "add") bus.addSink({ id: "late", deliver: () => {}, close: () => { trace.push("late closing"); } });
    else if (input.during === "off") offs[0]?.();
    else void bus.close().then(() => trace.push("closed again"));
    await done;
    return trace;
  });
}

// ─── two guarded calls on one capability ─────────────────────────────────────
const MESSAGES = ["ECONNRESET", "plain", `${"y".repeat(112)}\ud83d\ude00 fetch failed`, "SOC\u212aET HANG UP", "socket\u00a0hang up"];
type GuardCall = { adapter: string; revive: number; run: string; ticks: number; message: string };
async function guardPair(input: { failures: number; cool: number; gap: number; calls: GuardCall[] }) {
  const trace: string[] = [];
  const clock = new FakeClock(0);
  const reg = new CapabilityRegistry(clock);
  for (let i = 0; i < input.failures; i++) reg.recordFailure("cap", "seed");
  clock.advance(input.cool);
  const state = () => { const s = reg.getState("cap")!; return `${s.status} ${s.consecutiveFailures} ${s.cooldownUntil} ${s.downEpisodes}`; };
  const done = ticking(trace, 24);
  const begin = (s: GuardCall, n: number) => {
    void guardExecute({
      registry: reg,
      capabilityId: "cap",
      ...(s.adapter === "none" ? {} : { adapter: { capabilityId: "cap", revive: async () => { trace.push(`${n} revive`); await ticks(s.revive); if (s.adapter === "reject") throw new Error("no"); return s.adapter === "true"; } } }),
      emitHeartbeat: () => { trace.push(`${n} beat ${state()}`); },
      run: async () => { trace.push(`${n} run ${state()}`); await ticks(s.ticks); if (s.run === "error") throw new TypeError(s.message); if (s.run === "string") throw s.message; return n; },
    }).then(
      (r) => { trace.push(r.kind === "ok" ? `${n} ok ${state()}` : `${n} blocked ${r.blocked.reason} ${state()}`); },
      (e: unknown) => { trace.push(`${n} threw ${e instanceof Error ? e.message : S(e)} ${state()}`); },
    );
  };
  begin(input.calls[0]!, 1);
  await ticks(input.gap);
  begin(input.calls[1]!, 2);
  await done;
  return { trace, error: reg.getState("cap")!.lastError };
}
for (let c = 0; c < 150; c++) {
  const call = () => ({ adapter: pick(["none", "true", "true", "false", "reject"]), revive: int(4), run: pick(["ok", "ok", "error", "string"]), ticks: int(4), message: pick(MESSAGES) });
  const input = { failures: pick([4, 5, 6]), cool: pick([0, 0, 119_999, 120_000]), gap: int(5), calls: [call(), call()] };
  await rec.caseAsync(`guard pair ${c}`, "guard", input, () => guardPair(input));
}
// A text cut inside a surrogate pair: at 120 units in what the caller is told, at 200 in the registry.
for (const run of ["error", "string"]) {
  for (const cut of [120, 200]) {
    for (const off of [-1, 0, 1]) {
      const prefix = run === "error" ? "TypeError: ".length : 0;
      const message = `fetch failed ${"y".repeat(cut - 1 - prefix - 13 + off)}\ud83d\ude00 end`;
      const s = { adapter: "none", revive: 0, run, ticks: 0, message };
      const input = { failures: 4, cool: 0, gap: 3, calls: [s, s] };
      await rec.caseAsync(`guard cut ${run} ${cut} ${off}`, "guard", input, () => guardPair(input));
    }
  }
}
for (const [i, message] of MESSAGES.entries()) {
  rec.case(`transport ${i}`, "transport", { message }, () => [classifyToolError(message), classifyToolError(new Error(message))]);
}

// ─── the run's budget along a chain of awaits ────────────────────────────────
await rec.caseAsync("budget chains", "chains", null, async () => {
  const trace: string[] = [];
  const say = (what: string) => trace.push(`${what} ${cap()}`);
  const [a, b] = [createBudget(1, 1), createBudget(2, 1)];
  const chain = async (name: string) => {
    say(`${name}0`);
    await null;
    say(`${name}1`);
    void (async () => { await ticks(4); say(`${name} detached`); await macrotask(); say(`${name} detached later`); })();
    await withRunBudget(null, async () => { say(`${name} null`); await null; say(`${name} null later`); });
    say(`${name}2`);
    runBudget()?.debit({ inputTokens: 1, outputTokens: 1, costUsd: 0.25 });
    await macrotask();
    say(`${name}3`);
    return name;
  };
  const both = [withRunBudget(a, () => chain("a")), withRunBudget(b, () => chain("b"))];
  say("outside");
  trace.push(...(await Promise.all(both)));
  say("after");
  // A sleep woken from another chain goes on in its own.
  const clock = new FakeClock(0);
  const token = createCancelToken();
  const bus = createAgentRunEventBus({ runId: "r", clock });
  bus.addSink({ id: "s", deliver: () => { say("beat"); } });
  const asleep = withRunBudget(a, async () => { await guardedSleep(bus, clock, 10, { type: "heartbeat", source: "loop-yield" }, token); say("woke"); });
  withRunBudget(b, () => token.cancel({ kind: "user-cancel" }));
  await asleep;
  trace.push([a.remainingCostUsd(), b.remainingCostUsd(), a.spentOutputTokens()].join(" "));
  return trace;
});

// ─── text and numbers at the edges ───────────────────────────────────────────
for (const steps of ["FSSSSSSS", "SSSFFFFF", "FFFSSSSS", "FFFFFFFSSSSSSSSSS", "FSSSSSS", "FFSSSS", "SFFFFF", "SSFFFFF", "S"]) {
  rec.case(`summary ${steps}`, "summary", { steps }, () => {
    const tracker = new IterationHealthTracker(0);
    let last = "-";
    for (const s of steps) {
      if (s === "S") { tracker.recordSuccess(); continue; }
      const a = tracker.recordFailure("p");
      last = a.kind === "abort" ? a.reason : `${a.kind} ${a.backoffMs}`;
    }
    return [last, tracker.buildHealthSummary() ?? "-"];
  });
}
const NUMBERS = [1e-7, -0, 0, 1e21, 2 ** 53, 123456789.125, 5e-324, 0.1 + 0.2, -1e-7, Infinity, NaN];
for (const [i, a] of NUMBERS.entries()) {
  for (const [j, b] of NUMBERS.entries()) {
    const s = { streamInitialTimeoutMs: a, streamStallTimeoutMs: b, providerFirstResponseMs: b, taskInactivityMs: a, minInactivityOverStreamRatio: NUMBERS[(i + j) % NUMBERS.length]!, outputTokenCap: a, costCapUsd: b };
    rec.case(`numbers ${i} ${j}`, "numbers", s, () => {
      const { policy, warnings } = resolveRunBudgetPolicy("interactive", s);
      return [...warnings, ...[policy.taskHardMs, policy.taskInactivityMs, policy.callFirstResponseMs, policy.callStallMs, policy.callHardMs, policy.outputTokenCap].map((x) => (Object.is(x, -0) ? "-0" : S(x)))];
    });
  }
}
for (const [i, summary] of ["a\u017f\u017fert", "a\u017fsert", "FA\u0131L", "fa\u0130l", "fail", "cs1234 msb1", "CS123 MSB1", "expected\rACTUAL", "expected x\u2029actual", "expected \ud83d actual", "NOT\u00a0FOUND", "xEnoentx", "nullreference", "CS\uff11\uff12\uff13\uff14"].entries()) {
  rec.case(`failure ${i}`, "failure", { summary }, () => classifyFailure({ toolName: "t", success: false, summary, timestamp: 0 }).type);
}
for (const [i, run] of ["\u00a0r", "\u3000r\u2028", "\u200br", "\u180er", "\u2029", "\u000b\u000c", "\u200b", "\u0085r", "\u202f\u205fr\u1680"].entries()) {
  rec.case(`trim ${i}`, "trim", { run }, () => instinctScopeKey("chat", run));
}
rec.write();
