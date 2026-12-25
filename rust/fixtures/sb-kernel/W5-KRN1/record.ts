// Records unit W5-KRN1 at its public surface: results, thrown messages, log lines, and the order of
// every call into a collaborator, with microtask ticks in between where an await is involved.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-kernel/W5-KRN1/record.ts \
//     rust/fixtures/sb-kernel/W5-KRN1/cases.json
//
// `SB_SEED` draws other scripts; `heldout.json` was made with one after the port.
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pin, random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { AgentPhase } from "../../../../src/agents/agent-state.js";
import { classifyFailure, shouldForceReplan } from "../../../../src/agents/failure-classifier.js";
import { IterationHealthTracker } from "../../../../src/agents/iteration-health-tracker.js";
import { createBudget, createChildBudgetPool, type Budget } from "../../../../src/agent-core/control/budget.js";
import { debitRunBudget, runBudget, toBudgetUsage, withRunBudget } from "../../../../src/agent-core/control/budget-scope.js";
import { capabilityForTool, seedCapabilities } from "../../../../src/agent-core/control/capability-bindings.js";
import { classifyToolError, guardExecute } from "../../../../src/agent-core/control/capability-guard.js";
import { buildBlocked, CapabilityRegistry, formatBlocked } from "../../../../src/agent-core/control/capability-registry.js";
import { createCancelToken } from "../../../../src/agent-core/control/cancel-token.js";
import { describeCancelReason, type CancelReason } from "../../../../src/agent-core/control/cancel-reason.js";
import { FakeClock, type Clock } from "../../../../src/agent-core/control/clock.js";
import { createControlPlane } from "../../../../src/agent-core/control/control-plane.js";
import { createFailureLedger, type RunVerdict } from "../../../../src/agent-core/control/failure-ledger.js";
import { IterationHealthCoreAdapter } from "../../../../src/agent-core/control/iteration-health-core-adapter.js";
import { resolveRunBudgetPolicy, type RunMode } from "../../../../src/agent-core/control/policy.js";
import { openRunClock, type CallScope } from "../../../../src/agent-core/control/run-clock.js";
import { mapVerdictToLoopAction } from "../../../../src/agent-core/control/verdict-loop-action.js";
import { instinctScopeKey, instinctUserIdOf } from "../../../../src/agent-core/engine/instinct-scope.js";
import { allCallsRun, buildPhaseWriteNotice, splitCallsByPhase, toolNamesRunnableIn } from "../../../../src/agent-core/engine/phase-write-access.js";
import { createBoundedSink } from "../../../../src/agent-core/events/bounded-sink.js";
import { createAgentRunEventBus, type AgentRunEventBus } from "../../../../src/agent-core/events/event-bus.js";
import { assertEmittedSince, guardedSleep } from "../../../../src/agent-core/events/heartbeat-guard.js";
import { createLearningBridgeSink } from "../../../../src/agent-core/events/learning-bridge.js";
import { createLogger, getLogRingBuffer } from "../../../../src/utils/logger.js";

const seed = Number(process.env.SB_SEED ?? 20260301);
const next = random(seed);
const int = (n: number) => Math.floor(next() * n);
const pick = <T>(items: readonly T[]): T => items[int(items.length)]!;
const chance = (p: number) => next() < p;
const some = <T>(n: number, make: (i: number) => T): T[] => Array.from({ length: n }, (_, i) => make(i));

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "krn1.log"));
let logged = getLogRingBuffer().length;
/** The log lines since the last call. */
function logs(): string[] {
  const all = getLogRingBuffer();
  const fresh = all.slice(logged);
  logged = all.length;
  return fresh.map((e) => `${e.level}|${e.message}|${JSON.stringify(e.meta ?? {})}`);
}

const rec = recorder("W5-KRN1");
const S = String;

const REASONS: (CancelReason | null)[] = [
  null,
  { kind: "user-cancel" },
  { kind: "task-winddown" },
  { kind: "first-success-satisfied" },
  { kind: "provider-stall", scope: "call" },
  { kind: "hard-timeout", scope: "task" },
  { kind: "task-inactivity" },
  { kind: "budget-exhausted", resource: "cost" },
  { kind: "verdict-stop", cause: "loop-detected" },
  { kind: "parent-cancelled", rootCause: { kind: "hard-timeout", scope: "call" } },
];
const reasonAt = (i: number) => REASONS[i] ?? null;
const reasonText = (r: CancelReason | null) => (r ? describeCancelReason(r) : "-");

function verdictText(v: RunVerdict): string {
  switch (v.decision) {
    case "stop": return `stop ${describeCancelReason(v.reason)} ${v.finalize}`;
    case "retry": return `retry ${v.backoffMs} ${v.guidance}`;
    case "ask_user": return `ask_user ${v.backoffMs} ${v.reason}`;
    case "done": return `done ${v.finalize}`;
    default: return v.decision;
  }
}

// ─── the verdict table ───────────────────────────────────────────────────────
for (const reason of [0, 1, 4]) {
  for (const hard of [false, true]) {
    for (const resource of [false, "tokens", "cost"] as const) {
      for (const inactive of [false, true]) {
        for (let health = 0; health < 8; health++) {
          const input = { reason, hard, scope: chance(0.5) ? "task" : "call", resource, inactive, abort: !!(health & 1), ask: !!(health & 2), consecutive: health & 4 ? 2 : 0 };
          rec.case(`verdict ${reason} ${hard} ${resource} ${inactive} ${health}`, "verdict", input, () =>
            some(16, (bits) => {
              const calls: string[] = [];
              const note = <T>(name: string, value: T) => (calls.push(name), value);
              const ledger = createFailureLedger({
                recordSuccess: () => note("ok", undefined),
                recordFailure: () => note("fail", undefined),
                shouldAbort: () => note("abort?", input.abort),
                shouldAskUser: () => note("ask?", input.ask),
                backoffMs: () => note("backoff", 1234),
                get consecutive() { return note("consecutive", input.consecutive); },
                statusLevel: "x",
                failureRate: 0,
              });
              const v = ledger.verdict({
                taskCancelReason: reasonAt(reason),
                hardTimeoutBlown: hard,
                hardTimeoutScope: input.scope as "task",
                resourceExhausted: resource,
                taskInactivityExceeded: inactive,
                lastStepFailed: !!(bits & 1),
                modelProposedDone: !!(bits & 2),
                reflectionWantsExtend: !!(bits & 4),
                loopDetectionBlocked: !!(bits & 8),
              });
              ledger.recordSuccess("p", bits & 1 ? "real" : "probe");
              ledger.recordFailure("p", !!(bits & 2));
              const actions = (["break", "return"] as const).map((c) => {
                const a = mapVerdictToLoopAction(v, c);
                return `${a.control}/${a.backoffMs}`;
              });
              return `${verdictText(v)} | ${actions.join(" ")} | ${calls.join(",")}`;
            }),
          );
        }
      }
    }
  }
}

// ─── policy ──────────────────────────────────────────────────────────────────
const MS = [0, 1, 90_000, 100_000, 200_000, 300_000, 600_000, 1_800_000, 2_000_000, 1234.5, 0.1, 1e21, Infinity, NaN, -5];
for (let i = 0; i < 150; i++) {
  const input = {
    mode: pick(["interactive", "background", "supervisor-node", "delegate"]) as RunMode,
    seed: {
      streamInitialTimeoutMs: pick(MS), streamStallTimeoutMs: pick(MS), providerFirstResponseMs: pick(MS), taskInactivityMs: pick(MS),
      minInactivityOverStreamRatio: pick([2, 3, 0.5, 1.1, NaN]), outputTokenCap: pick([0, 1000, Infinity]), costCapUsd: pick([0, 2.5, Infinity, NaN]),
      ...(chance(0.3) ? { taskHardMs: pick(MS) } : {}),
    },
  };
  rec.case(`policy ${i}`, "policy", input, () => resolveRunBudgetPolicy(input.mode, input.seed));
}

// ─── the run clock table ─────────────────────────────────────────────────────
const WINDOWS = [0, 100, 500, 1000, 5000, Infinity, NaN, -1, 250.5];
for (let c = 0; c < 200; c++) {
  const policy = {
    mode: "background" as const, taskHardMs: pick([Infinity, 0, 700, 3000, 10_000, NaN]), taskInactivityMs: pick([0, 500, 2000, Infinity]),
    callFirstResponseMs: 1, callStallMs: 1, callHardMs: 1, outputTokenCap: 1, costCapUsd: 1,
  };
  const start = pick([0, 1000]);
  const steps = some(2 + int(14), () => {
    const op = pick(["enter", "enter", "first", "touch", "leave", "advance", "advance", "advance", "dispose", "cancel", "child", "view"]);
    return { op, call: int(4), ms: pick([0, 1, 99, 100, 101, 250, 499, 500, 501, 800, 1000, 3000, 6000]), first: pick(WINDOWS), stall: pick(WINDOWS), hard: pick(WINDOWS), reason: 1 + int(9) };
  });
  rec.case(`clock ${c}`, "clock", { policy, start, steps }, () => {
    const fake = new FakeClock(start);
    const trace: string[] = [];
    const ids = new Map<object, number>();
    let armed = 0;
    const clock: Clock = {
      now: () => (trace.push("now"), fake.now()),
      setTimer: (ms, cb) => {
        const n = ++armed;
        trace.push(`set#${n} ${S(ms)}`);
        const handle = fake.setTimer(ms, () => { trace.push(`fire#${n}`); cb(); });
        ids.set(handle, n);
        return handle;
      },
      clearTimer: (h) => { trace.push(`clear#${ids.get(h)}`); fake.clearTimer(h); },
    };
    const run = openRunClock(clock, policy);
    const calls: CallScope[] = [];
    run.taskToken.onAbort((r) => { trace.push(`task aborted ${describeCancelReason(r)}`); });
    for (const step of steps) {
      const call = calls.length ? calls[step.call % calls.length] : undefined;
      if (step.op === "enter") {
        const scope = run.enterCall({ firstResponseMs: step.first, stallMs: step.stall, hardMs: step.hard });
        const n = calls.push(scope);
        scope.token.onAbort((r) => { trace.push(`call${n} aborted ${describeCancelReason(r)}`); });
      } else if (step.op === "first") call?.firstTokenSeen();
      else if (step.op === "touch") call?.touch();
      else if (step.op === "leave") call?.leave();
      else if (step.op === "advance") fake.advance(step.ms);
      else if (step.op === "dispose") run.dispose();
      else if (step.op === "cancel") run.taskToken.cancel(reasonAt(step.reason)!);
      else if (step.op === "child") call?.token.cancel(reasonAt(step.reason)!);
      else trace.push(`view ${S(run.view.now())} ${S(run.view.remainingTaskMs())}`);
      const silent = run.accumulatedSilentMs();
      trace.push(`= ${step.op} rem=${S(run.remainingTaskMs())} silent=${S(silent)} over=${run.silenceCeilingExceeded()} expired=${run.hardTaskExpired()} task=${reasonText(run.taskToken.reason)} calls=${calls.map((s) => reasonText(s.token.reason)).join(";")} pending=${fake.pendingTimers()}`);
    }
    return trace;
  });
}

// ─── budgets ─────────────────────────────────────────────────────────────────
const AMOUNTS = [0, 1, 7, 100, 1000, 0.1, 0.25, 1 / 3, -5, -0, Infinity, NaN];
const budgetText = (b: Budget) => [b.remainingOutputTokens(), b.remainingCostUsd(), b.outputTokenCap(), b.spentOutputTokens(), b.inputTokensSeen()].map(S).join(" ");
for (let c = 0; c < 150; c++) {
  const cap = pick([0, 100, 1000, Infinity, NaN]);
  const cost = pick([0, 1, 10, Infinity, NaN, 0.3]);
  const slots = pick([0, 1, 2, 3, 2.7, -1, NaN, Infinity]);
  const steps = some(3 + int(12), () => ({ op: pick(["debit", "debit", "raise", "carve", "open", "open", "close", "child"]), at: int(5), a: pick(AMOUNTS), b: pick(AMOUNTS), c: chance(0.2) ? null : pick(AMOUNTS) }));
  rec.case(`budget ${c}`, "budget", { cap, cost, slots, steps }, () => {
    const parent = createBudget(cap, cost);
    const pool = createChildBudgetPool(parent, slots);
    const children: ReturnType<typeof pool.open>[] = [];
    return steps.map((s) => {
      let out = s.op;
      const usage = { inputTokens: s.a, outputTokens: s.b, ...(s.c === null ? {} : { costUsd: s.c }) };
      const child = children.length ? children[s.at % children.length] : undefined;
      if (s.op === "debit") parent.debit(usage);
      else if (s.op === "raise") out += ` ${parent.raiseOutputCap(s.a)}`;
      else if (s.op === "carve") { const x = parent.carveChild(s.a, s.b); out += ` ${S(x.outputTokens)} ${S(x.costUsd)}`; }
      else if (s.op === "open") { const x = pool.open(); children.push(x); out += ` ${S(x.childBudget.slice.outputTokens)} ${S(x.childBudget.slice.costUsd)}`; }
      else if (s.op === "close") child?.close();
      else child?.childBudget.parent.debit(usage);
      return `${out} | ${budgetText(parent)} | ${children.map((x) => budgetText(x.childBudget.parent)).join(" / ")}`;
    });
  });
}

// ─── the run budget scope ────────────────────────────────────────────────────
const PROVIDERS = ["claude", "openai", "opencode", "ollama", "kimi", "unknown-x", "gemini"];
const MODELS = [undefined, "claude-sonnet-5", "some-model:free", "x-free", "gpt-5"];
const COUNTS = [0, 1, 5000, 1_000_000, -3];
for (let c = 0; c < 80; c++) {
  const usage = chance(0.15) ? undefined : {
    inputTokens: pick(COUNTS), outputTokens: pick(COUNTS), totalTokens: 0,
    ...(chance(0.3) ? { cacheReadInputTokens: pick(COUNTS) } : {}), ...(chance(0.3) ? { cacheCreationInputTokens: pick(COUNTS) } : {}),
  };
  const input = { usage: usage ?? null, provider: pick(PROVIDERS), model: pick(MODELS) ?? null, scope: pick(["none", "budget", "null", "nested"]) };
  rec.case(`debit ${c}`, "debit", input, () => {
    const budget = createBudget(1_000_000, 10);
    const call = () => debitRunBudget(usage, input.provider, input.model ?? undefined);
    if (input.scope === "none") call();
    else if (input.scope === "budget") withRunBudget(budget, call);
    else if (input.scope === "null") withRunBudget(budget, () => withRunBudget(null, call));
    else withRunBudget(createBudget(1, 1), () => withRunBudget(budget, call));
    const u = toBudgetUsage(usage, input.provider, input.model ?? undefined);
    return { budget: budgetText(budget), usage: [u.inputTokens, u.outputTokens, u.costUsd!].map(S).join(" "), outside: runBudget() === undefined, logs: logs() };
  });
}

// ─── health ──────────────────────────────────────────────────────────────────
for (let c = 0; c < 120; c++) {
  const bias = next();
  const steps = some(1 + int(30), () => (chance(bias) ? "f" : "s"));
  rec.case(`health ${c}`, "health", { steps }, () => {
    const tracker = new IterationHealthTracker(0);
    const adapter = new IterationHealthCoreAdapter(new IterationHealthTracker(0), "p");
    return steps.map((step) => {
      let action = "ok";
      if (step === "f") {
        const a = tracker.recordFailure("p");
        action = a.kind === "abort" ? `abort ${a.reason}` : `${a.kind} ${a.backoffMs}`;
        adapter.recordFailure();
      } else { tracker.recordSuccess(); adapter.recordSuccess(); }
      return [action, tracker.getFailureRate(), tracker.shouldAbort(), tracker.getConsecutiveFailures(), tracker.getTotalFailures(), tracker.getTotalResults(), tracker.buildHealthSummary() ?? "-",
        tracker.getBackoffMs(), tracker.getStatusLevel(), adapter.shouldAbort(), adapter.shouldAskUser(), adapter.backoffMs(), adapter.consecutive].map(S).join("|");
    });
  });
}

const WORDS = ["CS1002", "CS12", "cs1002", "MSB4018", "MSB", "FAIL", "failed", "Assert", "assert", "Expected 1 Actual 2", "expected\nactual", "Expected\u2028Actual", "Exception", "exception", "NullReference", "StackOverflow", "ENOENT", "eacces", "Not Found", "not  found", "ok", "K", "ſ", "CS١٢٣٤", " ", "\ud800"];
for (let c = 0; c < 120; c++) {
  const summaries = some(int(6), () => some(int(4), () => pick(WORDS)).join(pick([" ", "", "\n"])));
  const steps = summaries.map((summary) => ({ toolName: "t", success: false, summary, timestamp: 0 }));
  rec.case(`classify ${c}`, "classify", { summaries }, () => ({ types: steps.map((s) => classifyFailure(s).type), replan: shouldForceReplan(steps) }));
}

// ─── capabilities ────────────────────────────────────────────────────────────
for (const [i, category] of ["DOTNET", "dotnet", "DotNet", "browser", "BROWSER", "Browser ", "file", "", "dotnet\u0000", "brow\u017fer", "dotnet-cli", "\ufb01le"].entries()) {
  for (const requiresBridge of [undefined, false, true]) {
    const meta = { category, ...(requiresBridge === undefined ? {} : { requiresBridge }) };
    rec.case(`binding ${i} ${requiresBridge}`, "binding", meta, () => capabilityForTool(meta));
  }
}
rec.case("binding none", "binding", null, () => capabilityForTool(undefined));
const ERRORS = ["boom", "ECONNRESET", "Socket Hang Up", "x".repeat(130), "y".repeat(119) + "\ud83d\ude00 fetch failed", "z".repeat(199) + "\ud83d\ude00", "NETWORK ERROR", "\u0130 connection refused", ""];
const stateText = (r: CapabilityRegistry, id: string) => {
  const s = r.getState(id);
  return s ? [s.status, s.consecutiveFailures, s.lastFailureAt, s.cooldownUntil, s.downEpisodes].map(S).join(" ") : "-";
};
for (let c = 0; c < 150; c++) {
  const config = chance(0.5) ? {} : { degradedThreshold: pick([0, 1, 2, 3]), downThreshold: pick([1, 2, 5]), degradedCooldownMs: pick([0, 10, 100]), downCooldownMs: pick([0, 50, 1000]), maxCooldownMs: pick([0, 120, 5000, Infinity]) };
  const start = pick([0, 5000]);
  const steps = some(3 + int(20), () => ({ op: pick(["register", "ok", "probe", "fail", "fail", "fail", "advance", "seed"]), id: pick(["a", "mcp:strada"]), status: pick(["live", "degraded", "down", "unknown", null]), error: pick(ERRORS), ms: pick([0, 10, 50, 100, 1000, 30_000, 120_000]), connected: pick([true, false, null]) }));
  rec.case(`registry ${c}`, "registry", { config, start, steps }, () => {
    const clock = new FakeClock(start);
    const reg = new CapabilityRegistry(clock, config);
    return steps.map((s) => {
      if (s.op === "register") reg.register(s.id, (s.status ?? undefined) as "live" | undefined);
      else if (s.op === "ok") reg.recordRealSuccess(s.id);
      else if (s.op === "probe") reg.recordProbeSuccess(s.id);
      else if (s.op === "fail") reg.recordFailure(s.id, s.error);
      else if (s.op === "advance") clock.advance(s.ms);
      else seedCapabilities(reg, s.connected === null ? {} : { mcpConnected: s.connected });
      const a = reg.advertisement(s.id);
      return { state: stateText(reg, s.id), error: reg.getState(s.id)?.lastError ?? "-", now: `${reg.effectiveStatus(s.id)} ${a.advertise} ${a.warn} ${reg.isLive(s.id)} ${reg.canAttempt(s.id)}` };
    });
  });
}
for (const [i, feature] of [undefined, "", "compile"].entries()) {
  rec.case(`blocked ${i}`, "blocked", { feature: feature ?? null }, () => {
    const b = buildBlocked("dotnet-cli", "why \ud800", feature);
    return { needs: b.needs, feature: b.feature ?? "-", text: formatBlocked(b) };
  });
}
const named = (name: string, message: string) => Object.assign(new Error(message), { name });
for (let c = 0; c < 60; c++) {
  const input = { name: pick(["Error", "TypeError", "ECONNRESET", "FetchError"]), message: pick(ERRORS), string: chance(0.25), reason: int(10) };
  rec.case(`classify error ${c}`, "tool-error", input, () => classifyToolError(input.string ? input.message : named(input.name, input.message), reasonAt(input.reason)));
}

/** Logs one line a microtask turn, so that what a call logs stands among the turns it takes. */
function ticking(trace: string[], turns: number): () => Promise<void> {
  let done!: () => void;
  const finished = new Promise<void>((r) => (done = r));
  let n = 0;
  const tick = () => {
    trace.push(`t${n++}`);
    if (n < turns) void Promise.resolve().then(tick);
    else done();
  };
  void Promise.resolve().then(tick);
  return () => finished;
}

for (let c = 0; c < 120; c++) {
  const input = {
    initial: pick(["live", "unknown", "down", "down", "degraded4"]),
    adapter: pick(["none", "true", "false", "reject"]),
    heartbeat: chance(0.8),
    run: pick(["ok", "transport", "logic"]),
    message: pick(ERRORS),
    reason: pick([0, 0, 1, 4, 5]),
    read: chance(0.8),
  };
  await rec.caseAsync(`guard ${c}`, "guard", input, async () => {
    const trace: string[] = [];
    const reg = new CapabilityRegistry(new FakeClock(0));
    reg.register("cap", input.initial === "live" ? "live" : "unknown");
    const failures = input.initial === "down" ? 5 : input.initial === "degraded4" ? 4 : 0;
    for (let i = 0; i < failures; i++) reg.recordFailure("cap", "seed");
    const done = ticking(trace, 16);
    const result = guardExecute({
      registry: reg,
      capabilityId: "cap",
      ...(input.adapter === "none" ? {} : { adapter: { capabilityId: "cap", revive: async () => { trace.push("revive"); if (input.adapter === "reject") throw new Error("no"); return input.adapter === "true"; } } }),
      ...(input.heartbeat ? { emitHeartbeat: () => { trace.push("beat"); } } : {}),
      run: async () => {
        trace.push("run");
        if (input.run === "transport") throw new Error(`ECONNREFUSED ${input.message}`);
        if (input.run === "logic") throw new TypeError(input.message);
        return 7;
      },
      ...(input.read ? { cancelReason: () => (trace.push("reason?"), reasonAt(input.reason)) } : {}),
    }).then(
      (r) => { trace.push(r.kind === "ok" ? `ok ${r.value}` : `blocked ${r.blocked.needs} ${r.blocked.reason}`); },
      (e: Error) => { trace.push(`threw ${e.name}: ${e.message}`); },
    );
    await result;
    await done();
    return { trace, state: stateText(reg, "cap") };
  });
}

// ─── events ──────────────────────────────────────────────────────────────────
type Body = Record<string, unknown> & { type: string };
const delta = (channel: string, text: string): Body => ({ type: "model.delta", channel, text });
const beat: Body = { type: "heartbeat", source: "loop-yield" };
const finished = (success: boolean, errorCategory?: string): Body => ({ type: "tool.finished", toolName: "edit", toolCallId: "c", success, ...(errorCategory === undefined ? {} : { errorCategory }) });
const someBody = (): Body => chance(0.55) ? delta(pick(["answer", "reasoning", "tool-args"]), pick(["a", "b", "\ud83d", "\ude00", ""])) : chance(0.7) ? beat : finished(chance(0.5));
const eventText = (e: any) => `${e.type}${e.type === "model.delta" ? `:${e.channel}:${e.text}` : ""}#${e.seq}@${e.ts}/${e.runId}/${e.parentRunId ?? "-"}`;

for (let c = 0; c < 120; c++) {
  const capacity = pick([null, null, 0, 1, 2, 3, 2.5, NaN, -4]);
  const parent = pick([null, "up"]);
  const steps = some(3 + int(14), () => ({ op: pick(["emit", "emit", "emit", "add", "off", "since", "advance"]), id: pick(["x", "y", "z"]), kind: pick(["plain", "plain", "throws", "quits", "adds", "echoes", "removes", "rejoins"]), cursor: pick([-1, 0, 1, 2, 3, 5, 8, NaN]), body: someBody() }));
  await rec.caseAsync(`bus ${c}`, "bus", { capacity, parent, steps }, async () => {
    const clock = new FakeClock(100);
    const bus = createAgentRunEventBus({ runId: "r", clock, ...(parent ? { parentRunId: parent } : {}), ...(capacity === null ? {} : { ringCapacity: capacity }) });
    const trace: string[] = [];
    const offs = new Map<string, () => void>();
    let echoes = 0;
    let made = 0;
    const add = (id: string, kind: string) => {
      const tag = `${id}${++made}`;
      offs.set(id, bus.addSink({
        id,
        deliver: (e) => {
          trace.push(`${tag} ${eventText(e)}`);
          if (kind === "throws") throw new Error("no");
          if (kind === "quits") offs.get(id)!();
          if (kind === "adds" && made < 8) add(`n${made}`, "plain");
          if (kind === "echoes" && echoes++ < 2) bus.emit(beat as never);
          if (kind === "removes") { offs.get("y")?.(); offs.get("z")?.(); }
          if (kind === "rejoins" && made < 8) { offs.get(id)!(); add(id, "rejoins"); }
        },
        ...(id === "z" ? {} : { close: () => { trace.push(`close ${tag}`); } }),
      }));
    };
    for (const s of steps) {
      if (s.op === "emit") trace.push(`emitted ${bus.emit(s.body as never)}`);
      else if (s.op === "add") add(s.id, s.kind);
      else if (s.op === "off") offs.get(s.id)?.();
      else if (s.op === "since") { const x = bus.since(s.cursor); trace.push(`since ${S(x.fromSeqExclusive)} ${x.truncated} ${x.events.map((e) => e.seq).join(",")}`); }
      else clock.advance(3);
    }
    const done = ticking(trace, 8);
    void bus.close().then(() => trace.push("closed"));
    void bus.close().then(() => trace.push("closed again"));
    trace.push(`after close ${bus.emit(beat as never)}`);
    await done();
    trace.push(`emitted last ${bus.emit(beat as never)}`);
    return { trace, head: bus.headSeq, log: bus.log.map(eventText) };
  });
}

for (let c = 0; c < 250; c++) {
  const maxQueue = pick([null, 0, 1, 2, 3, 2.5, NaN]);
  const flushes = some(6, () => pick(["void", "void", "throw", "now", "reject", "gate", "gate"]));
  const steps = some(2 + int(14), () => ({ op: pick(["deliver", "deliver", "deliver", "deliver", "tick", "release", "close"]), body: someBody() }));
  await rec.caseAsync(`sink ${c}`, "sink", { maxQueue, flushes, steps }, async () => {
    const trace: string[] = [];
    const gates: (() => void)[] = [];
    let calls = 0;
    let seq = 0;
    const sink = createBoundedSink({
      id: "s",
      ...(maxQueue === null ? {} : { maxQueue }),
      flush: (batch) => {
        const how = flushes[calls++ % flushes.length];
        trace.push(`flush ${how} ${batch.map(eventText).join(",")}`);
        if (how === "throw") throw new Error("sync no");
        if (how === "now") return Promise.resolve();
        if (how === "reject") return Promise.reject(new Error("later no"));
        if (how === "gate") return new Promise<void>((r) => gates.push(r));
        return undefined;
      },
    });
    const done = ticking(trace, 40);
    for (const s of steps) {
      if (s.op === "deliver") { sink.deliver({ ...s.body, seq: ++seq, ts: 0, runId: "r" } as never); trace.push("delivered"); }
      else if (s.op === "tick") await null;
      else if (s.op === "release") { gates.shift()?.(); trace.push("released"); }
      else { void (sink.close!() as Promise<void>).then(() => trace.push("closed")); trace.push("closing"); }
    }
    for (let i = 0; i < 6; i++) { gates.shift()?.(); await new Promise((r) => setImmediate(r)); }
    await done();
    return { trace, logs: logs() };
  });
}

for (let c = 0; c < 60; c++) {
  const input = { ms: pick([-5, 0, 1, 50, 1000, NaN, Infinity]), token: pick(["none", "live", "before", "during"]), at: pick([0, 1, 49, 50, 2000]), prior: int(3) };
  await rec.caseAsync(`sleep ${c}`, "sleep", input, async () => {
    const trace: string[] = [];
    const fake = new FakeClock(0);
    const clock: Clock = {
      now: () => fake.now(),
      setTimer: (ms, cb) => (trace.push(`set ${S(ms)}`), fake.setTimer(ms, () => { trace.push("fire"); cb(); })),
      clearTimer: (h) => { trace.push("clear"); fake.clearTimer(h); },
    };
    const bus = createAgentRunEventBus({ runId: "r", clock });
    bus.addSink({ id: "s", deliver: (e) => { trace.push(eventText(e)); } });
    const token = createCancelToken();
    if (input.token === "before") token.cancel({ kind: "user-cancel" });
    const done = ticking(trace, 12);
    void guardedSleep(bus, clock, input.ms, beat as never, input.token === "none" ? undefined : token).then(() => trace.push("woke"));
    trace.push("called");
    if (input.token === "during") { fake.advance(input.at); token.cancel({ kind: "task-winddown" }); trace.push("cancelled"); }
    else { fake.advance(input.at); trace.push("advanced"); }
    await done();
    let check = "ok";
    try { assertEmittedSince(bus, input.prior, "gate \u00e9"); } catch (e) { check = (e as Error).message; }
    return { trace, pending: fake.pendingTimers(), check };
  });
}

const CATEGORIES = [undefined, "", "fs", "unknown", "validation", "not_found", "timeout", "permission", "compilation", "Validation", "toString"];
for (const [i, category] of CATEGORIES.entries()) {
  for (const success of [true, false]) {
    rec.case(`bridge ${i} ${success}`, "bridge", { success, category: category ?? null }, () => {
      const emitted: unknown[] = [];
      const sink = createLearningBridgeSink("session", { emit: (event: string, payload: unknown) => { emitted.push({ event, payload: JSON.parse(JSON.stringify(payload)) }); } } as never);
      sink.deliver({ ...beat, seq: 1, ts: 0, runId: "r" } as never);
      sink.deliver({ ...finished(success, category), seq: 2, ts: 0, runId: "r" } as never);
      return emitted;
    });
  }
}

// ─── the control plane ───────────────────────────────────────────────────────
for (let c = 0; c < 80; c++) {
  const input = {
    mode: pick(["interactive", "background", "supervisor-node", "delegate"]) as RunMode,
    seed: { streamInitialTimeoutMs: pick([100, 600_000]), streamStallTimeoutMs: 300_000, providerFirstResponseMs: 90_000, taskInactivityMs: 600_000, minInactivityOverStreamRatio: 2, outputTokenCap: pick([1000, Infinity]), costCapUsd: pick([1, 10]), ...(chance(0.4) ? { taskHardMs: pick([0, 500, 40_000]) } : {}) },
    parent: chance(0.5) ? pick([0, 100, 30_000, Infinity, NaN]) : null,
    child: chance(0.5) ? { outputTokens: pick([0, 10, Infinity, NaN]), costUsd: pick([0, 0.5, 100]) } : null,
    learning: chance(0.6),
    capacity: pick([null, 1]),
    bodies: some(int(4), () => (chance(0.3) ? finished(chance(0.5), pick([undefined, "validation"])) : someBody())),
    parentRun: pick([null, "p"]),
  };
  await rec.caseAsync(`plane ${c}`, "plane", input, async () => {
    const trace: string[] = [];
    const clock = new FakeClock(10);
    const plane = createControlPlane({
      clock,
      seed: input.seed,
      createHealthCore: () => {
        trace.push("health");
        return new IterationHealthCoreAdapter(new IterationHealthTracker(0), "p");
      },
      ...(input.learning ? { learning: { emit: (event: string, p: any) => { trace.push(`${event} ${p.sessionId} ${p.success}`); } } as never } : {}),
      ...(input.capacity === null ? {} : { ringCapacity: input.capacity }),
    });
    const parentBudget = createBudget(Infinity, 5);
    const run = plane.openRun(
      input.mode,
      input.parent === null ? undefined : { now: () => 0, remainingTaskMs: () => (trace.push("parent?"), input.parent!) },
      input.child === null ? undefined : { slice: input.child, parent: parentBudget },
    );
    run.budget.debit({ inputTokens: 1, outputTokens: 4, costUsd: 0.25 });
    const state = [S(run.clock.remainingTaskMs()), budgetText(run.budget), budgetText(parentBudget), clock.pendingTimers()].join(" | ");
    const bus: AgentRunEventBus = plane.openBus("run", { mode: "background", onEvent: (e: unknown) => { trace.push(`io ${eventText(e)}`); }, deliverFinal: () => {}, externalSignal: new AbortController().signal }, input.parentRun ?? undefined);
    for (const body of input.bodies) bus.emit(body as never);
    await bus.close();
    trace.push("closed");
    return { state, trace, log: bus.log.length };
  });
}

// ─── the engine's two helpers ────────────────────────────────────────────────
for (const phase of Object.values(AgentPhase)) {
  rec.case(`notice ${phase}`, "notice", { phase }, () => buildPhaseWriteNotice(phase) ?? "-");
}
for (let c = 0; c < 60; c++) {
  const calls = some(int(6), () => ({ id: pick(["1", "2", "3"]), name: pick(["read", "write", "exec"]), input: {} }));
  const phase = pick(Object.values(AgentPhase));
  const refused = pick([["write"], ["write", "exec"], []]);
  rec.case(`split ${c}`, "split", { calls, phase, refused }, () => {
    const asked: string[] = [];
    const refuses = (name: string) => (asked.push(name), refused.includes(name));
    const x = splitCallsByPhase(calls, phase, refuses);
    const all = allCallsRun(calls);
    return { runnable: x.runnable.map((t) => `${t.id}${t.name}`), refusals: [...x.refusals].map(([k, v]) => `${k} ${v.toolCallId} ${v.isError} ${v.content}`), names: toolNamesRunnableIn(calls.map((t) => t.name), phase, refuses), asked, all: all.runnable.length + all.refusals.size };
  });
}
for (const [i, run] of [undefined, "", "  ", "t1", " t2 ", "\ufeff", "\u0085", "a\u0000b"].entries()) {
  rec.case(`scope ${i}`, "scope", { run: run ?? null }, () => instinctScopeKey("chat", run));
}
for (const [i, [userId, owner]] of ([[null, null], ["u", null], ["u", {}], ["u", { userId: "o" }], [null, { userId: "o" }]] as const).entries()) {
  rec.case(`owner ${i}`, "owner", { userId, owner }, () => instinctUserIdOf({ ...(userId ? { userId } : {}), ...(owner ? { instinctOwner: owner } : {}) }) ?? "-");
}

rec.write();
