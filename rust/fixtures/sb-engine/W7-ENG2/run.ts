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
import { taughtBy } from "./check-taught.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { resetUnverifiableState } from "../../../../src/agents/autonomy/verifier-pipeline-unverifiable.js";
import { resetNoWorkEvidenceGates } from "../../../../src/agents/autonomy/verifier-pipeline.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";
import { FakeClock } from "../../../../src/agent-core/control/clock.js";
import { createControlPlane } from "../../../../src/agent-core/control/control-plane.js";
import { ModelGateway } from "../../../../src/agent-core/model/model-gateway.js";
import { V2AgentRunner } from "../../../../src/agent-core/runner/v2-agent-runner.js";
import { AgentEngine } from "../../../../src/agent-core/engine/agent-engine.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { installModelSelector, ModelSelector } from "../../../../src/agents/providers/selection/model-selector.js";
import { checkWorlds } from "./check-worlds.js";

pin({ now: 1_800_000_000_000, seed });
let uuids = 0;
const crypto = createRequire(import.meta.url)("node:crypto");
crypto.randomUUID = () => `uuid-${++uuids}`;
syncBuiltinESMExports();
// "no-logger": worlds in a process whose logger was never made.
if (process.env["SB_ENG2_CHECK"] !== "no-logger") createLogger("debug", join(tmpdir(), "eng2-run.log"));
const rec = recorder("W7-ENG2-run");
const J = (v: any) => JSON.stringify(v, (_k, n) => (n === Infinity ? "inf" : n)) ?? "undefined";
const DEPS = { coreInstalled: true, corePath: "/core", modulesInstalled: true, modulesPath: "/modules", mcpInstalled: true, mcpPath: "/mcp", mcpVersion: "1.0.0", warnings: [] };
const TASK = { type: "code-generation", complexity: "moderate", criticality: "medium" };
const TOOLS = ["file_read", "file_write", "dotnet_build", "shell_exec"];

/** Set by check.ts: the worlds of check-worlds.ts, whose `x` arms what the others leave out. */
const CHECK = process.env["SB_ENG2_CHECK"] !== undefined;

async function runWorld(world: any): Promise<string[]> {
  const x = world.x ?? {};
  ProviderHealthRegistry.resetInstance();
  if (x.cooled) ProviderHealthRegistry.getInstance().recordQuotaExhausted(x.cooled, "quota exhausted");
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
  // A pin's health check awaits a dynamic import, whose turns are the module loader's: the count
  // restarts at the first call after the pin is built.
  let pinning = false;
  const push = (line: string) => {
    if (pinning && !line.startsWith("threw ")) { pinning = false; ticks = 0; }
    if (/^(primary|picked) /.test(line)) pinning = true;
    if (!acked && /^(aware|budgetCheckpoint|messageKey|endTask|settleResponse|clearCredits) /.test(line)) { acked = true; ticks = 0; }
    for (const entry of logs()) trace.push(`log ${entry}`);
    trace.push(`${x.untimed ? "-" : ticks} ${line}`);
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
  const pinned = { ...provider, name: "pinned", capabilities: { vision: !!x.vision } };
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
    memoryManager: x.memory ? {
      storeConversation: async (chatId: string, summary: string, options: any) => { push(`store ${J([chatId, summary.length, options])}`); return { kind: "ok", value: "m-1" }; },
    } : undefined,
  } as any);
  if (x.history || x.owner) {
    const session = sm.getOrCreateSession("chat-1");
    for (let i = 0; i < (x.history ?? 0); i++) session.messages.push({ role: i % 2 ? "assistant" : "user", content: `old ${i}` } as any);
    session.memoryOwnerId = x.owner;
  }
  const profile = x.profile && {
    chatId: "chat-1", displayName: "Ada", language: x.profile.language ?? "en", activePersona: x.profile.persona ?? "default",
    preferences: x.profile.preferences ?? {}, lastTopics: [], firstSeenAt: 1, lastSeenAt: 2,
  };
  let profileReads = 0;
  const profiles = x.profile || x.noProfile ? {
    getProfile: (key: string) => {
      push(`getProfile ${J(key)}`);
      thrown("getProfile");
      return !profile || (x.profile.late && profileReads++ === 0) ? null : profile;
    },
    touchLastSeen: (key: string) => { push(`touch ${J(key)}`); thrown("touch"); },
    resolveLinkedIdentity: (channel: string, user: string) => { push(`linked ${J([channel, user])}`); return x.linked ?? null; },
    setAutonomousMode: async (key: string, on: boolean, until?: number) => { push(`setAutonomous ${J([key, on, until === undefined ? null : until - Date.now()])}`); thrown("setAutonomous"); },
    isAutonomousMode: async (key: string) => { push(`isAutonomous ${J(key)}`); thrown("isAutonomous"); return x.auto ?? { enabled: false }; },
  } : undefined;
  const lease: any = x.lease ? { id: "lease-1", kind: "copy", sourceRoot: project, leaseRoot: "/leases", path: "/leases/one", createdAt: 1, commit: async () => ({}), release: async () => {} } : undefined;
  const stops: Array<() => void> = [];
  if (x.substitute) {
    const chooser: any = { choose: () => undefined, trial: () => undefined, standing: () => ({ label: "unproven", n: 0, price: "unknown" }), stands: () => true };
    const selector = new ModelSelector(chooser, () => {}, Date.now);
    selector.assign(world.taskRunId, { pick: { seat: x.substitute.seat, model: x.substitute.model, newcomer: false, accountListedModel: false, why: "better" }, baseline: { seat: "scripted", model: "m-1" }, assigned: true } as any);
    stops.push(installModelSelector(selector));
  }
  const taught = x.untimed ? taughtBy(x) : undefined;
  if (taught) stops.push(taught.stop);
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
      startTask: (t: any) => {
        push(`startTask ${J([t.sessionId ?? t.chatId, t.taskType])}`);
        if (world.x) push(`startTask more ${J([t.taskDescription, t.parentTaskId, t.instinctIds])}`);
        return "metric-1";
      },
      endTask: (id: string, r: any) => { push(`endTask ${J([id, r.agentPhase, r.iterations, r.toolCallCount, r.hitMaxIterations, r.terminatedByIterationBudget])}`); thrown("endTask"); },
    },
    metrics: undefined,
    rateLimiter: undefined,
    sessionManager: sm,
    defaultLanguage: x.language ?? "en",
    userProfileStore: profiles,
    providerManager: {
      getProvider: () => provider,
      getActiveInfo: () => (x.noActive ? null : { providerName: "scripted", model: "m-1", isDefault: true }),
      getProviderCapabilities: (name: string, model?: string) => {
        if (world.x) push(`capabilities ${J([name, model])}`);
        return x.contextWindow && { maxTokens: 1000, streaming: true, structuredStreaming: false, toolCalling: true, vision: false, systemPrompt: true, contextWindow: x.contextWindow };
      },
      ...(world.x ? {
        getPrimaryProviderByName: (name: string, model?: string) => { push(`primary ${J([name, model])}`); thrown("primary"); return x.unknownPin ? null : pinned; },
        buildPickedProvider: (pick: any, baseline: any, order?: any) => { push(`picked ${J([pick.seat, pick.model, baseline, order])}`); return x.substitute?.unbuildable ? undefined : pinned; },
      } : {}),
      listAvailable: () => (world.providers ?? ["a", "b"]).map((name: string) => ({ name })),
    },
    projectPath: () => project,
    systemPrompt: () => "SYSTEM",
    taskClassifier: { classify: () => TASK, classifyToolCall: () => TASK },
    progressAssessmentEnabled: false,
    taskManager: () => (x.tasks ? {} : null),
    buildFixedSupervisorExecutionStrategy: (prompt: string, key: string, name: string, model: any, run: any) => {
      push(`fixedStrategy ${J([prompt, key, name, model, run.name])}`);
      thrown("fixedStrategy");
      const all = (role: string) => ({ role, providerName: name, modelId: model, provider: run, reason: "pinned" });
      return { task: TASK, planner: all("planner"), executor: all("executor"), reviewer: all("reviewer"), synthesizer: all("synthesizer"), usesMultipleProviders: false, providerPinned: true };
    },
    vaultRegistry: x.vaults && {
      list: () => x.vaults.map((v: any) => ({
        id: v.id,
        query: async (q: any) => {
          push(`vault ${J([v.id, q.text, q.topK, q.budgetTokens, q.focusFiles])}`);
          if (v.throws) throw new Error("vault broke");
          return { hits: v.hits.map((h: any) => ({ chunk: h })) };
        },
      })),
    },
    conformanceEnabled: x.conformance,
    conformanceFrameworkPathsOnly: x.frameworkOnly,
    ...(x.thresholds ?? {}),
    maxIterations: x.maxIterations,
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
    soulLoader: taught?.soul,
    instinctRetriever: taught?.retriever,
    embeddingProvider: x.embed && {
      name: "embedder", dimensions: 2,
      embed: async (texts: string[]) => {
        push(`embed ${J(texts)}`);
        if (x.embed === "throws") throw new Error("embedder broke");
        return { embeddings: x.embed === "empty" ? [] : [[0.5, 0.25]], usage: { totalTokens: 1 } };
      },
    },
    modelIntelligence: x.known && { getModelInfo: (id: string) => { push(`modelInfo ${J(id)}`); return { contextWindow: x.known }; } },
    dmPolicy: x.dm && {
      isAutonomousActive: (chat: string, user?: string) => { push(`dmActive ${J([chat, user])}`); return !!x.dm.active; },
      initFromProfile: (chat: string, p: any, user?: string) => { push(`initFromProfile ${J([chat, p.autonomousMode, p.autonomousExpiresAt, user])}`); },
    },
    currentSessionInstinctIds: instinctIds,
    autonomousDefaultEnabled: !!x.autoDefault,
    autonomousDefaultHours: x.autoHours ?? 24,
    getContextBuilderContext: () => builder,
    getTaskExecutionContext: () => scope,
    withTaskExecutionContext: async (context: any, run: () => Promise<unknown>) => {
      push(`scope ${J([context.chatId, context.userId, context.identityKey, context.taskRunId, context.delegated])}`);
      if (world.x) push(`scope more ${J([context.conversationId])}`);
      scope = context;
      return await run();
    },
    buildFreshRunSession: (request: any, queryText: string, vision: boolean) => {
      push(`freshSession ${J([request.mode, queryText, !!vision])}`);
      if (world.x) push(`freshSession more ${J([request.assignedProvider, request.assignedModel, request.monitorScope, request.parentMetricId, request.workspacePolicy, request.goalContext, request.workspaceLease?.id, request.workspaceLeaseRetained, request.instinctOwner])}`);
      const old = Array.from({ length: x.history ?? 0 }, (_, i) => ({ role: i % 2 ? "assistant" : "user", content: `old ${i}` }));
      return { messages: [...old, { role: "user", content: queryText }], visibleMessages: [], lastActivity: new Date(0) };
    },
    maybeUpdateUserProfileFromPrompt: async (c: string, k: string, q: string, u?: string, channel?: string) => {
      push(`profile ${J([c, k, q, u])}`);
      if (world.x) push(`profile more ${J([channel])}`);
      thrown("profile");
    },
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
      if (world.x) push(`execute more ${J([options.recallUserId, options.projectPathOverride, options.workingDirectoryOverride, options.workspaceLease?.id, options.goalContext, options.strategy?.executor.providerName])}`);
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
    portOnEpochRollover: (continued: boolean, epoch: number, _state: any, c: any) => {
      push(`rollover ${J([continued, epoch])}`);
      if (world.x) push(`context ${J([c.profileLanguage, c.progressLanguage, c.progressTitle, c.memoryOwnerId, c.userId, c.identityKey, c.conversationScope, c.joinsParentEpisode, c.workerMonitorScope, c.realTreeRun, c.workspaceLease?.id, c.workspaceLeaseRetained, c.goalContext, c.toolExecMode, c.metricId, c.requestText, c.channelType, c.fixedExecutionStrategy?.executor.providerName, c.cumulativeOutputTokens, c.plainLoopStepIndex, c.goalsDecomposed, c.lastToolNames, c.fixedExecutionStrategy?.executor.substitution?.pick.model])}`);
    },
    recordInRunTrajectoryCredit: (p: any) => { push(`credit ${J([p.chatId, p.taskDescription, p.success, p.stepResults.length])}`); thrown("credit"); },
    noteGuidanceShown: (c: string, ids: string[], run?: string) => { push(`guidance ${J([c, ids, run])}`); },
    settleRunResponse: (c: string, mode: string) => { push(`settleResponse ${J([c, mode])}`); },
    settleGoalTree: (c: string, status: string) => { push(`settleTree ${J([c, status])}`); },
    clearRunInstinctCredits: (c: string, t: any, run?: string) => { push(`clearCredits ${J([c, t, run])}`); },
    mapTerminalReasonToMessageKey: (reason: string | undefined, status: string) => { push(`messageKey ${J([reason, status])}`); return world.messageKey; },
    createGateway: () => new ModelGateway(stream as any),
    phaseRefuses: (name: string, phase: string) => { push(`phaseRefuses ${J([name, phase])}`); return !!world.refuse && name === world.refuse; },
    unifiedBudgetManager: () => x.dollars && {
      getInteractiveTokenBudget: () => world.budget ?? -1,
      getSnapshot: () => ({ global: { daily: { limitUsd: x.dollars.limit, usedUsd: x.dollars.used }, monthly: { limitUsd: 0, usedUsd: 0 } } }),
    },
    taskConfig: {
      interactiveMaxIterations: world.limit, backgroundEpochMaxIterations: world.limit, interactiveTokenBudget: world.budget ?? -1,
      backgroundAutoContinue: !!x.continues, interactiveAutoContinue: !!x.continues, backgroundMaxEpochs: x.epochs ?? 1,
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
    return { text: turn.text, toolCalls, stopReason: toolCalls.length ? "tool_use" : "end_turn", usage: { inputTokens: 7, outputTokens: turn.output ?? 5, totalTokens: 7 + (turn.output ?? 5), ...(turn.cached && { cacheReadInputTokens: turn.cached }) }, servedBy: turn.served };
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
    ...(x.request ?? {}),
    ...(lease && { workspaceLease: lease }),
    ...(x.usage && { onUsage: (u: any) => push(`onUsage ${J([u.provider, u.model, u.inputTokens, u.outputTokens, u.cacheCreationInputTokens, u.cacheReadInputTokens])}`) }),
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
  // Where turns are not counted, a run silent for 200 real milliseconds is taken to be waiting.
  const limit = process.hrtime.bigint() + 60_000_000_000n;
  let heard = [0, process.hrtime.bigint()] as [number, bigint];
  while (!done) {
    await new Promise((resolve) => setImmediate(resolve));
    if (trace.length !== heard[0]) heard = [trace.length, process.hrtime.bigint()];
    const waits = x.untimed ? process.hrtime.bigint() - heard[1] > 200_000_000n : ticks >= 4000;
    if (waits) heard = [trace.length, process.hrtime.bigint()];
    if (!done && waits) { clock.advance(60_000); ticks = 0; queueMicrotask(spin); }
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
  for (const stop of stops) stop();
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
const COUNT = Number(process.env["SB_COUNT"] ?? (CHECK ? 160 : 300));
for (let i = 0; i < COUNT; i++) {
  const w = CHECK ? checkWorlds(world(i), process.env["SB_ENG2_CHECK"] === "taught") : world(i);
  await rec.caseAsync(`${w.mode} ${i}`, "world", w, () => runWorld(w));
}
rec.write();
