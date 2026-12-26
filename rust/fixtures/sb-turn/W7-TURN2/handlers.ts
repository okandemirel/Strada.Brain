// Both loops' end-turn and reflection handlers, with the intervention chain and loop recovery
// behind them, over scripted providers and recording collaborators. A world is data; its trace is
// every call into a collaborator in order, each stamped with the microtask turn it came on.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN2/handlers.ts \
//     rust/fixtures/sb-turn/W7-TURN2/handlers.json
//
// `SB_SEED` draws other inputs.
import { mkdirSync, mkdtempSync, realpathSync, utimesSync, writeFileSync } from "node:fs";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { chance, clean, int, maybe, pick, seed } from "../W7-TURN1/common.js";
import { logs } from "../W7-TURN1/logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { createInitialState, AgentPhase } from "../../../../src/agents/agent-state.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";
import { SelfVerification } from "../../../../src/agents/autonomy/self-verification.js";
import { StradaConformanceGuard } from "../../../../src/agents/autonomy/strada-conformance.js";
import { ControlLoopTracker } from "../../../../src/agents/autonomy/control-loop-tracker.js";
import * as reflection from "../../../../src/agents/orchestrator-reflection-handler.js";
import * as endTurn from "../../../../src/agents/orchestrator-end-turn-handler.js";

pin({ now: 1_800_000_000_000, seed });
// Ids count from one in every world.
let uuids = 0;
const crypto = createRequire(import.meta.url)("node:crypto");
crypto.randomUUID = () => `uuid-${++uuids}`;
syncBuiltinESMExports();
createLogger("debug", join(tmpdir(), "turn2-handlers.log"));
const rec = recorder("W7-TURN2-handlers");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
const turn = () => new Promise((resolve) => setImmediate(resolve));

const project = realpathSync.native(mkdtempSync(join(tmpdir(), "turn2-")));
mkdirSync(join(project, "Assets/Scripts"), { recursive: true });
writeFileSync(join(project, "Assets/Scripts/Game.cs"), "class Game {}");
const DEPS = { coreInstalled: true, corePath: "/core", modulesInstalled: true, modulesPath: "/modules", mcpInstalled: true, mcpPath: "/mcp", mcpVersion: "1.0.0", warnings: [] };

// A game that was played and drew nothing: its gates ask a bounded number of times, and the
// delivery stays unmet after they have given up.
const kiln = realpathSync.native(mkdtempSync(join(tmpdir(), "kiln-")));
const KILN: [string, string][] = [
  ["Assets/Modules/KilnModule/Scripts/KilnModuleConfig.cs", "public class KilnModuleConfig : ModuleConfig {}"],
  ["Assets/Modules/KilnModule/Scripts/Game.Modules.Kiln.asmdef", '{"name":"Game.Modules.Kiln"}'],
  ["Assets/Modules/KilnModule/Scripts/KilnModuleConfig.asset", "%YAML 1.1"],
  ["Assets/Modules/KilnModule/Tests/Runtime/Game.Modules.Kiln.Tests.asmdef", '{"name":"Game.Modules.Kiln.Tests"}'],
  ["Assets/Modules/KilnModule/Tests/Runtime/KilnTests.cs", "[Test] public void Fires() {}"],
  ["Assets/Scenes/Main.unity", "  _gameConfig: {fileID: 11400000, guid: abc}"],
  ["Assets/Art/glaze.png", "glaze"],
  ...Array.from({ length: 8 }, (_, i): [string, string] => [`Recordings/frame_0000${i}.png`, "same"]),
];
for (const [path, body] of KILN) {
  mkdirSync(join(kiln, path, ".."), { recursive: true });
  writeFileSync(join(kiln, path), body);
  // Every file is newer than any run that looks at it.
  utimesSync(join(kiln, path), 1_900_000_000, 1_900_000_000);
}

const TASK = { type: "code-generation", complexity: "moderate", criticality: "medium" };

export async function runWorld(world: any): Promise<string[]> {
  const trace: string[] = [];
  let ticks = 0;
  let running = false;
  const spin = () => { if (running && ticks < 400) { ticks++; queueMicrotask(spin); } };
  const push = (line: string) => {
    for (const entry of logs()) trace.push(`log ${entry}`);
    trace.push(`${world.notDelivered ? "-" : ticks} ${line.split(project).join("<root>").split(kiln).join("<kiln>")}`);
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
  const conformance = new StradaConformanceGuard(DEPS as any, { enabled: true, projectPath: world.notDelivered ? kiln : project });
  if (world.notDelivered) {
    conformance.trackToolCall("file_write", { path: join(kiln, KILN[0]![0]) }, false, "");
    conformance.trackToolCall("unity_playmode_verify", { captureFrames: 60 }, false, "");
  }
  // The gates ask only so often; a guard that has asked enough still knows the delivery is unmet.
  for (let i = 0; i < (world.asked ?? 0); i++) {
    // An ask is counted once per tool call seen.
    conformance.trackToolCall("file_read", { path: "a" }, false, "");
    conformance.getPrompt();
  }
  const session = { messages: [] as any[] };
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

  const core = {
    chatId: "chat-1",
    identityKey: "user-1",
    prompt: world.prompt,
    responseText: world.response,
    responseUsage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
    executionStrategy: strategy,
    executionJournal: journal,
    selfVerification: verification,
    stradaConformance: conformance,
    // A run of its own: the pipeline counts its asks by chat and start time.
    taskStartedAtMs: Date.now() - 1_000_000 - world.seq * 100_000,
    currentToolNames: toolNames,
    currentAssignment: assignment("executor"),
    interventionDeps: deps,
    session,
    recordPhaseOutcome: (p: any) => {
      push(`record ${J([p.chatId, p.identityKey, p.assignment.role, p.phase, p.status, p.reason, p.awaitsOwner, p.telemetry])}`);
      thrown("record");
    },
    buildPhaseOutcomeTelemetry: (p: any) => {
      thrown("telemetry");
      return { verifierDecision: p.verifierDecision, retryCount: p.state?.reflectionCount, failureFingerprint: p.failureReason?.toWellFormed(), inputTokens: p.usage?.inputTokens };
    },
    usageHandler: undefined,
  };
  const bg = {
    progressAssessmentEnabled: world.assessment,
    controlLoopTracker: tracker,
    workerCollector: world.collector ? { toolTrace: [], childWorkerResults: [], verifierResult: undefined } : undefined,
    progressTitle: world.title ?? "Title",
    progressLanguage: world.language ?? "en",
    iteration: world.iteration ?? 3,
    workspaceLease: world.lease ? { id: "lease-1" } : undefined,
    systemPrompt: "SYSTEM",
    emitProgress: (m: any) => { push(`progress ${J([m.kind, m.message, m.userSummary, m.files, m.delegationType])}`); thrown("progress"); },
    buildStructuredProgressSignal: (prompt: string, title: string, signal: any, language?: string) => {
      push(`signal ${J([prompt, title, language])}`);
      thrown("signal");
      return { ...signal, userSummary: `s:${signal.message}` };
    },
    getClarificationContext: () => { thrown("context"); return clarificationContext; },
    formatBoundaryVisibleText: (d: any) => (thrown("format"), world.format === "empty" ? "" : world.format === "absent" ? undefined : `[${d.kind}] ${d.visibleText}`),
    appendVisibleAssistantMessage: (s: any, content: string) => { push(`append ${J(content)}`); thrown("append"); s.messages.push({ role: "assistant", content }); },
    synthesizeUserFacingResponse: synthesize,
    persistSessionToMemory: async (chatId: string, messages: any[], force: boolean) => { push(`persist ${J([chatId, messages.length, force])}`); thrown("persist"); },
    getVisibleTranscript: (s: any) => { thrown("transcript"); return [...s.messages]; },
  };
  const interactive = { systemPrompt: "SYSTEM", progressAssessmentEnabled: world.assessment, controlLoopTracker: world.noTracker ? undefined : tracker };

  const executing = createInitialState(world.prompt);
  let state: any = {
    ...executing,
    phase: world.phase ?? AgentPhase.EXECUTING,
    iteration: world.iteration ?? 0,
    stepResults: world.log?.map((step: any) => ({ toolName: step.tool, success: step.ok, summary: step.summary, timestamp: Date.now() - step.age })) ?? Array.from({ length: world.steps ?? 0 }, (_, i) => ({ toolName: "file_read", success: i % 3 !== 0, summary: `step ${i}`, timestamp: 1 })),
    consecutiveErrors: 1,
  };

  const entries: Record<string, () => any> = {
    bgEnd: () => endTurn.handleBgEndTurn(state, { ...core, ...bg, taskClassification: world.classification, daemonMode: world.daemon } as any),
    ixEnd: () => endTurn.handleInteractiveEndTurn(state, { ...core, ...interactive, defaultLanguage: world.defaultLanguage ?? "en", profileLanguage: world.profileLanguage } as any),
    bgDone: () => reflection.handleBgReflectionDone(state, { ...core, ...bg } as any),
    bgReplan: () => reflection.handleBgReflectionReplan(state, { ...core, ...bg } as any),
    bgContinue: () => reflection.handleBgReflectionContinue(state, { ...core, ...bg } as any, 0),
    ixDone: () => reflection.handleInteractiveReflectionDone(state, { ...core, ...interactive } as any),
    ixReplan: () => reflection.handleInteractiveReflectionReplan(state, { ...core, ...interactive } as any),
    ixContinue: () => reflection.handleInteractiveReflectionContinue(state, { ...core, ...interactive } as any, { text: world.response ?? "", toolCalls: [], stopReason: world.stopReason ?? "end_turn" } as any),
  };

  await turn();
  running = true;
  queueMicrotask(spin);
  // Each round goes on from the state the one before left.
  for (let round = 0; round < (world.rounds ?? 1); round++) {
    let result: string;
    let next: any;
    try {
      const action: any = await entries[world.entry]!();
      const s = action.newState;
      result = J(clean({
        flow: action.flow,
        visibleText: action.visibleText,
        status: action.status,
        awaitsAnswer: action.awaitsAnswer,
        state: s && [s.phase, s.reflectionCount, s.lastReflection, s.consecutiveErrors, s.failedApproaches],
      }));
      if (action.flow === "continue") next = s;
    } catch (error: any) {
      result = `threw ${error.message}`;
    }
    push(`result ${result}`);
    if (!next) break;
    state = { ...next, phase: state.phase };
  }
  running = false;
  await turn();
  for (const entry of logs()) trace.push(`log ${entry}`);
  trace.push(`session ${J(session.messages)}`);
  trace.push(`journal ${J(journal.buildPromptSection(AgentPhase.EXECUTING))}`);
  if (bg.workerCollector) trace.push(`collector ${J(bg.workerCollector.verifierResult?.summary)}`);
  if (world.armed) {
    trace.push(`interventions ${J([tracker.lastInterventionAt() && Date.now() - tracker.lastInterventionAt(), tracker.getConsecutiveTextOnlyGates(), journal.getLearnedInsights()])}`);
    trace.push(`verified ${J([[...verification.getState().touchedFiles], [...verification.getState().pendingFiles], verification.getState().hasCompilableChanges])}`);
    if (bg.workerCollector) trace.push(`delegated ${J([bg.workerCollector.toolTrace.map((t: any) => ({ ...t, timestamp: Date.now() - t.timestamp })), bg.workerCollector.childWorkerResults.map((w: any) => [w.finalSummary, w.touchedFiles])])}`);
  }
  return trace.map((line) => line.split(project).join("<root>").split(kiln).join("<kiln>"));
}

// ─── the worlds ──────────────────────────────────────────────────────────────
const PROMPTS = [
  "Fix the enemy spawner in Assets/Scripts/Spawner.cs", "Show me a plan before you change anything", "why does the build fail?", "Reply with only \"OK\"",
  "build the game", "hello there", "Spawner.cs dosyasını düzelt lütfen", "Refactor   the\n\nwhole\tinventory system across every module and keep the public API stable for callers 😀😀",
];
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
  "OK",
  "",
  undefined,
];
const REPLIES = [
  '{"decision":"ask_user","reason":"needs a product choice","question":"Which one?","options":["A","B"],"recommendedAction":"A"}',
  '{"decision":"internal_continue","reason":"it can be inspected"}',
  '{"decision":"blocked","reason":"no license","blockingType":"hard"}',
  '{"decision":"approved","reason":"fine"}',
  '{"decision":"replan_local","reason":"try another way"}',
  '{"decision":"continue_local","reason":"go on","nextAction":"read the file"}',
  '{"decision":"delegate_analysis","reason":"a second opinion","nextAction":"analyze"}',
  '{"decision":"delegate_code_review","reason":"review it"}',
  '{"decision":"approve","summary":"clean"}',
  '{"decision":"continue","summary":"more to check","findings":["run the tests"]}',
  '{"decision":"replan","summary":"wrong approach","findings":["start over"]}',
  '{"stuck":true,"reason":"same reads"}',
  "not json at all",
  "THROW",
];
const ENTRIES = ["bgEnd", "ixEnd", "bgDone", "bgContinue", "bgReplan", "ixDone", "ixReplan", "ixContinue"];

function draw(entry: string): any {
  const writes = maybe(0.45, () => pick([["Assets/Scripts/Spawner.cs"], ["Assets/Scripts/Game.cs", "docs/notes.md"], ["docs/notes.md"]]));
  return clean({
    entry,
    prompt: pick(PROMPTS),
    response: pick(RESPONSES),
    phase: entry.endsWith("Done") || entry.endsWith("Replan") || entry.endsWith("Continue") ? "reflecting" : pick(["executing", "executing", "reflecting", "replanning"]),
    iteration: pick([0, 0, 1, 5]),
    steps: pick([0, 0, 2, 7]),
    writes,
    built: writes && chance(0.4) ? true : undefined,
    notDelivered: maybe(0.15, () => true),
    replies: Array.from({ length: int(5) }, () => pick(REPLIES)),
    synth: maybe(0.3, () => pick(RESPONSES.filter((r) => r !== undefined))),
    format: maybe(0.25, () => pick(["empty", "absent"])),
    collector: maybe(0.4, () => true),
    daemon: maybe(0.5, () => chance(0.5)),
    classification: maybe(0.3, () => ({ type: pick(["conversational", "simple-question", "code-generation"]), complexity: pick(["trivial", "simple", "complex"]), criticality: "low" })),
    language: maybe(0.3, () => pick(["tr", "de"])),
    defaultLanguage: maybe(0.3, () => pick(["tr", "xx"])),
    profileLanguage: maybe(0.3, () => pick(["ja", "fr", "ko", "zh", "de", "es", "tr"])),
    noTracker: maybe(0.2, () => true),
    assessment: maybe(0.3, () => chance(0.6)),
    trackerConfig: maybe(0.6, () => clean({ same_fingerprint_threshold: undefined, sameFingerprintThreshold: pick([1, 2, 3]), hardCapReplan: maybe(0.5, () => pick([1, 2, 4])), hardCapBlock: maybe(0.4, () => pick([1, 3, 6])), maxRecoveryEpisodes: maybe(0.4, () => pick([0, 1, 3])), gateDensityThreshold: maybe(0.3, () => pick([1, 3])) })),
    preGates: maybe(0.5, () => pick([1, 2, 3, 6])),
    preKind: maybe(0.5, () => pick(["verifier_continue", "reflection_continue", "visibility_internal_continue", "clarification_internal_continue"])),
    autonomous: maybe(0.2, () => true),
    visibility: maybe(0.3, () => pick([{ decision: "allow", reason: "ok" }, { decision: "internal_continue", reason: "not yet" }, { reason: "no verdict" }])),
    delegate: maybe(0.3, () => ({ content: pick(["use the object pool", ""]), isError: chance(0.3) })),
    stopReason: maybe(0.3, () => pick(["max_tokens", "tool_use"])),
    fail: maybe(0.05, () => pick(["synthesize", "persist", "record", "execute", "visibility"])),
  });
}

// Worlds that get as far as the last gates: an answer the earlier ones let through.
function focused(entry: string): any {
  const base = draw(entry);
  const plan = chance(0.3);
  const done = pick(["I updated the spawner and verified the change.", "The build now passes with no errors.", "OK"]);
  return clean({
    ...base,
    prompt: plan ? "Show me a plan before you change anything" : pick(["build the game", "hello there", "why does the build fail?", "Reply with only \"OK\""]),
    response: plan ? pick(["Plan:\n1. file_read Assets/Scripts/Spawner.cs\n2. file_write the timer change\n3. dotnet_build, then dotnet_test", "## Plan\n1. Read Spawner.cs\n2. Change the timer\n3. Run the tests"]) : pick([done, done, done, "", undefined, "Which target platform do you want, iOS or Android? I need your answer before I can go on.", "I could not compile this: the Unity license is not activated. I cannot proceed."]),
    phase: entry.endsWith("Done") || entry.endsWith("Continue") || entry.endsWith("Replan") ? "reflecting" : "executing",
    writes: chance(0.5) ? ["Assets/Scripts/Spawner.cs"] : undefined,
    built: true,
    steps: pick([0, 3]),
    iteration: pick([0, 0, 2]),
    notDelivered: maybe(0.3, () => true),
    asked: 30,
    task: maybe(0.5, () => ({ type: pick(["conversational", "simple-question", "analysis", "planning"]), complexity: pick(["trivial", "simple", "moderate"]), criticality: "low" })),
    trackerConfig: maybe(0.3, () => ({ hardCapBlock: 1, sameFingerprintThreshold: 1 })),
    replies: chance(0.5) ? undefined : Array.from({ length: 1 + int(3) }, () => pick(REPLIES)),
    synth: maybe(0.3, () => pick([done, "Which option do you want, A or B?", "I could not finish this. Please sign in to your account first.", ""])),
    fail: undefined,
  });
}

// Worlds that reach the recovery's arms: an assessor and a reviewer that answer in their own
// formats, a step log with edits in it, a delegate with a worker's result, several rounds.
const LONG = (at: number) => "b".repeat(at - 1) + "😀 and the rest of it";
const VERDICTS = [
  { verdict: "stuck", confidence: "high", directive: "Write Spawner.cs now" },
  { verdict: "stuck", confidence: "medium" },
  { verdict: "stuck", confidence: "high", directive: "   " },
  { verdict: "stuck", confidence: "high", directive: LONG(500) },
  { verdict: "stuck", confidence: "high", directive: LONG(145) },
  { verdict: "stuck", confidence: "low", directive: "Look again" },
  { verdict: "progressing", confidence: "high" },
  { verdict: "progressing", confidence: "low" },
];
const REVIEWS = [
  { decision: "continue_local", reason: "go on", recommendedNextAction: "Read the loader's test" },
  { decision: "continue_local", recommendedNextAction: "  " },
  { decision: "continue_local", reason: LONG(220), recommendedNextAction: LONG(220) },
  { decision: "replan_local", reason: "", summary: "short" },
  { decision: "delegate_analysis", reason: "a second opinion", delegationTask: "Find the loop", recommendedNextAction: "analyze" },
  { decision: "delegate_analysis" },
  { decision: "delegate_code_review", delegationTask: "", summary: "look at it" },
  { decision: "blocked", reason: "The provider quota is used up.", summary: "quota" },
  { decision: "blocked", reason: "Nothing moves." },
  { decision: "blocked" },
  { decision: 7, reason: "a number" },
  { decision: ["a", "b"] },
  { decision: null },
  { reason: 3 },
  { decision: "internal_continue", reason: LONG(220), recommendedNextAction: "Read the file" },
  { decision: "ask_user", blockingType: "credential_or_access", question: "Which account?", options: ["A", " ", "B"], recommendedOption: "A" },
];
const FAILS = ["synthesize", "persist", "record", "execute", "visibility", "reviewer", "role", "plan", "autonomous", "trace", "usage", "outcome", "depsTelemetry", "artifact", "depsSignal", "telemetry", "progress", "signal", "context", "format", "append", "transcript"];
const STEPS = ["file_read", "file_read", "grep_search", "file_edit", "file_write", "shell_exec", "dotnet_build"];

function armed(entry: string): any {
  const base = chance(0.5) ? draw(entry) : focused(entry);
  const text = () => pick([...VERDICTS, ...REVIEWS, ...REVIEWS]);
  const inspecting = chance(0.25);
  return clean({
    ...base,
    armed: true,
    notDelivered: maybe(0.05, () => true),
    prompt: chance(0.2) ? pick([LONG(80), LONG(200), "   ", "\ud83d lone"]) : base.prompt,
    response: chance(0.15) ? pick([LONG(200), LONG(220) + "?", " \n", "**DONE**", "x".repeat(1999), "x".repeat(2000), "\ud83d lone"]) : chance(0.3) ? RESPONSES[1] : base.response,
    title: maybe(0.2, () => pick(["", LONG(80)])),
    log: maybe(0.7, () => inspecting
      ? Array.from({ length: 7 + int(4) }, (_, i) => ({ tool: "file_read", ok: true, summary: `read ${i}`, age: 1000 * (20 - i) }))
      : Array.from({ length: 1 + int(8) }, (_, i) => ({ tool: pick(STEPS), ok: chance(0.8), summary: pick([`step ${i}`, LONG(120)]), age: pick([0, 1, 1000, 299_999, 300_000, 900_000]) }))),
    intervened: maybe(0.4, () => pick([0, 1, 1000, 600_000])),
    tools: maybe(0.4, () => pick([[], ["file_read"], ["file_read", "delegate_analysis"], ["delegate_code_review", "file_read"], ["shell_exec", "dotnet_build"]])),
    replies: Array.from({ length: 2 + int(6) }, () => (chance(0.1) ? pick(REPLIES) : chance(0.1) ? `\`\`\`json\n${J(text())}\n\`\`\`` : J(text()))),
    assessment: maybe(0.25, () => false),
    trackerConfig: maybe(0.6, () => clean({ sameFingerprintThreshold: pick([1, 2, 3]), hardCapReplan: maybe(0.7, () => pick([2, 4, 9])), hardCapBlock: maybe(0.7, () => pick([3, 6, 12])), maxRecoveryEpisodes: maybe(0.3, () => pick([1, 3])), gateDensityThreshold: maybe(0.4, () => pick([1, 3])), staleAnalysisThreshold: maybe(0.6, () => pick([1, 2, 3])) })),
    preGates: pick([0, 1, 2, 3, 5]),
    preKind: pick(["verifier_continue", "reflection_continue", "visibility_internal_continue", "clarification_internal_continue", "verifier_replan"]),
    delegate: maybe(0.6, () => clean({
      none: maybe(0.2, () => true),
      content: pick(["use the object pool", "", LONG(200), LONG(220)]),
      isError: chance(0.3),
      worker: maybe(0.6, () => ({ status: "completed", finalSummary: pick(["The pool is missing.", "", LONG(220)]), visibleResponse: "", provider: "w", catalogVersion: "1", assignmentVersion: 1, touchedFiles: pick([[], ["Assets/Scripts/Pool.cs"]]), toolTrace: [], verificationResults: [], reviewFindings: [], artifacts: [] })),
    })),
    visibility: maybe(0.6, () => pick([{ decision: "internal_continue", reason: LONG(220).slice(0, 220) }, { decision: "internal_continue" }, { decision: "allow" }, {}])),
    collector: maybe(0.6, () => true),
    lease: maybe(0.3, () => true),
    served: maybe(0.3, () => pick([{ provider: "p-reviewer" }, { provider: "sibling" }, { provider: "sibling", model: "s-1" }])),
    rounds: maybe(0.6, () => pick([2, 3, 6])),
    fail: maybe(0.3, () => pick(FAILS)),
    failAt: maybe(0.3, () => pick([1, 2])),
  });
}

// The same, sent straight into the recovery: a reflection that says nothing, or a question the
// reviewer keeps inside, round after round.
function looping(entry: string): any {
  const base = armed(entry);
  const quiet = entry.endsWith("Continue");
  const assessed = chance(0.55);
  const answer = () => J(pick(assessed ? (chance(0.8) ? VERDICTS : REVIEWS) : REVIEWS));
  const kept = J({ decision: "internal_continue", reason: "it can be inspected" });
  const edits = chance(0.3);
  return clean({
    ...base,
    prompt: "Fix the enemy spawner in Assets/Scripts/Spawner.cs",
    response: quiet ? pick(["", "**DONE**", undefined]) : RESPONSES[1],
    writes: maybe(0.5, () => ["Assets/Scripts/Spawner.cs"]),
    notDelivered: undefined,
    log: Array.from({ length: pick([0, 3, 9]) }, (_, i) => ({ tool: edits && i < 4 ? "file_edit" : "file_read", ok: true, summary: `step ${i}`, age: pick([0, 1000, 299_999, 300_000]) })),
    intervened: maybe(0.3, () => pick([0, 1000, 600_000])),
    // One reply a round to the clarification review, one or two to the recovery.
    replies: Array.from({ length: 14 }, (_, i) => (!quiet && i % 2 === 0 ? kept : chance(0.08) ? pick(["THROW", "not json at all"]) : answer())),
    assessment: assessed ? undefined : false,
    trackerConfig: clean({ sameFingerprintThreshold: pick([1, 2, 9]), hardCapReplan: pick([3, 6, 40]), hardCapBlock: pick([4, 8, 40]), staleAnalysisThreshold: pick([2, 3, 40, 40]), gateDensityThreshold: pick([1, 40]) }),
    preGates: pick([0, 1, 2, 3]),
    preKind: "reflection_continue",
    rounds: pick([1, 3, 6, 9]),
    tools: maybe(0.6, () => pick([[], ["file_read"], ["file_read", "delegate_analysis"], ["delegate_code_review", "file_read"]])),
    phaseRefuses: maybe(0.1, () => true),
    fail: maybe(0.25, () => pick(FAILS)),
  });
}

// A person who asked for the plan first, and a run that says it could not do the work.
function asking(entry: string): any {
  const plan = chance(0.65);
  return clean({
    ...focused(entry),
    armed: true,
    prompt: plan ? pick(["Show me your plan before you change anything", "Önce planı göster: planı önce paylaş", "Before you edit, outline your steps"]) : pick(["build the game", "derle ve bitir lütfen", "Fix the enemy spawner"]),
    response: plan ? pick(["Plan:\n1. file_read Assets/Scripts/Spawner.cs\n2. file_write the timer change\n3. dotnet_build, then dotnet_test", "## Plan\n1. Read Spawner.cs\n2. Change the timer", "OK", "**DONE**"]) : pick(["I could not compile this: the Unity license is not activated. I cannot proceed.", "I was unable to fix the spawner. The build still fails.", "Task is blocked: I cannot continue without the asset.", ""]),
    task: { type: pick(["planning", "analysis", "conversational", "code-generation", "debugging"]), complexity: "simple", criticality: "low" },
    writes: undefined,
    built: undefined,
    notDelivered: undefined,
    autonomous: maybe(0.35, () => true),
    synth: maybe(0.4, () => pick(["", "  ", "I could not finish this. Please sign in to your account first.", "Which option do you want, A or B?", "All set."])),
    trackerConfig: maybe(0.5, () => ({ hardCapBlock: pick([1, 2]), sameFingerprintThreshold: 1 })),
    stopReason: undefined,
    rounds: maybe(0.3, () => 2),
  });
}

// What a trace line says of the collaborators a world reached, by the name `fail` knows them by.
const REACHED: [RegExp, string[]][] = [
  [/ synthesize /, ["synthesize"]], [/ persist /, ["persist", "transcript"]], [/ record /, ["record", "telemetry"]], [/ execute /, ["execute"]],
  [/ visibilityReview /, ["visibility"]], [/ getReviewerAssignment /, ["reviewer", "role"]], [/ requirePlanReview /, ["plan"]], [/ isAutonomousActive /, ["autonomous"]],
  [/ trace /, ["trace"]], [/ usage /, ["usage"]], [/ outcome /, ["outcome", "depsTelemetry"]], [/ artifact /, ["artifact"]], [/ depsSignal /, ["depsSignal"]],
  [/ progress /, ["progress"]], [/ signal /, ["signal"]], [/ append /, ["append"]], [/ append "\[/, ["format"]], [/ signal | append /, ["context"]],
];
const seen = new Map<string, any[]>(FAILS.map((name) => [name, []]));
let drawn = 0;
async function play(label: string, drawing: any): Promise<void> {
  const world = { ...drawing, seq: drawn++ };
  await rec.caseAsync(label, "world", world, async () => {
    const trace = await runWorld(JSON.parse(JSON.stringify(world)));
    for (const [line, names] of REACHED) if (!world.fail && trace.some((t) => /^(\d+|-) /.test(t) && line.test(t))) for (const name of names) seen.get(name)!.push(world);
    return trace;
  });
}

// Turn stamps are off where the conformance sweep reads the disk: how many turns a read takes is
// the system's.
for (let i = 0; i < 800; i++) {
  const entry = ENTRIES[i % ENTRIES.length]!;
  await play(`${entry} ${i}`, draw(entry));
}
for (let i = 0; i < 700; i++) {
  const entry = ENTRIES[i % ENTRIES.length]!;
  await play(`focused ${entry} ${i}`, focused(entry));
}
for (let i = 0; i < 160; i++) {
  const entry = ENTRIES[i % ENTRIES.length]!;
  const world = i % 3 === 0 ? armed(entry) : looping(i % 2 ? entry : pick(["bgContinue", "bgContinue", "ixContinue", "bgEnd"]));
  await play(`armed ${world.entry} ${i}`, world);
}
for (let i = 0; i < 48; i++) {
  const entry = ["bgEnd", "ixEnd", "bgDone", "ixDone", "bgContinue", "ixContinue", "ixContinue", "ixEnd"][i % 8]!;
  await play(`asking ${entry} ${i}`, asking(entry));
}
// Every collaborator breaks once in worlds that are known to call it.
for (const name of FAILS) for (let i = 0; i < 2 && seen.get(name)!.length > 0; i++) await play(`${name} breaks ${i}`, { ...pick(seen.get(name)!), fail: name, failAt: maybe(0.25, () => 1) });
// A visibility review that keeps the draft for a reason cut inside a pair, once an entry.
const reviewed = [...seen.get("visibility")!];
const CUT = `a${"😀".repeat(109)}\ud83d`;
for (const entry of ENTRIES) {
  const world = reviewed.find((w) => w.entry === entry);
  if (world) await play(`cut reason ${entry}`, { ...world, visibility: { decision: "internal_continue", reason: CUT } });
  // The same, where a worker's collector keeps the verifier's summary.
  if (world) await play(`cut reason collected ${entry}`, { ...world, collector: true, visibility: { decision: "internal_continue", reason: CUT } });
}
// The places where the two copies of the completion sequence differ, one world per entry each.
const PLAN = "Plan:\n1. file_read Assets/Scripts/Spawner.cs\n2. file_write the timer change\n3. delegate_analysis of the result, then verify and run the tests";
const DIFFERENCES: [string, string, string][] = [
  ["plan review", "Show me your plan before you change anything", PLAN],
  ["terminal failure", "build the game", "I could not compile this: the Unity license is not activated. I cannot proceed."],
  ["question", "build the game", "Which target platform do you want, iOS or Android? I need your answer before I can go on."],
  ["exact literal", "Reply with only \"OK\"", "OK"],
  ["empty draft", "build the game", ""],
];
for (const [name, prompt, response] of DIFFERENCES) {
  for (const entry of ENTRIES) {
    const phase = /Done|Continue|Replan/.test(entry) ? "reflecting" : "executing";
    const world = { entry, prompt, response, phase, iteration: 0, steps: 0, replies: [], built: true };
    await play(`difference ${name} ${entry}`, world);
    // With work behind it and a task no gate asks evidence of.
    await play(`difference ${name} worked ${entry}`, { ...world, steps: 3, writes: ["Assets/Scripts/Spawner.cs"], classification: { type: "conversational", complexity: "trivial", criticality: "low" }, task: { type: "conversational", complexity: "trivial", criticality: "low" } });
  }
}
rec.write();
