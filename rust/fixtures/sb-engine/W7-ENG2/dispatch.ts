// Records the port's reflection, end-turn, plan and parse dispatch over the real handlers and a
// real session manager: every call into a collaborator, on its microtask turn, then the result.
// The collaborators of the handlers are those of W7-TURN2/handlers.ts.
import { mkdirSync, mkdtempSync, realpathSync, writeFileSync } from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, clean, int, maybe, pick, seed } from "../../sb-turn/W7-TURN1/common.js";
import { logs } from "../../sb-turn/W7-TURN1/logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { createInitialState, AgentPhase } from "../../../../src/agents/agent-state.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";
import { SelfVerification } from "../../../../src/agents/autonomy/self-verification.js";
import { StradaConformanceGuard } from "../../../../src/agents/autonomy/strada-conformance.js";
import { ControlLoopTracker } from "../../../../src/agents/autonomy/control-loop-tracker.js";
import { recordUnverifiedNotice, unverifiableRunKey, resetUnverifiableState } from "../../../../src/agents/autonomy/verifier-pipeline-unverifiable.js";
import { SessionManager } from "../../../../src/agents/orchestrator-session-manager.js";
import { waitingPersonOf } from "../../../../src/agents/orchestrator-write-gate.js";
import {
  portDispatchReflection, portDispatchEndTurn, portHandlePlanPhase, portParseReflectionDecision,
} from "../../../../src/agent-core/engine/reflection.js";

pin({ now: 1_800_000_000_000, seed });
let uuids = 0;
const crypto = createRequire(import.meta.url)("node:crypto");
crypto.randomUUID = () => `uuid-${++uuids}`;
syncBuiltinESMExports();
createLogger("debug", join(tmpdir(), "eng2-dispatch.log"));
const rec = recorder("W7-ENG2-dispatch");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
const turn = () => new Promise((resolve) => setImmediate(resolve));

const project = realpathSync.native(mkdtempSync(join(tmpdir(), "eng2-")));
mkdirSync(join(project, "Assets/Scripts"), { recursive: true });
writeFileSync(join(project, "Assets/Scripts/Game.cs"), "class Game {}");
const DEPS = { coreInstalled: true, corePath: "/core", modulesInstalled: true, modulesPath: "/modules", mcpInstalled: true, mcpPath: "/mcp", mcpVersion: "1.0.0", warnings: [] };

const TASK = { type: "code-generation", complexity: "moderate", criticality: "medium" };

async function runWorld(world: any): Promise<string[]> {
  resetUnverifiableState();
  const trace: string[] = [];
  let ticks = 0;
  let running = false;
  const spin = () => { if (running && ticks < 400) { ticks++; queueMicrotask(spin); } };
  const push = (line: string) => {
    for (const entry of logs()) trace.push(`log ${entry}`);
    trace.push(`${ticks} ${line.split(project).join("<root>")}`);
  };
  logs();
  uuids = 0;
  const replies: string[] = [...(world.replies ?? [])];
  let failures = 0;
  // `failAt` lets the first calls through.
  const thrown = (who: string) => { if (world.fail === who && ++failures > (world.failAt ?? 0)) throw new Error(`${who} broke`); };

  // FNV-1a over UTF-16 units: the whole text is compared, a split pair included.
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

  const journal = new ExecutionJournal(world.prompt);
  const verification = new SelfVerification();
  for (const path of world.writes ?? []) verification.track("file_write", { path, content: "x" }, { toolCallId: "w", content: "ok", isError: false });
  if (world.built) verification.track("dotnet_build", {}, { toolCallId: "b", content: "Build succeeded.", isError: false });
  const conformance = new StradaConformanceGuard(DEPS as any, { enabled: true, projectPath: project });
  // The gates ask only so often; a guard that has asked enough still knows the delivery is unmet.
  for (let i = 0; i < (world.asked ?? 0); i++) {
    // An ask is counted once per tool call seen.
    conformance.trackToolCall("file_read", { path: "a" }, false, "");
    conformance.getPrompt();
  }
    const clarificationContext = {
    interactionConfig: { mode: "silent-first", heartbeatAfterMs: 1000, heartbeatIntervalMs: 1000, escalationPolicy: "hard-blockers-only" },
    toolMetadataByName: new Map([["file_read", { readOnly: true }]]),
  };
  const toolNames = world.tools ?? ["file_read", "file_write", "delegate_analysis", "delegate_code_review"];

  const synthesize = async (params: any) => {
    push(`synthesize ${J([params.draft, params.systemPrompt, params.agentState.phase])}`);
    thrown("synthesize");
    return world.synth ?? `final: ${params.draft}`;
  };
  const deps: any = {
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

  const tracker = new ControlLoopTracker(world.trackerConfig ?? {});
  for (let i = 0; i < (world.preGates ?? 0); i++) tracker.recordGate({ kind: world.preKind ?? "verifier_continue", reason: "earlier", gate: "earlier gate", iteration: i });
  if (world.intervened !== undefined) tracker.noteIntervention(Date.now() - world.intervened);

  const sm = new SessionManager({
    channel: { sendText: async () => {}, sendMarkdown: async (chatId: string, text: string) => { push(`send ${J([chatId, text])}`); thrown("send"); } },
    interactionPolicy: { get: () => (world.gatePlan === undefined ? undefined : { kind: "plan-review-required", planText: world.gatePlan }) },
    activeGoalTrees: new Map(), pendingResumeTrees: new Map(), instinctRetriever: null, eventEmitter: null,
  } as any);
  const session = sm.getOrCreateSession("chat-1");
  sm.appendVisibleUserMessage(session, world.userContent ?? world.prompt);
  if (world.rejected) {
    session.messages.push(
      { role: "assistant", content: "", tool_calls: [{ id: "t1", name: "shell_exec", input: { command: "rm -rf x" } }] } as any,
      { role: "user", content: [{ type: "tool_result", tool_use_id: "t1", content: "Self-managed write review rejected: it deletes a tree", is_error: true }] } as any,
    );
    if (world.replaced) session.messages.push(
      { role: "assistant", content: "", tool_calls: [{ id: "t2", name: "file_write", input: {} }] } as any,
      { role: "user", content: [{ type: "tool_result", tool_use_id: "t2", content: "ok" }] } as any,
    );
  }
  const startedAt = Date.now() - 1_000_000 - world.seq * 100_000;
  if (world.notice) recordUnverifiedNotice(unverifiableRunKey("chat-1", startedAt), "Not verified: the thing cannot be checked here.");

  const submit = (chatId: string, channelType: string, prompt: string, options: any) => {
    push(`submit ${J([chatId, channelType, prompt, options.goalTree ? options.goalTree.nodes.size : null, options.forceSharedPlanning ?? null, options.userContent ?? null, options.attachments?.length ?? null, options.conversationId, options.userId])}`);
    thrown("submit");
    return { id: `task-${world.seq}`, origin: world.origin, campaignId: world.campaign };
  };
  const engineDeps: any = {
    getSupervisorRoutingContext: () => ({}),
    resolveTaskRunId: (_c?: string, explicit?: string) => explicit ?? "run-1",
    providerRouter: {
      recordPhaseOutcome: (r: any) => { push(`router ${J([r.provider, r.model, r.role, r.phase, r.source, r.status, r.reason])}`); thrown("router"); },
      recordExecutionTrace: () => {},
    },
    metricsRecorder: null,
    sessionManager: sm,
    defaultLanguage: "en",
    providerManager: {},
    systemPrompt: () => "SYSTEM",
    taskClassifier: { classify: (p: string) => { push(`classify ${J(p)}`); return TASK; } },
    progressAssessmentEnabled: world.assessment,
    taskManager: () => (world.noTaskManager ? null : { submit }),
    dmPolicy: world.dm === undefined ? undefined : { isAutonomousActive: (c: string, u?: string) => { push(`dm ${J([c, u])}`); return world.dm; } },
    getTaskExecutionContext: () => (world.noRunId ? undefined : { taskRunId: `run-${world.seq}` }),
    interactionPolicy: { requirePlanReview: (...args: any[]) => { push(`requirePlanReview ${J(args)}`); thrown("gate"); } },
    buildInterventionDeps: (getSystemPrompt?: () => string) => { push(`buildInterventionDeps ${J(getSystemPrompt?.())}`); return deps; },
    buildStructuredProgressSignal: (prompt: string, title: string, signal: any, language?: string) => {
      push(`signal ${J([prompt, title, language])}`);
      thrown("signal");
      return { ...signal, userSummary: `s:${signal.message}` };
    },
    getClarificationContext: () => { push("clarificationContext"); thrown("context"); return clarificationContext; },
    synthesizeUserFacingResponse: synthesize,
    runProactiveGoalDecomposition: async (o: any) => {
      push(`proactive ${J([o.conversationScope, o.userMessage, o.chatId, o.agentState.phase])}`);
      thrown("proactive");
      return { ...o.agentState, phase: "executing", plan: "decomposed" };
    },
    runReactiveGoalDecomposition: async (o: any) => {
      push(`reactive ${J([o.conversationScope, o.chatId, o.responseText])}`);
      thrown("reactive");
    },
  };

  const executing = createInitialState(world.prompt);
  const state: any = {
    ...executing,
    phase: world.phase ?? AgentPhase.EXECUTING,
    iteration: world.iteration ?? 0,
    stepResults: Array.from({ length: world.steps ?? 0 }, (_, i) => ({ toolName: "file_read", success: i % 3 !== 0, summary: `step ${i}`, timestamp: 1 })),
    consecutiveErrors: 1,
  };
  const collector = world.collector ? { toolTrace: [], childWorkerResults: [], verifierResult: undefined } : undefined;
  const runCtx: any = {
    session, chatId: "chat-1", identityKey: "user-1", requestText: world.prompt,
    executionStrategy: strategy, lastAssignment: assignment("executor"), lastToolNames: toolNames,
    executionJournal: journal, selfVerification: verification, stradaConformance: conformance,
    controlLoopTracker: tracker, taskStartedAtMs: startedAt, systemPrompt: "SYSTEM",
    progressTitle: world.title ?? "Title", progressLanguage: world.language ?? "en",
    emitProgress: (m: any) => { push(`progress ${J([m.kind, m.message, m.userSummary])}`); thrown("progress"); },
    workerCollector: collector, memoryOwnerId: world.owner, toolExecMode: world.toolExecMode ?? world.mode,
    conversationScope: world.scope, attachments: world.attachments, channelType: world.channelType,
    userId: world.userId, profileLanguage: world.profileLanguage,
    workspaceLease: world.lease ? { path: join(project, "lease"), id: "lease-1" } : undefined,
    onUsage: undefined,
  };

  await turn();
  running = true;
  queueMicrotask(spin);
  let result: string;
  try {
    let out: any;
    const common = { mode: world.mode, agentState: state, responseText: world.response ?? "", chatId: "chat-1", session };
    if (world.op === "reflection") out = await portDispatchReflection(engineDeps, { ...common, decision: world.decision }, runCtx);
    else if (world.op === "endTurn") out = await portDispatchEndTurn(engineDeps, common, runCtx);
    else if (world.op === "plan") out = await portHandlePlanPhase(engineDeps, { ...common, providerName: "p", modelId: world.model, toolCallCount: world.toolCallCount ?? 0 } as any, runCtx);
    else out = await portParseReflectionDecision({ agentState: state, responseText: world.response ?? "", providerName: "p", modelId: world.model } as any, runCtx);
    const s = out.agentState;
    result = J(clean({ ...out, agentState: s && [s.phase, s.plan, s.reflectionCount, s.lastReflection, s.consecutiveErrors, s.failedApproaches, s.loopDetectionBlocked ?? false] }));
  } catch (error: any) {
    result = `threw ${error.message}`;
  }
  push(`result ${result}`);
  running = false;
  await turn();
  for (const entry of logs()) trace.push(`log ${entry}`);
  trace.push(`session ${J(session.messages)}`);
  trace.push(`visible ${J(sm.getVisibleTranscript(session))}`);
  trace.push(`journal ${J(journal.buildPromptSection(AgentPhase.EXECUTING))}`);
  trace.push(`waiting ${J(waitingPersonOf(`task-${world.seq}`) ?? null)}`);
  if (collector) trace.push(`collector ${J((collector as any).verifierResult?.summary)}`);
  return trace.map((line) => line.split(project).join("<root>"));
}

// ─── the worlds ──────────────────────────────────────────────────────────────
const PROMPTS = [
  "Fix the enemy spawner in Assets/Scripts/Spawner.cs", "Show me the plan first, then fix the spawner", "why does the build fail?", "Reply with only \"OK\"",
  "build the game", "hello there", "Spawner.cs dosyasını düzelt lütfen", "Refactor   the\n\nwhole\tinventory system across every module and keep the public API stable for callers 😀😀 and then some more words to pass the eighty unit cut",
];
const GOAL = (n: number) => "```goal\n" + JSON.stringify({ isGoal: true, estimatedMinutes: 10, nodes: Array.from({ length: n }, (_, i) => ({ id: `n${i}`, task: `step ${i}`, dependsOn: i ? [`n${i - 1}`] : [] })) }) + "\n```";
const RESPONSES = [
  "I updated the spawner and verified the change.",
  "Should I use a ScriptableObject or a static class for the settings?",
  "Which target platform do you want, iOS or Android? I need your answer before I can go on.",
  "I could not compile this: the Unity license is not activated. I cannot proceed.",
  "## Plan\n1. Read Spawner.cs\n2. Change the timer\n3. Run the tests",
  "Plan:\n1. file_read Assets/Scripts/Spawner.cs\n2. file_write the timer change\n3. dotnet_build, then dotnet_test",
  "```json\n{\"ok\": true}\n```",
  "Please sign in to your Unity account, then tell me when you are done.",
  "**DONE** The work is finished.",
  "Let me keep looking into the loader.",
  "OK", "Done.", "",
  "**REPLAN** the loader is the wrong place.",
  "**CONTINUE** reading on.",
  "Here is the plan.\n" + GOAL(2), GOAL(1),
];
const REPLIES = [
  '{"decision":"ask_user","reason":"needs a product choice","question":"Which one?","options":["A","B"],"recommendedAction":"A"}',
  '{"decision":"internal_continue","reason":"it can be inspected"}',
  '{"decision":"blocked","reason":"no license","blockingType":"hard"}',
  '{"decision":"approved","reason":"fine"}',
  '{"decision":"replan_local","reason":"try another way"}',
  '{"decision":"continue_local","reason":"go on","nextAction":"read the file"}',
  '{"decision":"approve","summary":"clean"}',
  '{"decision":"continue","summary":"more to check","findings":["run the tests"]}',
  '{"stuck":true,"reason":"same reads"}',
  "not json at all", "THROW",
];
const FAILS = ["reviewer", "role", "synthesize", "outcome", "trace", "record", "signal", "progress", "context", "send", "gate", "plan", "proactive", "reactive", "submit", "router", "visibility", "execute"];

function draw(seq: number): any {
  const op = pick(["reflection", "reflection", "reflection", "endTurn", "endTurn", "plan", "plan", "parse"]);
  const writes = maybe(0.3, () => pick([["Assets/Scripts/Spawner.cs"], ["docs/notes.md"]]));
  const mode = pick(["interactive", "background"]);
  const world: any = clean({
    seq, op, mode,
    prompt: pick(PROMPTS),
    response: pick(RESPONSES),
    decision: pick(["DONE", "DONE_WITH_SUGGESTIONS", "REPLAN", "CONTINUE"]),
    phase: op === "plan" ? pick(["planning", "planning", "replanning", "executing"]) : op === "endTurn" ? pick(["executing", "reflecting"]) : "reflecting",
    iteration: int(6), steps: int(5), writes,
    built: maybe(0.3, () => true),
    assessment: maybe(0.5, () => chance(0.5)),
    replies: Array.from({ length: int(5) }, () => pick(REPLIES)),
    fail: maybe(0.12, () => pick(FAILS)), failAt: maybe(0.3, () => int(2)),
    rejected: maybe(0.2, () => true), replaced: maybe(0.3, () => true),
    notice: maybe(0.3, () => true),
    lease: maybe(0.2, () => true), collector: maybe(0.3, () => true),
    dm: maybe(0.4, () => chance(0.5)),
    noTaskManager: maybe(0.15, () => true), noRunId: maybe(0.1, () => true),
    scope: maybe(0.3, () => "conversation-9"), owner: maybe(0.4, () => "owner-1"), userId: maybe(0.8, () => "sender-1"),
    channelType: maybe(0.5, () => "web"),
    toolExecMode: maybe(0.15, () => pick(["interactive", "background", "delegated"])),
    attachments: maybe(0.1, () => [{ type: "file", name: "a.txt" }]),
    userContent: maybe(0.15, () => pick([[{ type: "text", text: "build the reminder" }], [{ type: "image", source: { type: "url", url: "https://example.invalid/a.png" } }, { type: "text", text: "like this" }]])),
    gatePlan: maybe(0.6, () => pick(["## Plan\n1. read", "  ", ""])),
    toolCallCount: maybe(0.2, () => 1),
    model: maybe(0.5, () => "m-1"),
    origin: maybe(0.3, () => pick(["user", "daemon"])), campaign: maybe(0.15, () => "c-1"),
    profileLanguage: maybe(0.2, () => "tr"), language: maybe(0.2, () => "tr"),
  });
  if (op === "plan" && chance(0.6)) {
    world.phase = pick(["planning", "replanning"]); world.mode = "interactive";
    if (chance(0.5)) { world.prompt = "Show me the plan first, then fix the spawner"; world.response = pick([RESPONSES[4], RESPONSES[5]]); world.dm = maybe(0.3, () => false); world.toolCallCount = undefined; }
    else { world.response = pick([RESPONSES[15], RESPONSES[16]]); world.phase = "planning"; }
  }
  return clean(world);
}

const COUNT = Number(process.env.SB_COUNT ?? 900);
for (let i = 0; i < COUNT; i++) {
  const world = draw(i + 1);
  await rec.caseAsync(`${world.op} ${i}`, "world", world, () => runWorld(world));
}
rec.write();
