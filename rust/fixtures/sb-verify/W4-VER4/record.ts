// Records the original of this unit at its public surface. Texts are drawn from word lists that
// meet the patterns; SB_SEED draws held-out inputs. The clock is a variable the script moves; the
// collaborators are fakes that write down every call in order.
import { AgentPhase } from "../../../../src/agents/agent-state.js";
import { ControlLoopTracker, computeAdaptiveHardCap, readOnlyStreakGate, restrictToProgressTools } from "../../../../src/agents/autonomy/control-loop-tracker.js";
import { ErrorRecoveryEngine } from "../../../../src/agents/autonomy/error-recovery.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";
import { InteractionPolicyStateMachine } from "../../../../src/agents/autonomy/interaction-policy.js";
import {
  LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT, buildLoopRecoveryReviewRequest, parseLoopRecoveryReviewDecision, sanitizeLoopRecoveryReviewDecision,
} from "../../../../src/agents/autonomy/loop-recovery-review.js";
import {
  PROGRESS_ASSESSMENT_SYSTEM_PROMPT, buildBehavioralSnapshot, buildDirectiveGate, buildProgressAssessmentRequest,
  buildStuckCheckpointMessage, parseProgressAssessment, runProgressAssessment, stuckVerdictContradictedBy,
} from "../../../../src/agents/autonomy/progress-assessment.js";
import { TaskPlanner } from "../../../../src/agents/autonomy/task-planner.js";
import { runEvidence } from "../../../../src/agents/providers/selection/run-evidence.js";
import { random, recorder } from "../../../crates/sb-replay/node/recorder.mjs";

const record = recorder("sb-verify/W4-VER4");
const seed = Number(process.env.SB_SEED ?? 4404);
const rand = random(seed);
const int = (n: number) => Math.floor(rand() * n);
const pick = <T>(list: readonly T[]): T => list[int(list.length)]!;
const some = <T>(list: readonly T[], most: number): T[] => Array.from({ length: int(most + 1) }, () => pick(list));
const chance = (p: number) => rand() < p;
const maybe = <T>(p: number, make: () => T): T | undefined => (chance(p) ? make() : undefined);
const clean = <T>(value: T): T => (value === undefined ? value : (JSON.parse(JSON.stringify(value)) as T));

const START = 1_800_000_000_000;
let clock = START;
Date.now = () => clock;
const RealDate = Date;
(globalThis as { Date: unknown }).Date = class extends RealDate {
  constructor(...args: unknown[]) {
    if (args.length === 0) super(clock);
    else super(...(args as [number]));
  }
  static now() { return clock; }
};

// ---- texts ------------------------------------------------------------------------------------
const phrases = [
  "I", "we", "added", "created", "fixed", "implemented", "wrote", "set up", "done", "Done.", "tamamlandı", "bitti", "yaptım", "ekledim",
  "could not", "couldn't", "cannot", "failed to", "was unable to", "not", "yet", "the", "this", "task", "build", "test", "tests", "error",
  "is", "still", "but", "```", "ok", "okay", "OK", "yes", "Yes", "approve", "approved", "proceed", "continue", "lgtm", "go ahead", "looks good",
  "sounds good", "ship it", "tamam", "devam", "evet", "onaylıyorum", "ONAY", "please", "thanks", "the plan", "do it", "all right",
  "let's", "let’s", "lütfen", "edebilirsin", "no", "but first", "what", "?", "if", "don't", "change", "add a test", "İ", "K", "ß",
  "Assets/Foo.cs", "Player.cs", "config.json", "`src/a b.ts`", "file_read", "plan=", "[TAG]", "- item", "\n- ", "\n## ", "\n",
  "  ", "\t", "\u00a0", "—", "–", ".", "!", ",", ":", "(", ")", "\"",
];
const odd = ["😀", "\ud800", "\udc00", "e\u0301", "\ufeff", "Σ", "ǅ", "K", "\u2028", "’"];
const word = () => (chance(0.05) ? pick(odd) : pick(phrases));
const soup = (most: number, sep = " ") => {
  const parts: string[] = [];
  const n = int(most + 1);
  for (let i = 0; i < n; i++) parts.push(word());
  return parts.join(chance(0.8) ? sep : "");
};
const long = () => {
  const base = soup(12) + pick(["x", "😀", " ", "é"]);
  return base.repeat(1 + int(30));
};
const text = () => (chance(0.1) ? long() : chance(0.08) ? "" : soup(14));

const tools = [
  "file_read", "file_write", "file_edit", "file_create", "shell_exec", "grep_search", "list_directory", "find_file", "get_project_info",
  "strada_search_api", "batch_execute", "dotnet_build", "dotnet_test", "unity_verify_change", "unity_compile_status", "unity_build_settings",
  "unity_console_analyze", "unity_test_run", "unity_scene_create", "unity_import_asset_package", "unity_stats", "git_status", "my_tool",
  "strada_create_module", "vault_search",
];

// ---- run evidence -----------------------------------------------------------------------------
for (let i = 0; i < 400; i++) {
  const report = text();
  const trace = some(tools, 4).map((toolName) => ({ toolName, success: chance(0.75) }));
  const touched = chance(0.8) ? [] : [pick(["a.cs", "b.json"])];
  record.case(`evidence ${i}`, "evidence", { report, trace, touched }, () => runEvidence(report, trace, touched));
}

// ---- interaction policy -----------------------------------------------------------------------
for (let i = 0; i < 500; i++) {
  clock = START;
  const policy = new InteractionPolicyStateMachine();
  const chats = ["a", "b"];
  const users = ["u1", "u2"];
  const steps = Array.from({ length: 1 + int(8) }, () => {
    const chat = pick(chats);
    switch (int(6)) {
      case 0: return { do: "require", chat, reason: chance(0.3) ? pick(["", "  "]) : soup(4), plan: maybe(0.7, () => (chance(0.3) ? "  " : soup(5))), by: pick(users) };
      case 1: case 2: return { do: "note", chat, text: soup(int(2) === 0 ? 3 : 9, chance(0.7) ? " " : ", "), by: pick(users) };
      case 3: return { do: "block", chat, write: chance(0.8) };
      case 4: return { do: "clear", chat };
      default: return { do: "tick", ms: int(5000) };
    }
  });
  const run = () => steps.map((step) => {
    const gate = (g: ReturnType<InteractionPolicyStateMachine["get"]> | null) => g ? clean({ ...g, requestedAt: g.requestedAt - START }) : null;
    switch (step.do) {
      case "require": policy.requirePlanReview(step.chat!, step.reason!, step.plan, step.by!); return gate(policy.get(step.chat!));
      case "note": return gate(policy.noteUserMessage(step.chat!, step.text!, step.by!));
      case "block": return policy.getWriteBlock(step.chat!, step.write!);
      case "clear": policy.clear(step.chat!); return gate(policy.get(step.chat!));
      default: clock += step.ms!; return null;
    }
  });
  record.case(`policy ${i}`, "policy", { steps: clean(steps) }, run);
}

// ---- loop recovery review ---------------------------------------------------------------------
record.case("loop prompt", "loop-prompt", {}, () => LOOP_RECOVERY_REVIEW_SYSTEM_PROMPT);
const list = () => some(["a", "read x", "", "Player.cs", "😀 y"], 3);
for (let i = 0; i < 150; i++) {
  const brief = clean({
    fingerprint: soup(3), latestReason: maybe(0.6, () => soup(3)), verifierSummary: maybe(0.6, () => soup(3)),
    requiredActions: list(), recentToolSummaries: list(), touchedFiles: list(), recentUserFacingProgress: list(),
    recoveryEpisode: int(9), availableDelegations: list(),
  });
  const opts = maybe(0.6, () => clean({ daemonMode: maybe(0.6, () => chance(0.5)), maxRecoveryEpisodes: maybe(0.5, () => int(9)) }));
  record.case(`loop request ${i}`, "loop-request", { brief, opts }, () => buildLoopRecoveryReviewRequest(brief, opts));
}
const value = (): unknown => pick([
  () => soup(4), () => long(), () => `  ${soup(3)}  `, () => 7, () => null, () => true, () => ["a"], () => ({}), () => "blocked",
])();
const reply = (keys: string[]) => {
  const object: Record<string, unknown> = {};
  for (const key of keys) if (chance(0.6)) object[key] = value();
  let body = chance(0.15) ? pick(["null", "0", "false", "\"\"", "\"x\"", "[1]", "[]", "{}", "1", "true"]) : JSON.stringify(object);
  if (chance(0.25)) body = "```json\n" + body + "\n```";
  if (chance(0.2)) body = soup(3) + body + soup(3);
  if (chance(0.1)) body = body.slice(0, int(body.length));
  if (chance(0.1)) body = `  \n${body}\n `;
  return body;
};
for (let i = 0; i < 600; i++) {
  const body = reply(["decision", "reason", "recommendedNextAction", "delegationTask", "summary", "reviewUnavailable"]);
  record.case(`loop reply ${i}`, "loop-reply", { text: body }, () => {
    const parsed = parseLoopRecoveryReviewDecision(body);
    return { parsed, sanitized: clean(sanitizeLoopRecoveryReviewDecision(parsed)) };
  });
}

// ---- execution journal ------------------------------------------------------------------------
const phases = Object.values(AgentPhase);
const state = () => ({
  plan: chance(0.3) ? null : text(), lastReflection: chance(0.5) ? null : text(),
  stepResults: some(tools, 6).map((toolName) => ({ toolName, success: chance(0.6) })),
});
for (let i = 0; i < 250; i++) {
  clock = START;
  const journal = new ExecutionJournal(soup(5));
  const drawStep = () => {
    switch (int(12)) {
      case 0: return { do: "plan", plan: chance(0.2) ? null : text(), phase: pick(phases) };
      case 1: {
        const calls = some(tools, 6).map((name) => ({ id: "c", name, input: {} }));
        const results = Array.from({ length: chance(0.8) ? calls.length : int(6) }, () => ({ toolCallId: "c", content: text(), isError: maybe(0.7, () => chance(0.5)) }));
        return { do: "batch", phase: pick(phases), calls, results };
      }
      case 2: return { do: "reflect", decision: pick(["CONTINUE", "REPLAN", "DONE", "DONE_WITH_SUGGESTIONS"]), text: chance(0.3) ? null : text() };
      case 3: return { do: "verifier", result: clean({ decision: pick(["approve", "continue", "replan"]), summary: chance(0.1) ? "" : soup(5).toWellFormed(), gate: maybe(0.7, () => soup(30, chance(0.5) ? "\n- " : " ")) }) };
      case 4: return { do: "outcome", phase: pick(["planning", "executing"]), status: pick(["approved", "continued", "replanned", "blocked", "failed"]), reason: text() };
      case 5: return { do: "world", summary: chance(0.2) ? "  " : text(), fingerprint: chance(0.2) ? "" : text() };
      case 6: return { do: "replan", state: state(), reason: chance(0.2) ? "" : text() };
      case 7: return { do: "progress", summary: text() };
      case 8: return { do: "episode", fingerprint: soup(3), decision: pick(["continue_local", "replan_local", "blocked"]), summary: chance(0.3) ? "" : text() };
      case 9: return { do: "diagnosis", type: pick(["analysis", "code_review"]), summary: text() };
      case 10: return { do: "tick", ms: int(100) };
      default: return chance(0.5)
        ? { do: "seed", snapshot: clean({ verifierSummary: maybe(0.6, () => (chance(0.2) ? "" : soup(4))), learnedInsights: some([soup(3), "x", "y".repeat(500), "z".repeat(501)], 4) }) }
        : { do: "brief", fingerprint: soup(2), latestReason: maybe(0.5, () => soup(3)), touchedFiles: maybe(0.6, list), recoveryEpisode: int(4), availableDelegations: list() };
    }
  };
  const steps = Array.from({ length: 1 + int(i % 10 === 0 ? 160 : 18) }, () => ({ ...drawStep(), snap: chance(0.15) }));
  const run = () => {
    const seen: unknown[] = [];
    for (const step of steps as Array<Record<string, any>>) {
      switch (step.do) {
        case "plan": journal.recordPlan(step.plan, step.phase, "p", "m"); break;
        case "batch": journal.recordToolBatch({ phase: step.phase, toolCalls: step.calls, toolResults: step.results }); break;
        case "reflect": journal.recordReflection(step.decision, step.text); break;
        case "verifier": journal.recordVerifierResult(step.result); break;
        case "outcome": journal.recordPhaseOutcome(step as never); break;
        case "world": journal.attachProjectWorldContext(step as never); break;
        case "replan": journal.beginReplan({ state: step.state, reason: step.reason }); break;
        case "progress": journal.recordUserFacingProgress(step.summary); break;
        case "episode": journal.recordLoopRecoveryEpisode(step as never); break;
        case "diagnosis": journal.recordDelegatedDiagnosis(step.type, step.summary); break;
        case "tick": clock += step.ms; break;
        case "seed": journal.seedFromSnapshot(step.snapshot); break;
        default: seen.push(clean(journal.buildRecoveryBrief(step as never)));
      }
      if (seen.length === 0 || step.snap) seen.push(clean(journal.snapshot()));
    }
    for (const phase of phases) seen.push(journal.buildPromptSection(phase));
    seen.push(clean(journal.snapshot()), journal.getLearnedInsights());
    return seen;
  };
  record.case(`journal ${i}`, "journal", { steps: clean(steps) }, run);
}

// ---- control loop tracker ---------------------------------------------------------------------
const kinds = ["clarification_internal_continue", "visibility_internal_continue", "reflection_continue", "verifier_continue", "verifier_replan"] as const;
const gates = [
  "[COMPILE] fix it\n\n[MODULE SHAPE] more", "Required verifier actions:\n [TEST ASSEMBLY ×2] x", "Failed verifier checks:\n- build: red\n- conformance_x: bad\n- Not: no\n",
  "\nFailed verifier checks:\n- a-b: c", "plain gate", "[lower] no\n\n [UPPER_1 .:#] yes", "", "[A] too short", "[AB]\n\n[AB]", "İ [ZZ] K",
];
const reasons = ["same reason every time", "The verifier said NO!", "", "İstanbul K check", "x".repeat(200), "😀😀 a", "  spaced   out  "];
for (let i = 0; i < 400; i++) {
  clock = START;
  const config = clean({
    sameFingerprintThreshold: maybe(0.3, () => 1 + int(8)), sameFingerprintWindow: maybe(0.2, () => int(12)),
    gateDensityThreshold: maybe(0.3, () => 2 + int(12)), gateDensityWindow: maybe(0.3, () => int(12)),
    staleAnalysisThreshold: chance(0.5) ? 100 : maybe(0.4, () => 1 + int(6)), maxRecoveryEpisodes: maybe(0.2, () => int(6)),
    hardCapReplan: maybe(0.2, () => int(6)), hardCapBlock: maybe(0.2, () => int(9)),
  });
  const readonly = some(tools, 4);
  const tracker = new ControlLoopTracker({ ...config, now: () => clock, toolMetadata: (name) => (readonly.includes(name) ? { readOnly: false } : undefined) });
  let iteration = 0;
  const focus = some(tools, 3);
  const fingerprints = ["a:{}", "b:{}", "c"];
  const steps = Array.from({ length: 1 + int(70) }, () => {
    switch (int(14)) {
      case 0: case 1: case 2: {
        iteration += int(5) - (chance(0.1) ? 6 : 0);
        return clean({ do: "gate", event: { kind: pick(kinds.slice(0, chance(0.7) ? 2 : 5)), reason: maybe(0.7, () => pick(reasons)), gate: maybe(0.6, () => pick(gates)), iteration } });
      }
      case 3: return { do: "tick", ms: pick([1000, 60_000, 300_000, 899_999, 900_000, 1]) };
      case 4: return { do: "take" };
      case 5: return { do: pick(["clean", "intervene", "stall"]) };
      case 6: return { do: "recover", fingerprint: pick(["read_only_stall", "clarification_internal_continue:test", "x"]) };
      default: {
        const tool = chance(0.05) ? undefined : chance(0.04) ? "" : chance(0.6) && focus.length ? pick(focus) : pick(tools);
        return clean({ do: "tool", tool, call: maybe(0.7, () => pick(fingerprints)), result: maybe(0.6, () => pick(["ok", "ok:idle", "err"])) });
      }
    }
  });
  const run = () => (steps as Array<Record<string, any>>).map((step) => {
    let out: unknown = null;
    switch (step.do) {
      case "gate": out = clean(tracker.recordGate(step.event)); break;
      case "tick": clock += step.ms; break;
      case "take": out = tracker.takeUnreportedReadOnlyStall(); break;
      case "clean": tracker.markVerificationClean(1); break;
      case "intervene": tracker.noteIntervention(); out = tracker.lastInterventionAt() - START; break;
      case "stall": out = tracker.readOnlyStall(); break;
      case "recover": out = tracker.markRecoveryAttempt(step.fingerprint); break;
      default: tracker.markToolExecution(step.tool, step.call, step.result);
    }
    return [out, tracker.getConsecutiveTextOnlyGates(), tracker.getConsecutiveReadOnlyToolCalls(), tracker.hadMutationsSinceLastReset(), tracker.getReadOnlyStreakReports()];
  });
  record.case(`tracker ${i}`, "tracker", { config, readonly, steps }, () => ({ caps: [tracker.maxRecoveryEpisodes, tracker.hardCapReplan, tracker.hardCapBlock], seen: run() }));
}
for (let i = 0; i < 300; i++) {
  const input = clean({
    replan: int(12) - 2, block: int(14) - 2,
    ctx: { phase: pick(phases), totalStepCount: int(3), hasActivePlan: chance(0.5), failedApproachCount: int(4), reflectionOverrideCount: maybe(0.7, () => int(9) - 1) },
    level: maybe(0.7, () => int(5)), calls: int(30), reason: soup(3).toWellFormed(), tools: some(tools, 5),
  });
  record.case(`cap ${i}`, "cap", input, () => ({
    cap: computeAdaptiveHardCap(input.replan, input.block, input.ctx),
    gate: readOnlyStreakGate({ calls: input.calls, reason: input.reason }, input.level),
    kept: restrictToProgressTools(input.tools.map((name) => ({ name }))).map((t) => t.name),
  }));
}

// ---- progress assessment ----------------------------------------------------------------------
record.case("progress prompt", "progress-prompt", {}, () => PROGRESS_ASSESSMENT_SYSTEM_PROMPT);
const key = "sk-" + "a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6";
const goal = () => chance(0.15) ? `use ${key} for ${soup(4)}` : chance(0.15) ? "x".repeat(190) + ` ${key} 😀` : text();
for (let i = 0; i < 300; i++) {
  clock = START;
  const params = {
    prompt: goal(), draftExcerpt: text(), touchedFileCount: int(4), consecutiveTextOnlyGates: int(4), startedAgo: int(900_000),
    state: {
      phase: pick(phases), plan: chance(0.5) ? null : "p", reflectionCount: int(3), failedApproaches: some(["a"], 2), consecutiveErrors: int(3),
      stepResults: Array.from({ length: int(14) }, () => ({ toolName: pick(tools), success: chance(0.6), ago: int(900_000) })),
    },
    assessment: clean({ verdict: pick(["progressing", "stuck"]), confidence: pick(["high", "medium", "low"]), directive: maybe(0.7, () => (chance(0.2) ? "  " : text())) }),
    touched: some(["a.cs", "b.cs", "c.cs", "", "😀"], 8),
  };
  record.case(`progress ${i}`, "progress", params, () => {
    const stepResults = params.state.stepResults.map((s) => ({ toolName: s.toolName, success: s.success, summary: "", timestamp: clock - s.ago }));
    const snapshot = buildBehavioralSnapshot({ ...params, state: { ...params.state, stepResults } as never, taskStartedAtMs: clock - params.startedAgo });
    return {
      snapshot,
      request: buildProgressAssessmentRequest(snapshot),
      veto: stuckVerdictContradictedBy(snapshot, stepResults) ?? null,
      directive: buildDirectiveGate(params.assessment),
      checkpoint: buildStuckCheckpointMessage(params.prompt, params.assessment, params.touched),
    };
  });
}
const assessmentReply = () => {
  const object: Record<string, unknown> = {};
  if (chance(0.9)) object.verdict = chance(0.9) ? pick(["progressing", "stuck"]) : value();
  if (chance(0.9)) object.confidence = chance(0.9) ? pick(["high", "medium", "low"]) : value();
  if (chance(0.7)) object.directive = value();
  let body = chance(0.1) ? pick(["null", "1", "\"stuck\"", "[]"]) : JSON.stringify(object);
  if (chance(0.25)) body = "```json\n" + body + "\n```";
  if (chance(0.2)) body = soup(3) + body + soup(3);
  if (chance(0.1)) body = body + " {\"verdict\":\"stuck\",\"confidence\":\"low\"}";
  return body;
};
for (let i = 0; i < 400; i++) {
  const body = assessmentReply();
  record.case(`progress reply ${i}`, "progress-reply", { text: body }, () => clean(parseProgressAssessment(body)));
}
for (let i = 0; i < 80; i++) {
  const input = clean({
    reviewer: { providerName: pick(["p", "q"]), modelId: maybe(0.6, () => "m") },
    servedBy: maybe(0.5, () => clean({ provider: pick(["p", "r"]), model: maybe(0.5, () => "s") })),
    text: assessmentReply(), usage: maybe(0.7, () => ({ inputTokens: int(100), outputTokens: 2, totalTokens: 3 })),
    chatThrows: chance(0.15), recordThrows: chance(0.15),
  });
  await record.caseAsync(`assess ${i}`, "assess", input, async () => {
    const log: unknown[] = [];
    const snapshot = buildBehavioralSnapshot({
      prompt: "fix Player.cs", draftExcerpt: "d", touchedFileCount: 1, consecutiveTextOnlyGates: 2, taskStartedAtMs: clock,
      state: { phase: AgentPhase.EXECUTING, plan: null, reflectionCount: 0, failedApproaches: [], consecutiveErrors: 0, stepResults: [] } as never,
    });
    const provider = {
      async chat(system: string, messages: Array<{ role: string; content: string }>, toolList: unknown[]) {
        log.push(["chat", system.length, messages, toolList.length]);
        await Promise.resolve();
        log.push("chat settles");
        if (input.chatThrows) throw new Error("down");
        return { text: input.text, usage: input.usage, servedBy: input.servedBy };
      },
    };
    const pending = runProgressAssessment(snapshot, { provider, ...input.reviewer } as never, {
      recordAuxiliaryUsage: (name, usage, _handler, model) => {
        log.push(["usage", name, usage ?? null, model ?? null]);
        if (input.recordThrows) throw new Error("no");
      },
    });
    log.push("called");
    const result = await pending;
    return { log, result: clean(result) };
  });
}

// ---- task planner -----------------------------------------------------------------------------
const UUID = /^taskrun_[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const masked = (id: string | null | undefined) => (id && UUID.test(id) ? "$ID" : (id ?? null));
const input = () => clean({ path: pick(["a.cs", "b.cs"]), n: int(3), flag: chance(0.5), none: null, list: [1, "a"], deep: { a: 1 } });
for (let i = 0; i < 300; i++) {
  clock = START;
  const options = clean({ iterationBudget: maybe(0.6, () => pick([0, 1, 3, 10, 50, -4, 2.5])), buildToolName: maybe(0.2, () => "dotnet_build") });
  const planner = new TaskPlanner(options);
  const steps = Array.from({ length: 1 + int(25) }, () => {
    switch (int(14)) {
      case 0: return clean({ do: "start", sessionId: pick(["s", ""]), chatId: maybe(0.5, () => "c"), userId: maybe(0.5, () => "u"), projectId: maybe(0.5, () => "pr"), taskDescription: soup(4), pipeline: chance(0.6), sinkThrows: chance(0.1) });
      case 1: return clean({ do: "end", success: chance(0.5), finalOutput: maybe(0.5, () => soup(3)), hadErrors: chance(0.5), errorCount: int(4), appliedInstinctIds: maybe(0.3, () => ["i1"]), suppressTrajectoryRecord: maybe(0.3, () => chance(0.5)) });
      case 2: return { do: "error", summary: text() };
      case 3: return { do: chance(0.5) ? "window" : "reset" };
      case 4: return { do: "tick", ms: int(5000) };
      case 5: {
        if (chance(0.3)) return { do: "replay", context: null };
        const phase = () => clean({ phase: "planning", role: "planner", provider: pick(["p", " q ", "  "]), model: maybe(0.6, () => pick(["m", " "])), source: "supervisor-strategy", status: maybe(0.5, () => "approved"), retryCount: maybe(0.5, () => int(5) - 2), rollbackDepth: maybe(0.5, () => int(5) - 2), timestamp: 5 });
        const s = () => maybe(0.6, () => (chance(0.3) ? "  " : ` ${soup(3)} `));
        return { do: "replay", context: clean({ projectWorldFingerprint: s(), projectWorldSummary: s(), branchSummary: s(), verifierSummary: s(), learnedInsights: maybe(0.7, () => some([" a ", "", "b", "  "], 8)), phaseTelemetry: maybe(0.7, () => Array.from({ length: int(16) }, phase)) }) };
      }
      default: {
        const tool = pick(tools);
        const batch = tool === "batch_execute";
        return clean({ do: "tool", tool, isError: chance(0.35), input: batch ? { operations: some(["file_write", "file_read", "dotnet_build"], 3).map((t) => ({ tool: t, input: {} })) } : maybe(0.8, input), output: maybe(0.7, () => (batch && chance(0.5) ? JSON.stringify({ results: [{ tool: "file_edit", success: chance(0.5) }, { tool: "dotnet_build", success: true }] }) : soup(4))) });
      }
    }
  });
  const run = () => {
    const sunk: unknown[] = [];
    let throws = false;
    const pipeline = {
      recordTrajectory(params: Record<string, any>) {
        const { steps: trajectory, outcome, ...rest } = params;
        // The contract type the port hands on holds these texts as UTF-8: a lone surrogate becomes U+FFFD.
        const utf8 = (value: unknown) => (value === undefined ? value : JSON.parse(JSON.stringify(value), (_key, v) => (typeof v === "string" ? v.toWellFormed() : v)));
        sunk.push(clean({
          ...rest, taskRunId: masked(rest.taskRunId), taskDescription: utf8(rest.taskDescription),
          steps: trajectory.map((s: Record<string, any>) => ({ ...s, timestamp: s.timestamp - START })),
          outcome: outcome.replayContext === undefined ? outcome : {
            ...outcome,
            replayContext: {
              ...outcome.replayContext,
              projectWorldFingerprint: utf8(outcome.replayContext.projectWorldFingerprint),
              phaseTelemetry: utf8(outcome.replayContext.phaseTelemetry),
            },
          },
        }));
        if (throws) throw new Error("sink down");
      },
    };
    const seen = (steps as Array<Record<string, any>>).map((step) => {
      let out: unknown = null;
      try {
        switch (step.do) {
          case "start": throws = step.sinkThrows; planner.startTask({ ...step, learningPipeline: step.pipeline ? pipeline : undefined } as never); out = masked(planner.getTaskRunId()); break;
          case "end": planner.endTask(step as never); break;
          case "error": planner.recordError(step.summary); break;
          case "window": planner.resetBudgetWindow(); break;
          case "reset": planner.reset(); break;
          case "tick": clock += step.ms; break;
          case "replay": planner.attachReplayContext(step.context); break;
          default: planner.trackToolCall(step.tool, step.isError, step.input, step.output);
        }
      } catch (error) {
        out = { thrown: (error as Error).message };
      }
      const started = planner.getTaskStartedAt();
      return [out, planner.getStateInjection(), planner.isActive(), started === null ? null : started - START, planner.getState()];
    });
    const trajectory = planner.getTrajectorySteps().map((s) => clean({ ...s, timestamp: s.timestamp - START }));
    return { seen: clean(seen), sunk, trajectory };
  };
  record.case(`planner ${i}`, "planner", { options, steps }, run);
}

// ---- error recovery ---------------------------------------------------------------------------
const codes = ["CS0246", "CS0103", "CS1061", "CS0029", "CS1002", "CS0012", "CS0006", "CS0101", "CS0122", "CS0115", "CS8600", "CS9999", "MSB3073", "NU1101", "ABC1", "UNT0001"];
const files = ["Assets/A.cs", "Assets/B c.cs", "/abs/C.cs", "😀.cs", "d(1).cs", "e.cs"];
const errorLine = () => `${pick(["", "  ", "\t", "\n\n  "])}${pick(files)}(${pick(["1", "0", "42", "007", "99999999999999999999999"])},${int(30)}): ${pick(codes)} ${pick(["—", "—", "-"])} ${chance(0.3) ? soup(5) : "message " + pick(codes)}${pick(["", " ", "\r"])}`;
const output = (tool: string) => {
  if (tool === "dotnet_build") return (chance(0.6) ? "### Errors\n" : "") + Array.from({ length: int(chance(0.1) ? 20 : 4) }, errorLine).join("\n") + (chance(0.3) ? "\nBuild succeeded" : "");
  if (tool === "dotnet_test") return (chance(0.6) ? "FAILED\n" : "passed\n") + some([" ✗ T1", "  ✗ Tест  ", "✗ no indent", "\t✗ \ud800x", "ok"], 4).join("\n");
  return pick(["Unhandled Exception: boom", "Error:   spaced  ", "FATAL: x\nError: y", "fatal: lower", "panic: z", "Exception:\n\nnext line", "Something went wrong", "x".repeat(299) + "😀 tail", "", "all good"]);
};
const errorTools = ["dotnet_build", "dotnet_build", "dotnet_test", "shell_exec", "custom_tool", "file_write"];
for (let i = 0; i < 400; i++) {
  clock = START;
  const engine = new ErrorRecoveryEngine();
  const plan = clean({
    learning: chance(0.85),
    config: maybe(0.8, () => clean({ sessionId: maybe(0.6, () => "sess"), userId: maybe(0.5, () => "user"), enableLearning: maybe(0.1, () => false), resolve: maybe(0.6, () => pick(["run-1", null, "throws"])) })),
    shown: pick(["learned text", "", "x\ny"]), ids: chance(0.15),
    hookThrows: maybe(0.1, () => pick(["before", "after", "discard"])),
  });
  const many = i % 25 === 0;
  const steps = Array.from({ length: 1 + int(many ? 60 : 14) }, (_, at) => {
    switch (int(many ? 3 : 10)) {
      case 0: return { do: "flush" };
      case 1: if (!many) return { do: "tick", ms: pick([1, 119_999, 120_000, 120_001, 1000]) };
      // falls through
      case 2: case 3: case 4: case 5: case 6: case 7: {
        const tool = many ? `tool${int(40)}` : pick(errorTools);
        return clean({ do: "analyze", tool, content: chance(0.25) ? "Build succeeded" : output(tool), isError: chance(many ? 0.85 : 0.6) });
      }
      case 8: {
        // W4-13: a success reported otherwise than "observed-success" would fill the pattern memory, which the port leaves out.
        const success = chance(0.7);
        const derivation = success ? "observed-success" : maybe(0.4, () => pick(["reported", "observed-success"]));
        return clean({ do: "resolve", tool: pick(errorTools), correlationId: maybe(0.3, () => pick(["id-1", "other"])), taskRunId: maybe(0.3, () => "given"), ids: maybe(0.3, () => ["r1"]), action: soup(3), success, time: maybe(0.3, () => 5), attempts: maybe(0.3, () => 2), derivation });
      }
      default: return { do: "enabled", at };
    }
  });
  await record.caseAsync(`recovery ${i}`, "recovery", { plan, steps }, async () => {
    const log: unknown[] = [];
    let issued = 0;
    const context = (c: Record<string, any>) => clean({ ...c, timestamp: c.timestamp.getTime() - START });
    const hooks = {
      enable: () => { log.push("enable"); },
      disable: () => { log.push("disable"); },
      onBeforeErrorAnalysis(c: Record<string, any>) {
        log.push(["before", context(c)]);
        if (plan.hookThrows === "before") throw new Error("before failed");
        issued += 1;
        return { suggestions: [], recoveryInjection: plan.shown, correlationId: plan.ids ? "" : `id-${issued}` };
      },
      async onAfterErrorResolution(r: Record<string, any>) {
        const { errorContext, ...rest } = r;
        // The contract type the port hands on has no signature; the hooks do not read it.
        const { signature: _signature, ...analysis } = errorContext.analysis;
        log.push(["after", context({ ...errorContext, analysis }), clean(rest)]);
        await Promise.resolve();
        log.push("after settles");
        if (plan.hookThrows === "after") throw new Error("after failed");
      },
      discardExposure(id: string) {
        log.push(["discard", id]);
        if (plan.hookThrows === "discard") throw new Error("discard failed");
      },
    };
    if (plan.learning) {
      const { resolve, ...config } = plan.config ?? {};
      engine.enableLearning(hooks as never, plan.config === undefined ? undefined as never : {
        ...config,
        ...(resolve === undefined ? {} : { resolveTaskRunId: () => { log.push("resolve"); if (resolve === "throws") throw new Error("x"); return resolve ?? undefined; } }),
      });
    }
    for (const step of steps as Array<Record<string, any>>) {
      try {
        switch (step.do) {
          case "flush": await engine.flushLearning(); log.push("flushed"); break;
          // A sleep on the port's side runs what is queued before the time moves.
          case "tick": await new Promise((resolve) => setImmediate(resolve)); clock += step.ms; break;
          case "analyze": log.push(["analysis", clean(engine.analyze(step.tool, { toolCallId: "t", content: step.content, isError: step.isError }))]); break;
          case "resolve":
            await engine.recordResolution({
              toolName: step.tool, errorOutput: "e", analysis: { hasErrors: true, errorCount: 1, summary: "s", recoveryInjection: "r" }, action: step.action, success: step.success,
              resolutionTimeMs: step.time, attempts: step.attempts, appliedInstinctIds: step.ids, taskRunId: step.taskRunId, correlationId: step.correlationId, derivation: step.derivation,
            });
            log.push("resolved");
            break;
          default: log.push(["enabled", engine.isLearningEnabled()]);
        }
      } catch (error) {
        log.push(["thrown", (error as Error).message]);
      }
    }
    await engine.flushLearning();
    log.push("end");
    return log;
  });
}

record.write();
