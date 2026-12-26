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
  const thrown = (who: string) => { if (world.fail === who) throw new Error(`${who} broke`); };

  const provider = {
    name: "scripted",
    capabilities: {},
    chat: async (system: string, messages: any[], tools: any[]) => {
      const reply = replies.shift() ?? "{}";
      push(`chat ${J([system.slice(0, 60), messages.map((m) => [m.role, String(m.content).length]), tools.length])}`);
      if (reply === "THROW") throw new Error("provider broke");
      return { text: reply, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 3, outputTokens: 2, totalTokens: 5 } };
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
    getReviewerAssignment: (identityKey: string) => { push(`getReviewerAssignment ${identityKey}`); return strategy.reviewer; },
    classifyTask: (prompt: string) => { push(`classifyTask ${J(prompt)}`); return strategy.task; },
    buildSupervisorRolePrompt: (_s: any, a: any) => `role:${a.role}`,
    systemPrompt: "SYSTEM",
    clarificationContext,
    stripInternalDecisionMarkers: (text: any) => String(text ?? "").replace(/\*\*[A-Z_]+\*\*/g, "").trim(),
    interactionPolicy: { requirePlanReview: (...args: any[]) => push(`requirePlanReview ${J(args)}`) },
    isAutonomousActive: (chatId: string) => { push(`isAutonomousActive ${chatId}`); return !!world.autonomous; },
    formatPlanReviewMessage: (draft: string) => `PLAN:\n${draft}`,
    recordExecutionTrace: (p: any) => push(`trace ${J([p.phase, p.source, p.assignment.role])}`),
    recordAuxiliaryUsage: (name: string, usage: any, _h: any, model?: string) => push(`usage ${J([name, usage?.totalTokens, model])}`),
    recordPhaseOutcome: (p: any) => push(`outcome ${J([p.phase, p.source, p.status, p.reason, p.telemetry])}`),
    buildPhaseOutcomeTelemetry: (p: any) => ({ verifierDecision: p.verifierDecision }),
    recordRuntimeArtifactEvaluation: (p: any) => push(`artifact ${J([p.taskRunId, p.decision, p.summary, p.failureReason])}`),
    getTaskRunId: () => "run-1",
    synthesizeUserFacingResponse: synthesize,
    runVisibilityReview: async (p: any) => {
      push(`visibilityReview ${J([p.draft, p.canInspectLocally])}`);
      thrown("visibility");
      return { decision: world.visibility ?? null, usage: undefined };
    },
    executeToolCalls: async (chatId: string, calls: any[], options: any) => {
      push(`execute ${J([chatId, calls, options.mode, options.identityKey, options.touchedFiles])}`);
      thrown("execute");
      return calls.map((c) => ({ toolCallId: c.id, content: world.delegate?.content ?? "delegate says: check the loader", isError: !!world.delegate?.isError }));
    },
    phaseRefuses: () => !!world.phaseRefuses,
    getLogRingBuffer: () => [],
    buildStructuredProgressSignal: (prompt: string, title: string, signal: any, language?: string) => {
      push(`depsSignal ${J([prompt, title, language])}`);
      return { ...signal, userSummary: `d:${signal.message}` };
    },
  };

  const tracker = new ControlLoopTracker(world.trackerConfig ?? {});
  for (let i = 0; i < (world.preGates ?? 0); i++) tracker.recordGate({ kind: world.preKind ?? "verifier_continue", reason: "earlier", gate: "earlier gate", iteration: i });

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
    buildPhaseOutcomeTelemetry: (p: any) => ({ verifierDecision: p.verifierDecision, retryCount: p.state?.reflectionCount, failureFingerprint: p.failureReason ?? undefined, inputTokens: p.usage?.inputTokens }),
    usageHandler: undefined,
  };
  const bg = {
    progressAssessmentEnabled: world.assessment,
    controlLoopTracker: tracker,
    workerCollector: world.collector ? { toolTrace: [], childWorkerResults: [], verifierResult: undefined } : undefined,
    progressTitle: "Title",
    progressLanguage: world.language ?? "en",
    iteration: world.iteration ?? 3,
    workspaceLease: undefined,
    systemPrompt: "SYSTEM",
    emitProgress: (m: any) => push(`progress ${J([m.kind, m.message, m.userSummary, m.files, m.delegationType])}`),
    buildStructuredProgressSignal: (prompt: string, title: string, signal: any, language?: string) => {
      push(`signal ${J([prompt, title, language])}`);
      return { ...signal, userSummary: `s:${signal.message}` };
    },
    getClarificationContext: () => clarificationContext,
    formatBoundaryVisibleText: (d: any) => (world.format === "empty" ? "" : world.format === "absent" ? undefined : `[${d.kind}] ${d.visibleText}`),
    appendVisibleAssistantMessage: (s: any, content: string) => { push(`append ${J(content)}`); s.messages.push({ role: "assistant", content }); },
    synthesizeUserFacingResponse: synthesize,
    persistSessionToMemory: async (chatId: string, messages: any[], force: boolean) => { push(`persist ${J([chatId, messages.length, force])}`); thrown("persist"); },
    getVisibleTranscript: (s: any) => [...s.messages],
  };
  const interactive = { systemPrompt: "SYSTEM", progressAssessmentEnabled: world.assessment, controlLoopTracker: world.noTracker ? undefined : tracker };

  const executing = createInitialState(world.prompt);
  const state: any = {
    ...executing,
    phase: world.phase ?? AgentPhase.EXECUTING,
    iteration: world.iteration ?? 0,
    stepResults: Array.from({ length: world.steps ?? 0 }, (_, i) => ({ toolName: "file_read", success: i % 3 !== 0, summary: `step ${i}`, timestamp: 1 })),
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
  let result: string;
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
  } catch (error: any) {
    result = `threw ${error.message}`;
  }
  push(`result ${result}`);
  running = false;
  await turn();
  for (const entry of logs()) trace.push(`log ${entry}`);
  trace.push(`session ${J(session.messages)}`);
  trace.push(`journal ${J(journal.buildPromptSection(AgentPhase.EXECUTING))}`);
  if (bg.workerCollector) trace.push(`collector ${J(bg.workerCollector.verifierResult?.summary)}`);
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

const count = Number(process.env.SB_COUNT ?? 800);
// Turn stamps are off where the conformance sweep reads the disk: how many turns a read takes is
// the system's.
for (let i = 0; i < count; i++) {
  const world = { ...draw(ENTRIES[i % ENTRIES.length]!), seq: i };
  await rec.caseAsync(`${world.entry} ${i}`, "world", world, () => runWorld(JSON.parse(JSON.stringify(world))));
}
for (let i = 0; i < Number(process.env.SB_FOCUSED ?? 700); i++) {
  const world = { ...focused(ENTRIES[i % ENTRIES.length]!), seq: count + i };
  await rec.caseAsync(`focused ${world.entry} ${i}`, "world", world, () => runWorld(JSON.parse(JSON.stringify(world))));
}
rec.write();
