// Scripted-provider runs of the original runner over its real control plane, ledger, budget,
// clock, bus and model gateway, with a scripted orchestrator port. A trace is every call into
// the port and every bus event in order, stamped with the round of the driver and the microtask
// turn inside it, then the result, the session and the log lines.
//
// What the port leaves out on purpose is taken out of the trace: the intent acknowledgement race
// (W7-15: its classifier call, the one beat of its sleep, and the turns it took), `deliverFinal`
// (W7-17) and the ignored parameters (W7-09).
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, clean, int, maybe, pick, seed, some } from "../../sb-turn/W7-TURN1/common.js";
import { logs } from "../../sb-turn/W7-TURN1/logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { FakeClock } from "../../../../src/agent-core/control/clock.js";
import { createControlPlane } from "../../../../src/agent-core/control/control-plane.js";
import { IterationHealthCoreAdapter } from "../../../../src/agent-core/control/iteration-health-core-adapter.js";
import { ModelGateway } from "../../../../src/agent-core/model/model-gateway.js";
import { V2AgentRunner } from "../../../../src/agent-core/runner/v2-agent-runner.js";
import { IterationHealthTracker } from "../../../../src/agents/iteration-health-tracker.js";
import { AgentPhase } from "../../../../src/agents/agent-state.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "eng1-runner.log"));
const rec = recorder("W7-ENG1-runner");
const J = (v: any) => JSON.stringify(v, (_k, n) => (n === Infinity ? "inf" : n)) ?? "undefined";
const SPIN = 400;

const seedOf = (x: any) => ({
  streamInitialTimeoutMs: 600_000, streamStallTimeoutMs: 300_000, providerFirstResponseMs: 90_000,
  taskInactivityMs: x.inactivityMs, minInactivityOverStreamRatio: 2,
  outputTokenCap: x.outputCap ?? Number.POSITIVE_INFINITY, costCapUsd: x.costCap ?? Number.POSITIVE_INFINITY,
});

const nth = <T>(list: T[] | undefined, i: number): T | undefined => list?.[Math.min(i, (list?.length ?? 1) - 1)];

async function play(x: any): Promise<string[]> {
  const trace: string[] = [];
  let round = 0;
  let tick = 0;
  let calls = 0;
  let spinning = true;
  const counts: Record<string, number> = {};
  const abort = new AbortController();
  const clock = new FakeClock(1000);
  const push = (line: string) => trace.push(`${round}.${tick} ${line}`);
  const spin = () => { if (spinning && tick < SPIN) { tick++; queueMicrotask(spin); } };
  // Every call into a collaborator: traced, counted, cancelled at the k-th, made to throw.
  const call = (method: string, args: unknown) => {
    push(`${method} ${J(args)}`);
    const k = (counts[method] = (counts[method] ?? 0) + 1) - 1;
    calls++;
    if (x.abortAt === calls) abort.abort();
    if (x.fail && x.fail.method === method && x.fail.nth === k) throw new Error(`${method} broke`);
    return k;
  };
  const tracker = new IterationHealthTracker();
  const plane = createControlPlane({
    clock, seed: seedOf(x), createHealthCore: () => new IterationHealthCoreAdapter(tracker, "p"),
  });
  let dropped = 0;
  const controlPlane = {
    openRun: (mode: any, view: any, child: any) => {
      push(`openRun ${J([mode, view !== undefined, child !== undefined])}`);
      const opened = plane.openRun(mode, view, child);
      held.budget = opened.budget;
      return opened;
    },
    openBus: (runId: string, io: any, parent?: string) => {
      push(`openBus ${J([runId, parent ?? null])}`);
      const bus = plane.openBus(runId, io, parent);
      bus.addSink({
        id: "rec",
        deliver: (e: any) => {
          const { seq, ts, runId: _r, parentRunId: _p, type, ...body } = e;
          // The beat of the acknowledgement's sleep.
          if (type === "heartbeat" && body.source === "loop-yield" && !held.acked) { dropped++; return; }
          if (type === "intent.ack") { held.acked = true; tick = 0; }
          push(`event ${J([seq - dropped, ts, type, body])}`);
        },
      });
      return bus;
    },
  };
  const held: { budget?: any; acked: boolean; listener?: () => void } = { acked: false };
  const session: any = { messages: [] };
  const state = (s: any) => [s.phase, s.iteration, s.reflectionOverrideCount, s.learnedInsights, s.stepResults.length, s.loopDetectionBlocked];
  const scope = (r: any) => r && [r.signal.aborted, r.metricId ?? null, r.instinctUserId ?? null, r.budget.remainingOutputTokens(), r.clockView.remainingTaskMs()];
  const delayed = <T>(ms: number | undefined, value: () => T): Promise<T> | T =>
    ms ? new Promise<void>((resolve) => clock.setTimer(ms, resolve)).then(value) : value();
  const wait = async (ms: number | undefined) => { if (ms) await new Promise<void>((resolve) => clock.setTimer(ms, resolve)); };
  const next = (phase: string | undefined, s: any) => (phase ? { ...s, phase } : s);

  const provider: any = { name: x.providerName, model: "m-1", capabilities: {}, chat: async () => ({}) };
  const assignment = { role: "executor", providerName: x.providerName, modelId: x.modelId, provider, reason: "test" };
  const setup: any = {
    systemPrompt: "sys", session, executionJournal: {}, memoryRefresher: null, identityKey: "id-1", fallbackProvider: provider,
    iterationHealth: tracker, metricId: x.metricId, enableGoalDetection: x.goals, learnedInsights: x.insights, instinctUserId: x.instinctUserId,
  };
  const port: any = {
    setupRun: async (input: any) => {
      call("setupRun", [input.prompt, input.chatId, input.channelType, input.userId ?? null, input.conversationId ?? null, input.mode, input.taskRunId ?? null, input.instinctOwner ?? null, input.parentMetricId ?? null, input.assignedProvider ?? null, input.assignedModel ?? null, input.monitorScope ?? null]);
      await wait(x.setupMs);
      return setup;
    },
    withRunTaskContext: (input: any, fn: any) => { call("withRunTaskContext", [input.chatId, input.mode]); return fn(); },
    buildPolicySeed: () => { call("buildPolicySeed", []); return seedOf(x); },
    prepareIteration: (p: any) => {
      const k = call("prepareIteration", [p.prompt, p.identityKey, state(p.agentState), p.systemPrompt, p.toolTurnAffinity, p.enableGoalDetection]);
      const step = nth<any>(x.prepared, k) ?? {};
      return {
        executionStrategy: { task: { type: "code-generation", complexity: "simple", criticality: "low" } }, activePrompt: "active",
        turnContext: step.turnContext ?? "ctx", currentAssignment: step.unnamed ? { ...assignment, providerName: "" } : assignment,
        currentProvider: provider, currentToolDefinitions: step.tools ?? [], currentToolNames: [],
      };
    },
    maybeCompactSession: (_s: any, providerName: string, modelId: any, systemPrompt: string, toolChars: number) => { call("maybeCompactSession", [providerName, modelId ?? null, systemPrompt, toolChars]); },
    trimContextWindow: (_s: any, mode: string) => { call("trimContextWindow", [mode]); },
    recordExecutionTrace: (p: any) => { call("recordExecutionTrace", [p.chatId, p.identityKey, p.assignment.providerName, p.assignment.modelId ?? null, p.assignment.servedBy ?? null, p.phase, p.task.type, p.taskRunId ?? null]); },
    recordProviderUsage: (providerName: string, usage: any, modelId: any) => {
      call("recordProviderUsage", [providerName, usage ? [usage.inputTokens, usage.outputTokens] : null, modelId ?? null]);
      held.budget.debit({ inputTokens: usage?.inputTokens ?? 0, outputTokens: usage?.outputTokens ?? 0, costUsd: (usage?.outputTokens ?? 0) / 1000 });
    },
    noteServedBy: (servedBy: any) => { call("noteServedBy", [servedBy ?? null]); },
    saveBudgetExceededCheckpoint: async (p: any) => { call("saveBudgetExceededCheckpoint", [p.taskId, p.chatId, p.userId ?? null, p.channelType, p.conversationId ?? null, p.lastUserMessage, p.used, p.budget, p.touchedFiles]); await wait(x.saveMs); },
    saveRollingCheckpoint: async (p: any) => { call("saveRollingCheckpoint", [p.taskId, p.chatId, p.userId ?? null, p.channelType, p.conversationId ?? null, p.lastUserMessage, p.epoch, p.touchedFiles]); },
    classifyFailureForVerdict: (p: any) => {
      const k = call("classifyFailureForVerdict", [p.provider]);
      tracker.recordFailure(p.provider);
      return { taskCancelReason: nth<any>(x.classify, k) ?? null, benign: false };
    },
    recordHealthSuccess: (name: string) => { call("recordHealthSuccess", [name]); tracker.recordSuccess(); },
    parseReflectionDecision: async (p: any) => {
      const k = call("parseReflectionDecision", [state(p.agentState), p.responseText, p.providerName, p.modelId ?? null]);
      return nth<any>(x.parse, k) ?? { decision: "CONTINUE", wasOverride: false };
    },
    dispatchReflection: async (p: any) => {
      const k = call("dispatchReflection", [p.mode, state(p.agentState), p.decision, p.responseText, p.chatId, scope(p.runScope)]);
      const a = nth<any>(x.reflection, k) ?? { terminal: true };
      return { agentState: next(a.phase, p.agentState), terminal: a.terminal, reason: a.reason, awaitsAnswer: a.awaits, extendRequested: a.extend };
    },
    dispatchEndTurn: async (p: any) => {
      const k = call("dispatchEndTurn", [p.mode, state(p.agentState), p.responseText, p.chatId, scope(p.runScope)]);
      const a = nth<any>(x.endTurn, k) ?? {};
      return { agentState: next(a.phase, p.agentState), finalText: "f", continueRun: a.continueRun, terminalStatus: a.status, awaitsAnswer: a.awaits };
    },
    handlePlanPhase: async (p: any) => {
      const k = call("handlePlanPhase", [p.mode, state(p.agentState), p.responseText, p.providerName, p.modelId ?? null, p.chatId, p.toolCallCount]);
      const a = nth<any>(x.plan, k) ?? {};
      return { agentState: { ...p.agentState, phase: a.phase ?? "executing" }, yield: a.yield };
    },
    decomposeGoalsIfPlanning: async (p: any) => { call("decomposeGoalsIfPlanning", [state(p.agentState), p.responseText, p.chatId, p.signal?.aborted ?? null]); return p.agentState; },
    executeToolCalls: async (toRun: any[], _s: any, s: any, text: string, run: any, split: any) => {
      const k = call("executeToolCalls", [toRun.map((c) => c.id), state(s), text, scope(run), split.asMade.map((c: any) => c.id), [...split.refusals.keys()]]);
      const a = nth<any>(x.tools, k) ?? {};
      await wait(a.ms);
      const rows = toRun.map((c, i) => ({
        toolName: c.name, toolCallId: c.id, success: !(a.failed ?? []).includes(i), args: a.args, resultText: a.resultText,
        errorCategory: (a.failed ?? []).includes(i) ? "io" : undefined, touchedFiles: a.touched,
      }));
      if (a.form === "rows") return rows;
      if (a.form === "nothing") return undefined;
      const advanced = a.phase ? { ...s, phase: a.phase, iteration: s.iteration + 1, stepResults: [...s.stepResults, ...rows.map((r) => ({ toolName: r.toolName, success: r.success, summary: a.summary ?? `${r.toolName} a.cs`, timestamp: 0 }))] } : undefined;
      return { trace: rows, advancedState: advanced, progressSignal: a.signal };
    },
    phaseRefuses: (name: string, phase: string) => { push(`phaseRefuses ${J([name, phase])}`); return name.startsWith("write") && phase !== "executing"; },
    getInteractiveIterationLimit: () => { call("getInteractiveIterationLimit", []); return x.limit; },
    getBackgroundEpochIterationLimit: () => { call("getBackgroundEpochIterationLimit", []); return x.limit; },
    canAutoContinueBackgroundEpoch: (n: number) => { call("canAutoContinueBackgroundEpoch", [n]); return n <= x.continueBg; },
    canAutoContinueInteractiveEpoch: (n: number) => { call("canAutoContinueInteractiveEpoch", [n]); return n <= x.continueInteractive; },
    onEpochRollover: (continued: boolean, epoch: number, s: any) => { call("onEpochRollover", [continued, epoch, state(s)]); return delayed(x.rolloverMs, () => undefined); },
    getLiveInteractiveTokenBudget: () => 0,
    getLiveOutputTokenCap: () => { call("getLiveOutputTokenCap", []); return x.raisedCap; },
    renderInteractiveBudgetExceeded: async () => { call("renderInteractiveBudgetExceeded", []); },
    onBudgetConfigChanged: (listener: () => void) => { call("onBudgetConfigChanged", []); held.listener = listener; return () => push("unsubscribe"); },
    classifyIntent: async (prompt: string) => prompt.trim().split(/[.!?\n]/)[0]!.trim() || "Working on your request.",
    synthesizeFinal: (s: any, mode: string, terminal: any) => { call("synthesizeFinal", [state(s), mode, terminal.reason ?? null, terminal.status]); return { text: "final", summary: "sum" }; },
    persistTerminal: async (s: any, _setup: any, cancel: any, status: string, reason: any) => { call("persistTerminal", [state(s), cancel?.kind ?? null, status, reason ?? null]); await wait(x.persistMs); },
    buildResultProjection: (p: any) => {
      call("buildResultProjection", [p.final.text, p.toolTrace, p.touchedFiles]);
      return { provider: x.projected, model: "pm", catalogVersion: "c1", assignmentVersion: 2, workspaceId: undefined, touchedFiles: p.touchedFiles, toolTrace: p.toolTrace.map((t: any) => ({ toolName: t.toolName, success: t.success, summary: "", timestamp: 0 })), verificationResults: [], reviewFindings: [], artifacts: [] };
    },
  };

  let streamCalls = 0;
  const stream = async (_chatId: string, system: string, _session: any, _p: any, tools: any[], signal?: AbortSignal, _live?: any, _runClock?: any, turnContext?: string) => {
    call("stream", [system, turnContext ?? null, tools.length, signal?.aborted ?? null]);
    const step = nth<any>(x.stream, streamCalls++);
    if (x.raiseAt === streamCalls) held.listener?.();
    if (step.ms) {
      await new Promise<void>((resolve, reject) => {
        clock.setTimer(step.ms, resolve);
        signal?.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
      });
    }
    if (step.throws) {
      const error: any = new Error(step.throws);
      if (step.usage) error.usage = step.usage;
      if (step.usageBy) error.usageBy = step.usageBy;
      throw error;
    }
    return step.response;
  };
  const gateway = new ModelGateway(stream as any);

  const runner = new V2AgentRunner({ controlPlane: controlPlane as any, gateway, orchestratorPort: port, clock });
  const request: any = { ...x.request };
  if (x.parentClock !== undefined) request.parentClockView = { now: () => clock.now(), remainingTaskMs: () => x.parentClock };
  if (x.childBudget) {
    const parent = { debit: (u: any) => push(`parent debit ${J([u.inputTokens, u.outputTokens])}`), remainingOutputTokens: () => 1e9, remainingCostUsd: () => 1e9 };
    request.childBudget = { slice: x.childBudget, parent };
  }
  const io: any = { mode: x.mode, onEvent: () => {}, deliverFinal: () => {}, externalSignal: abort.signal };
  if (x.abortAt === 0) abort.abort();

  await new Promise((resolve) => setImmediate(resolve));
  logs();
  let done = false;
  queueMicrotask(spin);
  runner.run(request, io).then(
    (r) => {
      done = true;
      push(`result ${J([r.status, r.finalText, r.finalSummary, r.reason ?? null, r.provider, r.model ?? null, r.catalogVersion, r.assignmentVersion, r.touchedFiles, r.toolTrace.map((t) => [t.toolName, t.success]), r.usage ?? null, state(r.terminalState), r.cancelReason?.kind ?? null])}`);
    },
    (e) => { done = true; push(`threw ${e.message}`); },
  );
  for (;;) {
    await new Promise((resolve) => setImmediate(resolve));
    if (done) break;
    if (++round > 20_000) throw new Error("the run does not end");
    tick = 0;
    queueMicrotask(spin);
    // Small steps while something short is pending, long ones through a backoff.
    clock.advance(round < 400 ? 500 : 30_000);
  }
  spinning = false;
  // When the terminal persist fails, the bus closes while the channel's sink may still be
  // draining, and how far it got depends on the folded acknowledgement race (W7-15): the run
  // settles some turns earlier or later. Its turn is left off then; its round still counts.
  if (x.fail?.method === "persistTerminal") {
    const at = trace.findIndex((l) => /^\d+\.\d+ (result|threw) /.test(l));
    if (at >= 0) trace[at] = trace[at]!.replace(/^(\d+)\.\d+ /, "$1.* ");
  }
  return [
    ...trace,
    `session ${J([session.messages, session.lastInputTokens ?? null])}`,
    ...logs().filter((l: string) => /^(info|warn|error)\|(\[v2|max_tokens|Phase write)/.test(l)).map((l) => `log ${l}`),
  ];
}

// ── the draws ────────────────────────────────────────────────────────────────────────────────
const TEXTS = ["ok", "", "Reading.", "Plan: do it. Then check!", "😀", "a.b\nc", "  "];
const PROMPTS = ["do the thing", "Build the game. From the document!", "   ", "Why?\nBecause", "😀 oyunu yap", ""];
const usage = () => ({ inputTokens: pick([0, 10, 700]), outputTokens: pick([0, 5, 40]), totalTokens: 15 });
const tool = () => ({ id: `tc-${int(4)}`, name: pick(["read_file", "write_file", "write_scene", "list_directory"]), input: { path: "a.cs" } });
const response = (quiet: boolean) => clean({
  text: pick(TEXTS),
  toolCalls: chance(quiet ? 0.1 : 0.45) ? some(1 + int(3), tool) : [],
  stopReason: pick(["end_turn", "end_turn", "tool_use", "max_tokens", "stop_sequence"]),
  usage: maybe(0.9, usage),
  servedBy: maybe(0.25, () => ({ provider: pick(["sibling", "p"]), model: maybe(0.5, () => "served-m") })),
  auxiliaryUsage: maybe(0.1, usage),
});
const failure = () => clean({
  throws: pick(["network down", "Provider \"p\" returned an empty response", "429 quota"]),
  usage: maybe(0.3, usage),
  usageBy: maybe(0.25, () => [{ provider: "spender", model: maybe(0.6, () => "sm"), usage: usage() }]),
});
const step = (healthy: number) => {
  const s: any = chance(healthy) ? { response: response(false) } : chance(0.5) ? failure() : { response: { text: "", toolCalls: [], stopReason: "end_turn", usage: usage() } };
  if (chance(0.08)) s.ms = pick([1000, 45_000, 100_000]);
  return s;
};
const PHASES = ["planning", "executing", "reflecting", "replanning"];
const yields = () => pick([
  { kind: "show_plan", visibleText: "the plan" }, { kind: "ask_user", question: "which?", visibleText: "Which one?" },
  { kind: "plan_review", visibleText: "review it" }, { kind: "goal_handoff", visibleText: "handed off" },
]);

export function world(shape: "wide" | "long" | "failing" | "reflecting"): any {
  const healthy = shape === "failing" ? 0.3 : shape === "reflecting" ? 0.97 : pick([0.95, 0.8, 0.6]);
  const mode = pick(["interactive", "background", "worker", "supervisor-node"]);
  return clean({
    mode,
    providerName: pick(["p", "p", "chain(a→b)"]),
    modelId: maybe(0.8, () => "m-1"),
    projected: pick(["pp", ""]),
    metricId: pick(["metric-1", ""]),
    instinctUserId: maybe(0.3, () => "u-9"),
    goals: chance(0.3),
    insights: maybe(0.2, () => pick([[], ["learned one"]])),
    inactivityMs: pick([600_000, 600_000, 60_000]),
    outputCap: maybe(shape === "long" ? 0.4 : 0.2, () => pick([1, 12, 45, 100])),
    costCap: maybe(0.12, () => pick([0.001, 0.05])),
    raisedCap: 1000,
    raiseAt: maybe(0.1, () => 1 + int(3)),
    limit: shape === "long" ? 2 + int(3) : pick([1, 3, 6, 10]),
    continueBg: shape === "long" ? int(5) : int(3),
    continueInteractive: int(3),
    parentClock: maybe(0.1, () => pick([1000, 90_000, 1e9])),
    childBudget: maybe(0.1, () => ({ outputTokens: pick([20, 1000]), costUsd: pick([0.01, 5]) })),
    request: {
      prompt: pick(PROMPTS), chatId: "chat-1", channelType: pick(["web", "cli"]), taskRunId: "task-1",
      userId: maybe(0.5, () => pick(["u-1", ""])), conversationId: maybe(0.4, () => pick(["conv-9", ""])),
      maxEpochs: maybe(shape === "long" ? 0.4 : 0.15, () => pick([1, 2, 3])),
      parentMetricId: maybe(0.1, () => "pm-1"), assignedProvider: maybe(0.1, () => "ap"), assignedModel: maybe(0.1, () => "am"),
      monitorScope: maybe(0.1, () => "scope"), instinctOwner: maybe(0.1, () => ({ userId: "o-1" })),
    },
    setupMs: maybe(0.05, () => 700), saveMs: maybe(0.1, () => 700), persistMs: maybe(0.1, () => 700), rolloverMs: maybe(0.1, () => 700),
    stream: some(2 + int(shape === "long" ? 12 : 7), () => step(healthy)).map((st: any) =>
      shape === "reflecting" && st.response && chance(0.6) ? { ...st, response: { ...st.response, toolCalls: some(1 + int(2), tool), stopReason: "tool_use" } } : st),
    prepared: maybe(0.3, () => some(3, () => ({
      turnContext: pick(["", "ctx 😀"]), unnamed: maybe(0.2, () => true),
      tools: maybe(0.6, () => some(int(3), () => ({ name: pick(["read_file", "é😀"]), description: pick(["", "Reads \"a\" file\n"]), input_schema: pick([{}, { type: "object", properties: { n: { type: "number", maximum: 1e21 } } }]) }))),
    }))),
    plan: some(3, () => ({ phase: pick(["executing", "executing", "executing", "replanning", "planning"]), yield: maybe(0.2, yields) })),
    parse: some(4, () => ({ decision: pick(["CONTINUE", "REPLAN", "DONE", "DONE_WITH_SUGGESTIONS"]), wasOverride: chance(0.3) })),
    reflection: some(4, () => ({
      phase: maybe(0.85, () => pick(["executing", "replanning", "reflecting", "complete"])), terminal: chance(shape === "long" ? 0.1 : 0.3),
      reason: maybe(0.6, () => pick(["done", "failed", "blocked", "self-managed-write-rejected", "other"])), awaits: maybe(0.2, () => true), extend: maybe(0.25, () => true),
    })),
    endTurn: some(3, () => ({
      phase: maybe(0.5, () => pick(PHASES)), continueRun: maybe(shape === "long" ? 0.7 : 0.25, () => true),
      status: maybe(0.2, () => pick(["failed", "blocked"])), awaits: maybe(0.3, () => true),
    })),
    tools: some(4, () => ({
      form: pick(["report", "report", "rows", "nothing"]), phase: maybe(0.75, () => pick(["reflecting", "executing", "replanning"])),
      failed: maybe(0.3, () => [0]), touched: maybe(0.5, () => pick([["a.cs"], ["a.cs", "Assets/B.cs"], []])),
      signal: maybe(0.2, () => ({ kind: "analysis", message: "working" })), ms: maybe(0.08, () => pick([10_000, 100_000])),
      summary: maybe(0.4, () => pick(["wrote Assets/Scripts/A.cs and b/c.json", "no file here", "x.y z.abcdefghijk 😀é.cs"])),
      args: maybe(0.2, () => "{\"path\":\"a.cs\"}"), resultText: maybe(0.2, () => pick(["ok", "", "😀 done"])),
    })),
    classify: maybe(0.1, () => [pick([null, { kind: "user-cancel" }, { kind: "provider-stall", scope: "call" }, { kind: "hard-timeout", scope: "call" }])]),
  });
}

const METHODS = [
  "setupRun", "prepareIteration", "maybeCompactSession", "trimContextWindow", "recordExecutionTrace", "recordProviderUsage",
  "noteServedBy", "saveBudgetExceededCheckpoint", "saveRollingCheckpoint", "classifyFailureForVerdict", "recordHealthSuccess",
  "parseReflectionDecision", "dispatchReflection", "dispatchEndTurn", "handlePlanPhase", "decomposeGoalsIfPlanning",
  "executeToolCalls", "getInteractiveIterationLimit", "getBackgroundEpochIterationLimit", "canAutoContinueBackgroundEpoch",
  "canAutoContinueInteractiveEpoch", "onEpochRollover", "getLiveOutputTokenCap", "renderInteractiveBudgetExceeded",
  "onBudgetConfigChanged", "synthesizeFinal", "persistTerminal", "buildResultProjection", "buildPolicySeed",
];

let n = 0;
const record = async (name: string, x: any) => rec.caseAsync(`${name} ${n++}`, "run", x, () => play(JSON.parse(JSON.stringify(x))));

for (let i = 0; i < 160; i++) await record("wide", world("wide"));
for (let i = 0; i < 130; i++) {
  const x = world("reflecting");
  x.limit = 6 + int(6);
  x.tools = x.tools.map((t: any) => (chance(0.8) ? { ...t, form: chance(0.5) ? "report" : "rows", phase: "reflecting" } : t));
  x.plan = x.plan.map(() => ({ phase: "executing" }));
  await record("reflecting", x);
}
for (let i = 0; i < 60; i++) await record("long", world("long"));
for (let i = 0; i < 60; i++) await record("failing", world("failing"));
// One collaborator breaks at its k-th call.
for (let i = 0; i < 120; i++) await record("broken", { ...world(pick(["wide", "long"])), fail: { method: METHODS[i % METHODS.length], nth: chance(0.7) ? 0 : 1 } });
// The caller cancels at every call of a scenario, and before the run.
for (let s = 0; s < 8; s++) {
  const base = world(s % 2 === 0 ? "wide" : "long");
  if (s === 1) Object.assign(base, { setupMs: 700, saveMs: 700, persistMs: 700, rolloverMs: 700 });
  if (s === 3) base.stream = [{ ms: 100_000, response: response(false) }, ...base.stream];
  if (s === 5) base.stream = [failure(), ...base.stream];
  const count = (await play(JSON.parse(JSON.stringify(base)))).filter((l) => / (withRunTaskContext|stream|setupRun|prepareIteration|record|execute|dispatch|handlePlan|decompose|parse|classify|onEpoch|save|persist)\w* /.test(l)).length;
  for (let k = 0; k <= Math.min(count + 6, 45); k++) await record(`cancel ${s}`, { ...base, abortAt: k });
}
rec.write();
