// `engine/accounting`, `synthesis`, `prepare-iteration` and `render` on drawn inputs: what each
// answers or throws, what it asked of its collaborators, in order, and what it logged.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, int, logs, maybe, pick, plain, seed, some, soup, tick, WORDS } from "./common.js";
import { createLogger } from "../../../../src/utils/logger.js";
import * as accounting from "../../../../src/agent-core/engine/accounting.js";
import { buildResultProjection, toWorkerReviewFindings, toWorkerVerificationResults, buildWorkerArtifacts } from "../../../../src/agent-core/engine/synthesis.js";
import { buildProviderHealthAwareness, prepareIteration } from "../../../../src/agent-core/engine/prepare-iteration.js";
import { emitVisibleBoundary, portRenderInteractiveBudgetExceeded, renderInteractiveResilienceEvent, sanitizeBlockedVisibleText } from "../../../../src/agent-core/engine/render.js";
import { withRunBudget } from "../../../../src/agent-core/control/budget-scope.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";
import { SelfVerification } from "../../../../src/agents/autonomy/self-verification.js";
import { IterationHealthTracker } from "../../../../src/agents/iteration-health-tracker.js";
import { IterationHealthCoreAdapter } from "../../../../src/agent-core/control/iteration-health-core-adapter.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";
import { createInitialState } from "../../../../src/agents/agent-state.js";

const NOW = 1_800_000_000_000;
pin({ now: NOW, seed });
createLogger("debug", join(tmpdir(), "eng2-pure.log"));
const rec = recorder("W7-ENG2-pure");

const PROVIDERS = ["claude", "openai", "deepseek", "gemini", "ollama", "kimi"];
const MODELS = ["claude-sonnet-4", "gpt-5", "deepseek-chat", "x-model-free", "qwen/qwen3:free"];
const PHASES = ["planning", "executing", "reflecting", "replanning"];
const tokens = () => pick([0, 1, 100, 12345, 2_000_000]);
const usage = () => ({
  inputTokens: tokens(), outputTokens: tokens(), totalTokens: tokens(),
  ...(chance(0.3) ? { cacheCreationInputTokens: tokens() } : {}),
  ...(chance(0.3) ? { cacheReadInputTokens: tokens() } : {}),
});
const event = () => ({ provider: pick(PROVIDERS), model: maybe(0.7, () => pick(MODELS)), inputTokens: tokens(), outputTokens: tokens(), cacheCreationInputTokens: maybe(0.3, tokens), cacheReadInputTokens: maybe(0.3, tokens) });
const task = () => ({ type: pick(["debugging", "analysis", "simple-question", "code-generation"]), complexity: pick(["trivial", "simple", "moderate", "complex"]), criticality: pick(["low", "medium", "high"]) });
const assignment = () => ({
  providerName: pick(PROVIDERS), modelId: maybe(0.7, () => pick(MODELS)), role: pick(["planner", "executor", "reviewer", "synthesizer"]),
  reason: soup(5), traceSource: maybe(0.3, () => pick(["tool-turn-affinity", "shell-review", "supervisor-strategy"])),
  servedBy: maybe(0.3, () => ({ provider: pick(PROVIDERS), model: maybe(0.6, () => pick(MODELS)) })),
  providerLabel: pick(["claude", "chain(claude,openai)", "deepseek", "fallback"]),
});
const liveAssignment = (a: any) => ({ ...a, provider: { name: a.providerLabel, capabilities: {} } });

// ── accounting ──────────────────────────────────────────────────────────────
const accountingInput = () => ({
  router: chance(0.8), recorder: chance(0.8), metrics: chance(0.7), limiter: chance(0.7), ledgerBudget: chance(0.7),
  limiterThrows: chance(0.08), sinkThrows: chance(0.05), ledgerThrows: chance(0.1), runBudget: chance(0.6),
  taskRun: maybe(0.5, () => pick(["run-1", "  ", ""])),
  ops: some(1 + int(4), () => {
    const kind = pick(["usage", "usage", "aux", "trace", "outcome", "metricEnd", "consensus", "ledger", "classify"]);
    const base: any = { kind };
    if (kind === "usage") Object.assign(base, { provider: pick(PROVIDERS), usage: maybe(0.85, usage), model: maybe(0.6, () => pick(MODELS)), sink: chance(0.6) });
    if (kind === "aux") Object.assign(base, { provider: pick(PROVIDERS), usage: maybe(0.8, usage), model: maybe(0.6, () => pick(MODELS)), sink: chance(0.6) });
    if (kind === "consensus") Object.assign(base, { events: some(1 + int(2), event), sink: chance(0.6) });
    if (kind === "ledger") {
      const run = chance(0.5);
      Object.assign(base, {
        served: { provider: pick(PROVIDERS), model: maybe(0.6, () => pick(MODELS)), usage: usage() },
        billing: run ? { run: { onUsage: chance(0.6) }, purpose: soup(2) } : { ownerless: pick(["daemon", "agent", "chat", "verification"]), purpose: soup(2), campaignId: maybe(0.4, () => "c-1") },
      });
    }
    if (kind === "trace" || kind === "outcome") {
      base.params = {
        chatId: maybe(0.7, () => "chat-1"), identityKey: pick(["user-1", "chat-1"]), assignment: assignment(), phase: pick(PHASES),
        source: maybe(0.3, () => pick(["shell-review", "consensus-review"])), task: task(), reason: maybe(0.5, () => soup(4)), taskRunId: maybe(0.3, () => "t-explicit"),
        ...(kind === "outcome" ? {
          status: pick(["approved", "continued", "failed", "replanned"]), awaitsOwner: maybe(0.3, () => chance(0.5)),
          telemetry: maybe(0.3, () => ({ verifierDecision: maybe(0.6, () => pick(["approve", "continue", "replan"])), retryCount: maybe(0.3, () => int(3)), inputTokens: maybe(0.5, tokens), outputTokens: maybe(0.5, tokens) })),
        } : {}),
      };
    }
    if (kind === "metricEnd") Object.assign(base, { metricId: maybe(0.8, () => pick(["metric_a", ""])), result: { agentPhase: pick(["complete", "failed"]), iterations: int(30), toolCallCount: int(30), hitMaxIterations: maybe(0.6, () => chance(0.5)), terminatedByIterationBudget: maybe(0.6, () => chance(0.5)) } });
    if (kind === "classify") Object.assign(base, { provider: pick(PROVIDERS), times: 1 + int(3) });
    return base;
  }),
});

for (let i = 0; i < 320; i++) {
  const x = accountingInput();
  // A consensus sink answers nothing in the port: a limiter's throw out of it is left out.
  if (x.ops.some((o) => o.kind === "consensus")) x.limiterThrows = false;
  await rec.caseAsync(`accounting ${i}`, "accounting", x, async () => {
    const calls: any[] = [];
    const note = (...a: any[]) => calls.push(plain(a));
    const metrics = x.metrics ? { recordTokenUsage: (i: number, o: number, p: string) => note("metrics", i, o, p) } : undefined;
    const rateLimiter = x.limiter ? {
      recordTokenUsage: (i: number, o: number, p: string, m?: string, c?: any) => {
        note("limiter", i, o, p, m ?? null, c?.cacheCreationInputTokens ?? null, c?.cacheReadInputTokens ?? null);
        if (x.limiterThrows) throw new Error("limiter refused");
      },
    } : undefined;
    const tracker = new IterationHealthTracker();
    const deps: any = {
      getSupervisorRoutingContext: () => { note("ctx"); return { metrics, rateLimiter }; },
      resolveTaskRunId: (chatId?: string, explicit?: string) => { note("resolve", chatId ?? null, explicit ?? null); return explicit ?? x.taskRun; },
      providerRouter: x.router ? {
        recordExecutionTrace: (r: any) => note("trace", r),
        recordPhaseOutcome: (r: any) => note("outcome", r),
      } : undefined,
      metricsRecorder: x.recorder ? { endTask: (id: string, r: any) => note("endTask", id, r) } : null,
      metrics, rateLimiter,
    };
    const onUsage = (label: string) => (u: any) => {
      note(label, u.provider, u.model ?? null, u.inputTokens, u.outputTokens, u.cacheCreationInputTokens ?? null, u.cacheReadInputTokens ?? null);
      // Only the ledger's sink can fail in the port.
      if (x.sinkThrows && label === "ledgerUsage") throw new Error("sink refused");
    };
    const budget: any = { debit: (u: any) => note("debit", u.inputTokens, u.outputTokens, u.costUsd ?? null) };
    const results: any[] = [];
    for (const op of x.ops) {
      const run = () => {
        switch (op.kind) {
          case "usage": accounting.recordProviderUsage(deps, op.provider, op.usage, op.sink ? onUsage("onUsage") : undefined, op.model); break;
          case "aux": accounting.recordAuxiliaryUsage(deps, op.provider, op.usage, op.sink ? onUsage("sink") : undefined, op.model); break;
          case "consensus": { const sink = accounting.consensusUsageSink(deps, { onUsage: op.sink ? onUsage("onUsage") : undefined }); for (const e of op.events) sink(e); break; }
          case "ledger": {
            const ledger = accounting.createProviderUsageLedger({
              counters: { metrics, rateLimiter } as any,
              budget: x.ledgerBudget ? { recordCost: (a: number, s: any, m: any) => { note("cost", a, s, m.model ?? null, m.tokensIn ?? null, m.tokensOut ?? null, m.triggerName ?? null, m.campaignId ?? null); if (x.ledgerThrows) throw new Error("ledger refused"); } } : undefined,
            });
            const billing: any = op.billing.run ? { purpose: op.billing.purpose, run: { purpose: op.billing.purpose, onUsage: op.billing.run.onUsage ? onUsage("ledgerUsage") : undefined } } : op.billing;
            ledger.record(op.served, billing);
            break;
          }
          case "trace": accounting.recordExecutionTrace(deps, { ...op.params, assignment: liveAssignment(op.params.assignment) }); break;
          case "outcome": accounting.recordPhaseOutcome(deps, { ...op.params, assignment: liveAssignment(op.params.assignment) }); break;
          case "metricEnd": accounting.recordMetricEnd(deps, op.metricId, op.result); break;
          case "classify": {
            const runCtx: any = { healthAdapter: new IterationHealthCoreAdapter(tracker, "") };
            for (let t = 0; t < op.times; t++) { const { benign: _ignored, ...verdict } = accounting.classifyAgentCoreFailure({ provider: op.provider } as any, runCtx); results.push(plain(verdict)); } // `benign` has no reader (W7-09).
            break;
          }
        }
      };
      try {
        if (x.runBudget) withRunBudget(budget, run); else run();
        results.push("ok");
      } catch (error) {
        results.push({ err: String((error as Error).message) });
      }
    }
    await tick();
    return { calls, results, health: [tracker.getTotalFailures(), tracker.getFailureRate()], logs: logs().filter((l) => !l.includes("Logger")) };
  });
}

// ── synthesis ───────────────────────────────────────────────────────────────
const verifierResult = () => maybe(0.85, () => ({
  decision: pick(["approve", "continue", "replan"]), summary: soup(3),
  checks: some(int(4), () => ({
    name: pick(["build", "targeted-repro", "conformance", "logs", "completion-review", "unity-console"]),
    status: pick(["clean", "issues", "not_applicable"]), summary: soup(5), gate: maybe(0.5, () => pick(["", "[GATE]", soup(3)])),
  })),
  reviewDecision: maybe(0.6, () => ({
    reviews: maybe(0.8, () => ({ code: maybe(0.7, () => pick(["issues", "clean", "not_applicable"])), simplify: maybe(0.7, () => pick(["issues", "clean"])), security: maybe(0.7, () => pick(["issues", "clean", ""])) })),
    findings: maybe(0.7, () => some(int(3), () => soup(4))),
  })),
  stageResults: maybe(0.5, () => some(int(3), () => ({ stage: pick(["code", "simplify", "security"]), status: pick(["clean", "issues", "not_applicable"]), findings: maybe(0.7, () => some(int(3), () => soup(3))) }))),
}));
const FILES = ["a.cs", "b.cs", "Assets/c.cs", "ü/é.ts", "😀.md", "a.cs"];
const files = () => some(int(4), () => pick(FILES));
const projectionInput = () => ({
  info: maybe(0.7, () => ({ providerName: maybe(0.8, () => pick(PROVIDERS)), model: maybe(0.5, () => pick(MODELS)) })),
  snapshot: maybe(0.6, () => ({ assignmentVersion: pick([0, 1, 7, 2.5, 1e21]) })),
  assignment: maybe(0.5, () => ({ providerName: pick(PROVIDERS), modelId: maybe(0.6, () => pick(MODELS)) })),
  touched: files(), verified: files(),
  collector: maybe(0.6, () => ({ children: some(int(3), () => files()), result: verifierResult() })),
  lease: maybe(0.5, () => ({ id: pick(["w-1", "lease 2"]), path: "/tmp/ws/w-1" })),
  retained: maybe(0.5, () => chance(0.5)),
  summary: soup(6),
  trace: some(int(3), () => ({ toolName: pick(["file_read", "shell_exec"]), toolCallId: `t${int(9)}`, success: chance(0.6), args: maybe(0.5, () => soup(3)), resultText: maybe(0.6, () => soup(4)) })),
});

for (let i = 0; i < 300; i++) {
  const x = projectionInput();
  await rec.caseAsync(`projection ${i}`, "projection", x, async () => {
    const calls: any[] = [];
    const sv = new SelfVerification();
    for (const f of x.verified) sv.track("file_write", { path: f }, { toolCallId: "1", content: "ok", isError: false } as any);
    const deps: any = { providerManager: {
      getActiveInfo: (k: string) => { calls.push(["info", k]); return x.info; },
      getCatalogSnapshot: (k: string) => { calls.push(["snapshot", k]); return x.snapshot; },
      getProvider: () => ({}), listAvailable: () => [],
    } };
    const runCtx: any = {
      identityKey: "user-1", selfVerification: sv,
      workerCollector: x.collector && { childWorkerResults: x.collector.children.map((c) => ({ touchedFiles: c })), verifierResult: x.collector.result },
      lastAssignment: x.assignment, workspaceLease: x.lease, workspaceLeaseRetained: x.retained,
    };
    const projection = buildResultProjection(deps, { final: { text: "", summary: x.summary }, toolTrace: x.trace as any, touchedFiles: x.touched }, runCtx);
    await tick(); logs();
    return { calls, projection: plain(projection), verified: [...sv.getState().touchedFiles] };
  });
}

// ── prepare-iteration ───────────────────────────────────────────────────────
const prepareInput = () => ({
  phase: pick([...PHASES, "complete", "failed"]),
  task: soup(6), iteration: int(5),
  plan: maybe(0.5, () => soup(8)), reflection: maybe(0.3, () => soup(5)), failed: some(int(3), () => soup(3)),
  steps: some(int(4), () => ({ toolName: pick(["file_read", "file_write", "dotnet_build"]), success: chance(0.6), summary: soup(5), timestamp: NOW })),
  insights: some(int(3), () => soup(3)),
  goal: chance(0.4),
  health: maybe(0.7, () => some(int(12), () => chance(0.5))),
  systemPrompt: soup(5),
  tools: some(int(4), () => pick(["file_read", "file_write", "dotnet_build", "shell_exec"])),
  affinity: maybe(0.3, () => ({ providerName: pick(PROVIDERS), modelId: maybe(0.6, () => pick(MODELS)), role: "executor", reason: "pinned" })),
  strategy: {
    task: task(),
    planner: { ...assignment(), role: "planner" }, executor: { ...assignment(), role: "executor" },
    reviewer: { ...assignment(), role: "reviewer" }, synthesizer: { ...assignment(), role: "synthesizer" },
    usesMultipleProviders: chance(0.5),
  },
});

for (let i = 0; i < 200; i++) {
  const x = prepareInput();
  await rec.caseAsync(`prepare ${i}`, "prepare", x, async () => {
    const calls: any[] = [];
    const tracker = new IterationHealthTracker();
    for (const ok of x.health ?? []) ok ? tracker.recordSuccess() : tracker.recordFailure("p");
    const state: any = { ...createInitialState(x.task), phase: x.phase, iteration: x.iteration, plan: x.plan ?? null, lastReflection: x.reflection ?? null, failedApproaches: x.failed, stepResults: x.steps, learnedInsights: x.insights };
    const live = (a: any) => ({ ...liveAssignment(a) });
    const strategy: any = { ...x.strategy, planner: live(x.strategy.planner), executor: live(x.strategy.executor), reviewer: live(x.strategy.reviewer), synthesizer: live(x.strategy.synthesizer) };
    const affinity = x.affinity && liveAssignment({ ...x.affinity, providerLabel: "pinned-provider" });
    const deps: any = {
      getSupervisorRoutingContext: () => { calls.push("ctx"); return { providerManager: {} }; },
      buildWorkerToolDefinitions: (t: any) => { calls.push(["tools", t]); return x.tools.map((name) => ({ name, description: `d ${name}`, input_schema: { type: "object" } })); },
    };
    const prepared = prepareIteration(deps, {
      prompt: x.task, identityKey: "user-1", agentState: state, executionJournal: new ExecutionJournal(x.task), systemPrompt: x.systemPrompt,
      fallbackProvider: { name: "fallback" } as any, toolTurnAffinity: affinity ?? null, enableGoalDetection: x.goal,
      fixedExecutionStrategy: strategy, iterationHealth: x.health === undefined ? undefined : tracker,
    });
    await tick(); logs();
    return {
      calls, activePrompt: prepared.activePrompt, turnContext: prepared.turnContext,
      assignment: plain({ providerName: prepared.currentAssignment.providerName, modelId: prepared.currentAssignment.modelId, reason: prepared.currentAssignment.reason, role: prepared.currentAssignment.role, traceSource: prepared.currentAssignment.traceSource }),
      provider: (prepared.currentProvider as any).name, tools: prepared.currentToolNames,
      awareness: buildProviderHealthAwareness(tracker) ?? null,
    };
  });
}

// ── render ──────────────────────────────────────────────────────────────────
const LANGS = ["en", "tr", "de", "ja", "zh-CN", "xx", "EN", "e", ""];
const BLOCKED = ["Blocked checkpoint:", "blocked checkpoint:", "BLOCKED CHECKPOINT:", "Blocked checkpoint", " Blocked checkpoint:", "Status:"];
const rawText = () => pick([
  () => "",
  () => soup(6),
  () => `${pick(BLOCKED)} ${soup(4)}\nSuggested action: ${soup(5)}\nFiles touched: a.cs`,
  () => `${pick(BLOCKED)} ${soup(4)}\nsuggested ACTION:${pick(["", " ", "\n"])}${soup(3)}`,
  () => `${pick(BLOCKED)} ${soup(4)}\nSuggested action:   \nFiles touched: a.cs`,
  () => `Blocked checkpoint: ${"x".repeat(470 + int(40))}${"😀".repeat(20)}`,
  () => `**DONE**\n${soup(5)}`,
])();

const channelOf = (sent: any[]) => ({
  sendText: async (chatId: string, text: string) => { sent.push(plain(["text", chatId, text])); },
  sendMarkdown: async (chatId: string, markdown: string, options?: any) => { sent.push(plain(["markdown", chatId, markdown, options ?? null])); },
});
const managerOf = (sent: any[]) => new SessionManager({ channel: channelOf(sent), interactionPolicy: { get: () => undefined }, activeGoalTrees: new Map(), pendingResumeTrees: new Map(), instinctRetriever: null, eventEmitter: null });

for (let i = 0; i < 300; i++) {
  const x = {
    raw: rawText(), lang: pick(LANGS), visible: chance(0.95),
    response: maybe(0.5, () => ({ footer: pick(["", "⚠ learned: x", soup(3)]), attribution: { instinctIds: some(int(2), () => "i-1"), warnedRules: [], runId: maybe(0.5, () => "r-1") } })),
  };
  await rec.caseAsync(`emit ${i}`, "emit", x, async () => {
    const sent: any[] = [];
    const calls: any[] = [];
    const manager = managerOf(sent);
    const session: any = { messages: [], visibleMessages: [], lastActivity: new Date() };
    const deps: any = {
      sessionManager: manager, defaultLanguage: x.lang,
      runResponse: x.response === undefined && x.lang === "de" ? undefined : (chatId: string) => { calls.push(["response", chatId]); return x.response; },
    };
    const sanitized = sanitizeBlockedVisibleText(deps, x.raw);
    const out = await emitVisibleBoundary(deps, "chat-1", session, x.visible ? x.raw : undefined);
    await tick();
    return { sanitized, out, calls, sent, visible: plain(session.visibleMessages), logs: logs().filter((l) => !l.includes("Session persistence")) };
  });
}

for (let i = 0; i < 200; i++) {
  const x = {
    profile: maybe(0.6, () => ({ language: maybe(0.9, () => pick(LANGS)) ?? null })), store: chance(0.8), lang: pick(LANGS),
    manager: maybe(0.6, () => ({ interactiveTokenBudget: pick([-1, -2, 0, 500, 1499, 1500, 2500, 123456.5, null]) })),
    static: pick([-1, 0, 4000, 1_000_000]), used: pick([0, 499, 500, 501, 1499.9, 2500, 9_999_999, -500]),
  };
  await rec.caseAsync(`budget ${i}`, "budget", x, async () => {
    const sent: any[] = [];
    const calls: any[] = [];
    const session: any = { messages: [], visibleMessages: [], lastActivity: new Date() };
    const deps: any = {
      sessionManager: managerOf(sent), defaultLanguage: x.lang,
      userProfileStore: x.store ? { getProfile: (k: string) => { calls.push(["profile", k]); return x.profile && (x.profile.language === null ? {} : x.profile); } } : undefined,
      unifiedBudgetManager: () => x.manager && { getConfig: () => x.manager },
      taskConfig: { interactiveTokenBudget: x.static },
    };
    await portRenderInteractiveBudgetExceeded(deps, { identityKey: "user-1", chatId: "chat-1", session, cumulativeOutputTokens: x.used } as any);
    await tick();
    return { calls, sent, visible: plain(session.visibleMessages), logs: logs().filter((l) => !l.includes("Session persistence")) };
  });
}

const REASONS = ["max-iterations", "budget-exhausted:cost", "budget-exhausted:output-tokens", "verdict-stop:loop-detected", "verdict-stop:health", "provider-failure", "provider-stall:idle", "hard-timeout:x", "task-inactivity", "done", "failed", "end_turn", "completed", "blocked", "plan-review", "self-managed-write-rejected", "user-cancel", "parent-cancelled(max-iterations)", "parent-cancelled(parent-cancelled(provider-failure))", "parent-cancelled()", "parent-cancelled(x\ny)", "parent-cancelled(a) b", "x parent-cancelled(task-inactivity)"];
for (let i = 0; i < 200; i++) {
  const x = {
    lang: pick(LANGS), type: pick(["backoff", "ask_user", "show_plan", "run.ending", "run.ending", "run.ending", "intent.ack"]),
    reason: pick(REASONS), visibleText: pick(["", "  \n", " the plan ", soup(5)]),
  };
  rec.case(`event ${i}`, "event", x, () => {
    const out: any[] = [];
    renderInteractiveResilienceEvent({ type: x.type, reason: x.reason, visibleText: x.visibleText, question: "q", ms: 1, summary: "s" } as any, x.lang, (text, transient) => out.push([text, transient === true]));
    return out;
  });
}

rec.write();
