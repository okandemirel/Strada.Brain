// Records whole runs of the original: the real runner and control plane over the real engine port
// (createPort), with a scripted model stream and stand-in shell collaborators. A trace is every
// call into a collaborator on its microtask turn, then the result, the session and the log lines.
// The handler collaborators are dispatch.ts's (copied in by the generator of this file).
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, clean, int, maybe, pick, seed } from "../../sb-turn/W7-TURN1/common.js";
import { logs } from "../../sb-turn/W7-TURN1/logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { resetUnverifiableState } from "../../../../src/agents/autonomy/verifier-pipeline-unverifiable.js";
import { resetNoWorkEvidenceGates } from "../../../../src/agents/autonomy/verifier-pipeline.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";
import { FakeClock } from "../../../../src/agent-core/control/clock.js";
import { createControlPlane } from "../../../../src/agent-core/control/control-plane.js";
import { ModelGateway } from "../../../../src/agent-core/model/model-gateway.js";
import { V2AgentRunner } from "../../../../src/agent-core/runner/v2-agent-runner.js";
import { AgentEngine } from "../../../../src/agent-core/engine/agent-engine.js";

pin({ now: 1_800_000_000_000, seed });
let uuids = 0;
const crypto = createRequire(import.meta.url)("node:crypto");
crypto.randomUUID = () => `uuid-${++uuids}`;
syncBuiltinESMExports();
createLogger("debug", join(tmpdir(), "eng2-run.log"));
const rec = recorder("W7-ENG2-run");
const J = (v: any) => JSON.stringify(v, (_k, n) => (n === Infinity ? "inf" : n)) ?? "undefined";
const DEPS = { coreInstalled: true, corePath: "/core", modulesInstalled: true, modulesPath: "/modules", mcpInstalled: true, mcpPath: "/mcp", mcpVersion: "1.0.0", warnings: [] };
const TASK = { type: "code-generation", complexity: "moderate", criticality: "medium" };
const TOOLS = ["file_read", "file_write", "dotnet_build", "shell_exec"];

async function runWorld(world: any): Promise<string[]> {
  resetUnverifiableState();
  resetNoWorkEvidenceGates();
  const trace: string[] = [];
  let ticks = 0;
  let round = 0;
  let running = false;
  const spin = () => { if (running && !done && ticks < 4000) { ticks++; queueMicrotask(spin); } };
  // The acknowledgement race the port leaves out (W7-15) takes other turns: the count restarts
  // at the first call that follows it. Bus events are W7-ENG1's to compare.
  let acked = false;
  const push = (line: string) => {
    if (!acked && /^(aware|messageKey|endTask|settleResponse|clearCredits) /.test(line)) { acked = true; ticks = 0; }
    for (const entry of logs()) trace.push(`log ${entry}`);
    trace.push(`${ticks} ${line}`);
  };
  logs();
  uuids = 0;
  const replies: string[] = [...(world.replies ?? [])];
  let failures = 0;
  const thrown = (who: string) => { if (world.fail === who && ++failures > (world.failAt ?? 0)) throw new Error(`${who} broke`); };
  const fnv = (text: string) => {
    let h = 0x811c9dc5;
    for (let i = 0; i < text.length; i++) h = Math.imul(h ^ text.charCodeAt(i), 0x01000193) >>> 0;
    return h;
  };
  const provider = {
    name: "scripted",
    capabilities: {},
    chat: async (system: string, messages: any[], tools: any[]) => {
      const reply = replies.shift() ?? "{}";
      push(`chat ${J([system.slice(0, 60), fnv(system), messages.map((m) => [m.role, String(m.content).length, fnv(String(m.content))]), tools.length])}`);
      if (reply === "THROW") throw new Error("provider broke");
      return { text: reply, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 3, outputTokens: 2, totalTokens: 5 }, servedBy: world.served };
    },
  };
  const assignment = (role: string) => ({ role, providerName: `p-${role}`, modelId: `m-${role}`, provider, reason: "because" });
  const strategy = { task: world.task ?? TASK, planner: assignment("planner"), executor: assignment("executor"), reviewer: assignment("reviewer"), synthesizer: assignment("synthesizer"), usesMultipleProviders: false, providerPinned: false };
  const clarificationContext = {
    interactionConfig: { mode: "silent-first", heartbeatAfterMs: 1000, heartbeatIntervalMs: 1000, escalationPolicy: "hard-blockers-only" },
    toolMetadataByName: new Map([["file_read", { readOnly: true }]]),
  };
  const toolNames = TOOLS;
  const project = "/projects/eng2";
  const synthesize = async (params: any) => {
    push(`synthesize ${J([params.draft, params.systemPrompt, params.agentState.phase])}`);
    thrown("synthesize");
    return world.synth ?? `final: ${params.draft}`;
  };
  const handlers: any = {
    getReviewerAssignment: (identityKey: string) => { push(`getReviewerAssignment ${identityKey}`); thrown("reviewer"); return strategy.reviewer; },
    classifyTask: (prompt: string) => { push(`classifyTask ${J(prompt)}`); return strategy.task; },
    buildSupervisorRolePrompt: (_s: any, a: any) => { thrown("role"); return `role:${a.role}`; },
    systemPrompt: "SYSTEM",
    clarificationContext,
    stripInternalDecisionMarkers: (text: any) => String(text ?? "").replace(/\*\*[A-Z_]+\*\*/g, "").trim(),
    interactionPolicy: { requirePlanReview: (...args: any[]) => { push(`requirePlanReview ${J(args)}`); thrown("plan"); } },
    isAutonomousActive: (chatId: string) => { push(`isAutonomousActive ${chatId}`); thrown("autonomous"); return !!world.autonomous; },
    formatPlanReviewMessage: (draft: string) => `PLAN:\n${draft}`,
    recordExecutionTrace: (p: any) => { push(`trace ${J([p.phase, p.source, p.assignment.role])}`); thrown("trace"); },
    recordAuxiliaryUsage: (name: string, usage: any, _h: any, model?: string) => { push(`usage ${J([name, usage?.totalTokens, model])}`); thrown("usage"); },
    recordPhaseOutcome: (p: any) => { push(`outcome ${J([p.phase, p.source, p.status, p.reason, p.telemetry])}`); thrown("outcome"); },
    buildPhaseOutcomeTelemetry: (p: any) => { thrown("depsTelemetry"); return { verifierDecision: p.verifierDecision }; },
    recordRuntimeArtifactEvaluation: (p: any) => { push(`artifact ${J([p.taskRunId, p.decision, p.summary, p.failureReason])}`); thrown("artifact"); },
    getTaskRunId: () => "run-1",
    synthesizeUserFacingResponse: synthesize,
    runVisibilityReview: async (p: any) => {
      push(`visibilityReview ${J([p.draft, p.canInspectLocally])}`);
      thrown("visibility");
      return { decision: world.visibility ?? null, usage: undefined };
    },
    executeToolCalls: async (chatId: string, calls: any[], options: any) => {
      push(`execute ${J([chatId, calls, options.mode, options.identityKey, options.touchedFiles])}`);
      if (world.armed) push(`options ${J([options.taskPrompt, options.sessionMessages.length, options.agentState.phase, options.strategy.reviewer.role, options.workspaceLease?.id])}`);
      thrown("execute");
      if (world.delegate?.none) return [];
      return calls.map((c) => ({ toolCallId: c.id, content: world.delegate?.content ?? "delegate says: check the loader", isError: !!world.delegate?.isError, metadata: world.delegate?.worker && { workerResult: world.delegate.worker } }));
    },
    phaseRefuses: () => !!world.phaseRefuses,
    getLogRingBuffer: () => [],
    buildStructuredProgressSignal: (prompt: string, title: string, signal: any, language?: string) => {
      push(`depsSignal ${J([prompt, title, language])}`);
      thrown("depsSignal");
      return { ...signal, userSummary: `d:${signal.message}` };
    },
  };
  const sm = new SessionManager({
    channel: { sendText: async () => {}, sendMarkdown: async (chatId: string, text: string) => { push(`send ${J([chatId, text])}`); thrown("send"); } },
    interactionPolicy: { get: () => undefined },
    activeGoalTrees: new Map(), pendingResumeTrees: new Map(), instinctRetriever: null, eventEmitter: null,
  } as any);
  let scope: any;
  const instinctIds = new Map<string, string[]>();
  const builder = {
    activeGoalTrees: new Map(), projectPath: project, defaultLanguage: "en", systemPrompt: "base",
    taskClassifier: { classify: () => TASK }, toolMetadataByName: new Map(), toolDefinitions: [],
  };
  const definitions = TOOLS.map((name) => ({ name, description: `the ${name} tool`, input_schema: { type: "object", properties: {} } }));
  let toolTurns = 0;
  const engineDeps: any = {
    ...handlers,
    resolveTaskRunId: (_c?: string, explicit?: string) => explicit ?? "run-1",
    getSupervisorRoutingContext: () => ({
      providerManager: { getProvider: () => provider },
      taskClassifier: { classify: () => TASK },
      metrics: undefined,
    }),
    providerRouter: {
      recordPhaseOutcome: (r: any) => { push(`router ${J([r.provider, r.role, r.phase, r.source, r.status, r.reason])}`); thrown("router"); },
      recordExecutionTrace: (r: any) => { push(`routerTrace ${J([r.provider, r.role, r.phase, r.source])}`); thrown("routerTrace"); },
    },
    metricsRecorder: world.noMetrics ? undefined : {
      startTask: (t: any) => { push(`startTask ${J([t.sessionId ?? t.chatId, t.taskType])}`); return "metric-1"; },
      endTask: (id: string, r: any) => { push(`endTask ${J([id, r.agentPhase, r.iterations, r.toolCallCount, r.hitMaxIterations, r.terminatedByIterationBudget])}`); thrown("endTask"); },
    },
    metrics: undefined,
    rateLimiter: undefined,
    sessionManager: sm,
    defaultLanguage: "en",
    userProfileStore: undefined,
    providerManager: {
      getProvider: () => provider,
      getActiveInfo: () => ({ providerName: "scripted", model: "m-1", isDefault: true }),
      getProviderCapabilities: () => undefined,
      listAvailable: () => (world.providers ?? ["a", "b"]).map((name: string) => ({ name })),
    },
    projectPath: () => project,
    systemPrompt: () => "SYSTEM",
    taskClassifier: { classify: () => TASK, classifyToolCall: () => TASK },
    progressAssessmentEnabled: false,
    taskManager: () => null,
    interactionPolicy: { requirePlanReview: (...args: any[]) => { push(`requirePlanReview ${J(args)}`); thrown("gate"); } },
    buildInterventionDeps: (getSystemPrompt?: () => string) => { push(`buildInterventionDeps ${J(getSystemPrompt?.())}`); return handlers; },
    buildStructuredProgressSignal: (_p: string, _t: string, signal: any) => ({ ...signal, userSummary: `s:${signal.message}` }),
    getClarificationContext: () => clarificationContext,
    synthesizeUserFacingResponse: synthesize,
    runProactiveGoalDecomposition: async (o: any) => {
      push(`proactive ${J([o.conversationScope, o.userMessage, o.chatId, o.agentState.phase])}`);
      thrown("proactive");
      return world.decomposed ? { ...o.agentState, phase: "executing" } : o.agentState;
    },
    runReactiveGoalDecomposition: async (o: any) => { push(`reactive ${J([o.conversationScope, o.chatId, o.responseText])}`); },
    stradaDeps: () => DEPS,
    soulLoader: undefined,
    instinctRetriever: undefined,
    embeddingProvider: undefined,
    modelIntelligence: undefined,
    dmPolicy: undefined,
    currentSessionInstinctIds: instinctIds,
    autonomousDefaultEnabled: false,
    autonomousDefaultHours: 24,
    getContextBuilderContext: () => builder,
    getTaskExecutionContext: () => scope,
    withTaskExecutionContext: async (context: any, run: () => Promise<unknown>) => {
      push(`scope ${J([context.chatId, context.userId, context.identityKey, context.taskRunId, context.delegated])}`);
      scope = context;
      return await run();
    },
    buildFreshRunSession: (request: any, queryText: string, vision: boolean) => {
      push(`freshSession ${J([request.mode, queryText, !!vision])}`);
      return { messages: [{ role: "user", content: queryText }], visibleMessages: [], lastActivity: new Date(0) };
    },
    maybeUpdateUserProfileFromPrompt: async (c: string, k: string, q: string, u?: string) => { push(`profile ${J([c, k, q, u])}`); thrown("profile"); },
    noteGuidanceShown: () => {},
    errorLearningHooks: undefined,
    monitorLifecycle: () => (world.monitor ? {
      requestStart: (...a: any[]) => { push(`monitor requestStart ${J(a)}`); },
      requestEnd: (...a: any[]) => { push(`monitor requestEnd ${J(a)}`); },
      joinEpisode: (...a: any[]) => { push(`monitor join ${J(a)}`); },
      joinEpisodeEnd: (...a: any[]) => { push(`monitor joinEnd ${J(a)}`); thrown("joinEnd"); },
      goalDecomposed: () => {}, goalRestructured: () => {},
      stepBatch: (...a: any[]) => { push(`monitor step ${J(a)}`); },
    } : undefined),
    emitPlainLoopStep: (p: any) => { push(`plainStep ${J([p.conversationScope, p.batchIndex, p.toolLabel, p.priorBatchFailed])}`); thrown("plainStep"); },
    buildWorkerToolDefinitions: () => definitions,
    buildTaskAwareProvider: (name: string, _t: any, phase: string) => { push(`aware ${J([name, phase])}`); return null; },
    maybeCompactSession: (_s: any, name: string, model: any, system: string, chars: number) => { push(`compact ${J([name, model, fnv(system), chars])}`); },
    executeToolCalls: async (chatId: string, calls: any[], options: any) => {
      const turn = world.turnResults?.[Math.min(toolTurns++, world.turnResults.length - 1)] ?? {};
      push(`execute ${J([chatId, calls, options.mode, options.userId, options.identityKey, options.taskPrompt, options.sessionMessages.length, options.agentState.phase, options.touchedFiles])}`);
      thrown("execute");
      return calls.map((c, i) => ({ toolCallId: c.id, content: turn.content?.[i] ?? `${c.name} done`, isError: !!turn.errors?.[i] }));
    },
    emitToolResult: (c: string, call: any, result: any) => { push(`emit ${J([c, call.id, result.isError])}`); },
    buildToolBatchProgressSignal: (p: any) => { push(`progress ${J([p.prompt, p.title, p.toolCalls.length, p.language])}`); thrown("progress"); return { kind: "analysis", message: `${p.toolCalls.length} calls` }; },
    consensusManager: world.consensus ? {
      mode: "always",
      shouldConsult: () => { push("shouldConsult"); return "review"; },
      verify: async () => { push("verify"); return { agreed: world.consensus.agreed, strategy: "review", reasoning: world.consensus.reasoning, reviewerUsage: undefined }; },
    } : undefined,
    confidenceEstimator: world.consensus ? { estimate: () => 0.5 } : undefined,
    saveBudgetExceededCheckpoint: async (p: any) => { push(`budgetCheckpoint ${J([p.taskId, p.used, p.budget])}`); },
    saveRollingCheckpoint: async (p: any) => { push(`rollingCheckpoint ${J([p.taskId, p.epoch])}`); },
    clearRunCheckpoint: world.noClear ? undefined : async (id: string) => { push(`clearCheckpoint ${id}`); thrown("clear"); },
    portOnEpochRollover: (continued: boolean, epoch: number) => { push(`rollover ${J([continued, epoch])}`); },
    recordInRunTrajectoryCredit: (p: any) => { push(`credit ${J([p.chatId, p.taskDescription, p.success, p.stepResults.length])}`); thrown("credit"); },
    settleRunResponse: (c: string, mode: string) => { push(`settleResponse ${J([c, mode])}`); },
    settleGoalTree: (c: string, status: string) => { push(`settleTree ${J([c, status])}`); },
    clearRunInstinctCredits: (c: string, t: any, run?: string) => { push(`clearCredits ${J([c, t, run])}`); },
    mapTerminalReasonToMessageKey: (reason: string | undefined, status: string) => { push(`messageKey ${J([reason, status])}`); return world.messageKey; },
    createGateway: () => new ModelGateway(stream as any),
    phaseRefuses: (name: string, phase: string) => { push(`phaseRefuses ${J([name, phase])}`); return !!world.refuse && name === world.refuse; },
    unifiedBudgetManager: () => undefined,
    taskConfig: {
      interactiveMaxIterations: world.limit, backgroundEpochMaxIterations: world.limit, interactiveTokenBudget: world.budget ?? -1,
      backgroundAutoContinue: false, interactiveAutoContinue: false, backgroundMaxEpochs: 1,
      concurrencyLimit: 1, messageBurstWindowMs: 0, messageBurstMaxMessages: 1,
    },
    streamInitialTimeoutMs: 600_000,
    streamStallTimeoutMs: 300_000,
  };

  let turns = 0;
  let seen: any;
  const stream = async (_chatId: string, system: string, session: any, _p: any, tools: any[], _signal?: AbortSignal, _live?: any, _clock?: any, turnContext?: string) => {
    seen = session;
    const turn = world.turns[Math.min(turns++, world.turns.length - 1)];
    push(`stream ${J([fnv(system), fnv(turnContext ?? ""), session.messages.length, fnv(J(session.messages)), tools.map((t) => t.name)])}`);
    push(`last ${J(session.messages.at(-1))}`);
    if (turn.throws) throw new Error(turn.throws);
    const toolCalls = (turn.calls ?? []).map((c: any) => ({ id: c.id, name: c.name, input: c.input }));
    return { text: turn.text, toolCalls, stopReason: toolCalls.length ? "tool_use" : "end_turn", usage: { inputTokens: 7, outputTokens: turn.output ?? 5, totalTokens: 7 + (turn.output ?? 5) } };
  };

  const engine = new AgentEngine(engineDeps);
  const { port, gateway, seed: policySeed, createHealthCore } = engine.createPort();
  const clock = new FakeClock(1000);
  const controlPlane = createControlPlane({ clock, seed: policySeed, createHealthCore });
  const runner = new V2AgentRunner({ controlPlane: controlPlane as any, gateway, orchestratorPort: port, clock });
  const abort = new AbortController();
  const request: any = {
    prompt: world.prompt, chatId: "chat-1", channelType: "web", userId: world.userId, conversationId: world.conversationId,
    taskRunId: world.taskRunId,
  };
  const io: any = { mode: world.mode, onEvent: () => {}, deliverFinal: () => {}, externalSignal: abort.signal };
  if (world.cancelled) abort.abort();

  await new Promise((resolve) => setImmediate(resolve));
  logs();
  let done = false;
  running = true;
  queueMicrotask(spin);
  runner.run(request, io).then(
    (r) => {
      done = true;
      push(`result ${J([r.status, r.finalText, r.finalSummary, r.reason ?? null, r.provider, r.model ?? null, r.catalogVersion, r.assignmentVersion, r.touchedFiles, r.toolTrace, r.terminalState.phase, r.terminalState.iteration, r.terminalState.stepResults.length])}`);
    },
    (e) => { done = true; push(`threw ${e.message}`); },
  );
  // A run that waits out a backoff sleeps on the pinned clock: it is moved on once the turns the
  // count allows are used up and the run has still not ended. Real time bounds the wait.
  const limit = process.hrtime.bigint() + 60_000_000_000n;
  while (!done) {
    await new Promise((resolve) => setImmediate(resolve));
    if (!done && ticks >= 4000) { clock.advance(60_000); ticks = 0; queueMicrotask(spin); }
    if (process.hrtime.bigint() > limit) throw new Error("the run does not end");
  }
  running = false;
  done = true;
  ticks = 0;
  if (seen) {
    push(`session ${J(seen.messages)}`);
    push(`visible ${J(sm.getVisibleTranscript(seen))}`);
    push(`snapshot ${J(seen.lastJournalSnapshot)}`);
  }
  push(`instincts ${J([...instinctIds])}`);
  return trace;
}

const NAMES = TOOLS;
const PROMPTS = ["Fix the loader in Assets/Scripts/Game.cs", "what does the loader do?", "add a jump to the player", "Kayıt ekle 𝔘", ""];
const TEXTS = ["", "Done.", "**DONE** the loader is fixed.", "I will look at the file.", "1. read\n2. write\n3. build", "What name should it have?", "**CONTINUE**", "**REPLAN** that failed", "Blocked: I need the key."];
function world(i: number) {
  const calls = (n: number, turn: number) => Array.from({ length: n }, (_, k) => {
    const name = pick(NAMES);
    return { id: `t${turn}-${k}`, name, input: name === "shell_exec" ? { command: "ls" } : name === "dotnet_build" ? {} : { path: pick(["a.cs", "b.cs"]), content: "x" } };
  });
  const turns = Array.from({ length: 1 + int(4) }, (_, turn) => ({
    text: pick(TEXTS), calls: chance(0.6) ? calls(1 + int(3), turn) : [], throws: maybe(0.05, () => "provider broke"), output: maybe(0.2, () => int(400)),
  }));
  turns.push({ text: pick(["**DONE** all of it works.", "Done."]), calls: [], throws: undefined, output: undefined });
  return {
    mode: pick(["interactive", "background", "worker", "supervisor-node"]),
    prompt: pick(PROMPTS), turns, limit: pick([2, 4, 8, 20]), budget: maybe(0.1, () => 20),
    turnResults: Array.from({ length: 1 + int(3) }, () => ({ errors: [chance(0.25), chance(0.25)], content: maybe(0.3, () => [pick(["Build succeeded.", "error CS0103: nope", "x".repeat(20)])]) })),
    refuse: maybe(0.15, () => pick(NAMES)),
    consensus: maybe(0.2, () => ({ agreed: chance(0.5), reasoning: maybe(0.7, () => "the build was not run") })),
    providers: maybe(0.3, () => ["a"]),
    userId: maybe(0.5, () => "user-9"), conversationId: maybe(0.3, () => "conv-2"), taskRunId: maybe(0.4, () => " run-7 "),
    decomposed: chance(0.5), monitor: chance(0.5), noClear: chance(0.3), noMetrics: chance(0.3), cancelled: chance(0.05),
    messageKey: maybe(0.5, () => "provider_failing"),
    fail: maybe(0.15, () => pick(["execute", "profile", "progress", "plainStep", "credit", "endTask", "joinEnd", "proactive", "router", "routerTrace", "clear", "synthesize", "send"])),
    failAt: maybe(0.3, () => int(3)),
    replies: maybe(0.2, () => [pick(["{}", '{"decision":"approve"}', "THROW"])]),
  };
}
const COUNT = Number(process.env["SB_COUNT"] ?? 300);
for (let i = 0; i < COUNT; i++) {
  const w = world(i);
  await rec.caseAsync(`${w.mode} ${i}`, "world", w, () => runWorld(w));
}
rec.write();
