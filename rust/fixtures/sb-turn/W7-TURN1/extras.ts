// The ported exports no other script records: the reflection and provider-health helpers of the
// runtime utils, the decision markers, phase telemetry, the supervisor fallback notice and the
// two reviewer choices.
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/extras.ts \
//     rust/fixtures/sb-turn/W7-TURN1/extras.json
//
// `SB_SEED` draws other inputs.
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { atCut, chance, clean, int, maybe, pick, seed, some, soup } from "./common.js";
import { logs } from "./logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import * as utils from "../../../../src/agents/orchestrator-runtime-utils.js";
import * as phase from "../../../../src/agents/orchestrator-phase-telemetry.js";
import { stripInternalDecisionMarkers } from "../../../../src/agents/orchestrator-supervisor-routing.js";
import { announceSupervisorFallback } from "../../../../src/agents/orchestrator-supervisor-fallback.js";
import { substitutedReviewer } from "../../../../src/agents/providers/selection/reviewer-choice.js";
import { clarificationReviewAssignment } from "../../../../src/agents/providers/selection/clarification-review-assignment.js";
import { withAssignment } from "../../../../src/agents/providers/selection/chosen-provider.js";
import { ProviderHealthRegistry } from "../../../../src/agents/providers/provider-health.js";
import { installModelSelector, ModelSelector } from "../../../../src/agents/providers/selection/model-selector.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "turn1-extras.log"));
const rec = recorder("W7-TURN1-extras");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
const turn = () => new Promise((resolve) => setImmediate(resolve));

const PHASES = ["planning", "executing", "reflecting", "replanning", "complete", "failed"];
const markerText = () => some(1 + int(6), () => pick([
  "<!-- memory:start -->", "<!-- memory:end -->", "<!--x:end-->", "<!--  re-retrieval:facts:start  -->", "DONE", "**DONE**", "REPLAN", "**CONTINUE**", "DONE_WITH_SUGGESTIONS",
  "\n", " ", "text", soup(3), "<think>hidden</think>", "<reasoning>", "[TOOL_CALL]", "```", "  - done.", "Status: DONE", "**REPLAN**: why",
])).join("");
const failureText = () => pick([
  "build failed with error CS1002", "Tests failed: expect 1 received 2", "quota exceeded", "HTTP 403: billing cycle quota exceeded", "status 403 usage limit", "HTTP 503 overloaded", "529 overloaded_error",
  "401 invalid api key", "status: 403 forbidden", "model is not supported", "model_not_found: no such model", "You have reached your weekly usage limit. Resets in 3 days", "rate limit, try again in 20s",
  "ECONNRESET", "", "CS0246", "assert failed", atCut(200, "q".repeat(30)), soup(10),
]);
const step = () => clean({
  toolName: pick(["file_read", "file_write", "shell_exec", "dotnet_build", "dotnet_test", "grep_search", "delegate_analysis"]), success: chance(0.5), summary: chance(0.6) ? failureText() : soup(5), timestamp: 1,
  errorCategory: maybe(0.3, () => pick(["provider_timeout", "build_failure", "test_failure", "tool_unavailable", "unknown", "abort", "network", "validation", "auth", "plan_rejected"])),
});
const stateSpec = () => clean({
  phase: pick(PHASES), plan: maybe(0.7, () => pick([soup(30), "", atCut(100, "p".repeat(40))])), stepResults: some(int(7), step), failedApproaches: some(int(3), () => soup(3)),
  reflectionCount: int(4), reflectionOverrideCount: int(6), loopDetectionBlocked: chance(0.1), lastReflection: maybe(0.4, () => soup(3)),
});
const stateOf = (s: any): any => ({
  phase: s.phase, taskDescription: "t", iteration: 0, plan: s.plan ?? null, stepResults: s.stepResults, failedApproaches: s.failedApproaches, reflectionCount: s.reflectionCount,
  lastReflection: s.lastReflection ?? null, consecutiveErrors: 2, learnedInsights: [], reflectionOverrideCount: s.reflectionOverrideCount, loopDetectionBlocked: s.loopDetectionBlocked,
});
const response = () => clean({
  text: pick(["", "  \n", soup(8), "I cannot complete this task.", "I was unable to finish: the build keeps failing.", "<think>only thought</think>", "<think>t</think>answer", "Done."]),
  toolCalls: maybe(0.3, () => [{ id: "c", name: "file_read", input: {} }]) ?? [], stopReason: pick(["end_turn", "end_turn", "tool_use", "max_tokens"]), empty: maybe(0.2, () => chance(0.5)),
});
const responseOf = (r: any): any => ({ text: r.text, toolCalls: r.toolCalls, stopReason: r.stopReason, ...(r.empty === undefined ? {} : { meta: { empty: r.empty } }) });

/** One exported function on its own input. */
// An absent field and an `undefined` one are the same record to every reader of these, and the
// port holds them as structs, so key order is not compared.
const sorted = (v: any): any =>
  Array.isArray(v) ? v.map(sorted) : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, sorted(v[k])])) : v;
const pure = (op: string, spec: any, run: (s: any) => unknown) => rec.case(`${op} ${n++}`, op, spec, () => sorted(JSON.parse(J(run(JSON.parse(J(spec)))) ?? "null")));
let n = 0;
for (let i = 0; i < 90; i++) {
  pure("markers", { text: maybe(0.9, markerText) ?? null }, (s) => stripInternalDecisionMarkers(s.text));
  pure("validate", { decision: pick(["CONTINUE", "REPLAN", "DONE", "DONE", "DONE_WITH_SUGGESTIONS"]), state: stateSpec() }, (s) => {
    const out = utils.validateReflectionDecision(s.decision, stateOf(s.state));
    return { decision: out.decision, overrideReason: out.overrideReason ?? null };
  });
  pure("approach", { state: stateSpec() }, (s) => utils.extractApproachSummary(stateOf(s.state)));
}
for (let i = 0; i < 60; i++) {
  pure("terminal", response(), (s) => utils.shouldSurfaceTerminalFailureFromReflection(responseOf(s)));
  pure("answer", response(), (s) => [utils.isEmptyProviderResponse(responseOf(s)), utils.holdsNoAnswer(responseOf(s))]);
  pure("insights", clean({ base: maybe(0.8, () => some(int(10), () => pick([" a ", "b", "", "  ", soup(2), "c\u00a0", "a"]))), extra: maybe(0.8, () => some(int(10), () => pick(["a", "d ", "e", "f", "g", "h", "i", "j", "k", "l", "m", soup(2)]))) }), (s) => utils.mergeLearnedInsights(s.base, s.extra));
  pure("fingerprint", { text: maybe(0.9, () => pick([failureText(), soup(40), "İSTANBUL ΣΣ 😀 x".repeat(int(20))])) ?? null }, (s) => utils.normalizeFailureFingerprint(s.text));
  pure("quotaStop", { entries: some(int(4), () => clean({ status: pick(["down", "healthy", "degraded"]), lastError: maybe(0.7, failureText) })) }, (s) => utils.isQuotaStop(s.entries));
  pure("failureRes", { text: failureText() }, (s) => [utils.BUILD_FAILURE_RE.test(s.text), utils.TEST_FAILURE_RE.test(s.text), utils.QUOTA_LIMIT_RE.test(s.text)]);
  pure("singleChain", clean({ count: maybe(0.6, () => int(4)) }), (s) => utils.isSingleProviderChain(s.count === undefined ? {} : { providerCount: s.count }));
}

// ─── provider health recording ───────────────────────────────────────────────
const OPTIONAL = ["recordQuotaExhaustedShort", "recordOverloadedShort", "recordQuotaHardStop", "recordCredentialRejected"];
function registry(has: string[], out: string[]): any {
  const methods = ["recordFailure", "recordQuotaExhausted", "recordOverloaded", ...has];
  return Object.fromEntries(methods.map((m) => [m, (...args: any[]) => {
    out.push(`${m} ${args.map((a) => (Number.isNaN(a) ? "NaN" : String(a))).join(" | ")}`);
  }]));
}
for (let i = 0; i < 220; i++) {
  pure("healthFailure", clean({ has: OPTIONAL.filter(() => chance(0.6)), name: "kimi", message: failureText(), single: maybe(0.7, () => chance(0.5)), retry: maybe(0.2, () => int(5000)) }), (s) => {
    const out: string[] = [];
    utils.recordProviderHealthFailure(registry(s.has, out), s.name, s.message, { isSingleProvider: s.single, retryAfterMs: s.retry });
    return out;
  });
}
// A bare provider's outcome, on the real registry: the entry it leaves (times as a cooldown length).
for (let i = 0; i < 100; i++) {
  pure("bareOutcome", clean({ chain: chance(0.15), single: chance(0.5), times: 1 + int(5), error: maybe(0.5, failureText), response: response() }), (s) => {
    ProviderHealthRegistry.resetInstance();
    const registry = ProviderHealthRegistry.getInstance();
    for (let k = 0; k < s.times; k++) {
      utils.recordBareProviderOutcome(registry, { name: "kimi", ...(s.chain ? { providerCount: 2 } : {}) }, s.error === undefined ? { response: responseOf(s.response) } : { error: new Error(s.error) }, { isSingleProvider: s.single });
    }
    const e = registry.getEntry("kimi");
    return e ? [e.status, e.consecutiveFailures, e.lastError ?? null, e.cooldownUntil === 0 ? 0 : e.cooldownUntil - e.lastFailureAt] : null;
  });
}

// ─── phase telemetry ─────────────────────────────────────────────────────────
const assignmentSpec = () => clean({
  providerName: pick(["kimi", "openai", "fallback"]), modelId: maybe(0.6, () => "m1"), role: pick(["planner", "executor", "reviewer", "synthesizer"]), reason: soup(3),
  traceSource: maybe(0.4, () => pick(["supervisor-strategy", "tool-turn-affinity"])),
  servedBy: maybe(0.4, () => clean({ provider: pick(["kimi", "openai", "other"]), model: maybe(0.6, () => "served-m") })),
  name: maybe(0.6, () => pick(["kimi", "chain(kimi→openai)", "fallback-chain", "Chain"])),
});
const assignmentOf = (a: any): any => ({ ...a, provider: a.name === undefined ? undefined : { name: a.name } });
const telemetrySpec = () => clean({
  verifierDecision: maybe(0.4, () => pick(["approve", "continue", "replan"])), phaseVerdict: maybe(0.2, () => "clean"), phaseVerdictScore: maybe(0.2, () => 0.5),
  retryCount: maybe(0.3, () => int(4)), inputTokens: maybe(0.3, () => int(9)), failureFingerprint: maybe(0.2, () => "fp"),
});
const task = { type: "debugging", complexity: "moderate", criticality: "low" };
const STATUS = ["approved", "continued", "replanned", "blocked", "failed"];
for (let i = 0; i < 90; i++) {
  pure("served", { assignment: assignmentSpec() }, (s) => phase.resolveServedIdentity(s.assignment, s.assignment.servedBy));
  pure("phaseNames", { phase: pick(PHASES), source: maybe(0.5, () => "tool-turn-affinity"), fallback: maybe(0.5, () => "clarification-review") }, (s) =>
    [phase.toExecutionPhase(s.phase), phase.resolveExecutionTraceSource({ traceSource: s.source }, s.fallback)]);
  pure("verifierReplan", clean({ state: stateSpec(), text: maybe(0.6, () => pick(["", soup(3)])) ?? null }), (s) => {
    try {
      const out = phase.transitionToVerifierReplan(stateOf(s.state), s.text);
      return [out.phase, out.failedApproaches, out.lastReflection, out.reflectionCount, out.consecutiveErrors];
    } catch (error: any) {
      return ["threw", error.message];
    }
  });
  pure("traceRecord", clean({ assignment: assignmentSpec(), phase: "executing", source: maybe(0.4, () => "supervisor-strategy"), reason: maybe(0.4, () => pick(["", "given"])), chatId: maybe(0.5, () => "c"), taskRunId: maybe(0.5, () => "r") }), (s) =>
    phase.buildExecutionTraceRecord({ ...s, identityKey: "id", assignment: assignmentOf(s.assignment), task, timestampMs: 5 } as any));
  pure("outcomeRecord", clean({ assignment: assignmentSpec(), phase: "reflecting", status: pick(STATUS), source: maybe(0.4, () => "supervisor-strategy"), reason: maybe(0.4, () => pick(["", "given"])), telemetry: maybe(0.5, telemetrySpec), chatId: maybe(0.5, () => "c"), taskRunId: maybe(0.5, () => "r"), awaitsOwner: maybe(0.3, () => chance(0.5)) }), (s) =>
    phase.buildPhaseOutcomeRecord({ ...s, identityKey: "id", assignment: assignmentOf(s.assignment), task, timestampMs: 5 } as any));
  pure("outcomeTelemetry", clean({ state: maybe(0.6, stateSpec), usage: maybe(0.5, () => ({ inputTokens: pick([0, 7]), outputTokens: pick([0, 3]) })), verifierDecision: maybe(0.3, () => pick(["approve", "replan"])), failureReason: maybe(0.5, () => pick(["", "!!!", failureText()])), fingerprint: maybe(0.4, () => pick(["", "w"])) }), (s) =>
    phase.buildPhaseOutcomeTelemetry({ state: s.state && stateOf(s.state), usage: s.usage, verifierDecision: s.verifierDecision, failureReason: s.failureReason, projectWorldFingerprint: s.fingerprint }) ?? null);
  pure("verdictTelemetry", clean({ status: pick(STATUS), telemetry: maybe(0.6, telemetrySpec) }), (s) => phase.buildPhaseOutcomeVerdictTelemetry(s.status, s.telemetry) ?? null);
}

// ─── the supervisor fallback notice ──────────────────────────────────────────
for (let i = 0; i < 60; i++) {
  const spec = clean({ prompt: pick(["Fix it", "Hatayı düzelt lütfen, derleme başarısız", "修复构建错误", "", soup(6)]), error: failureText(), aborted: chance(0.15), report: pick(["ok", "none", "throws"]), system: chance(0.5), send: pick(["ok", "ok", "throws"]) });
  if (i % 3 === 1) spec.failure = pick(["nameless", "silent"]);
  await turn();
  await rec.caseAsync(`fallback ${i}`, "fallback", spec, async () => {
    const s: any = JSON.parse(J(spec));
    const trace: string[] = [];
    const push = (line: string) => { for (const l of logs()) trace.push(`log ${l}`); trace.push(line); };
    logs();
    const failing = (error: Error) => Object.assign(error, s.failure === "nameless" ? { name: "" } : s.failure === "silent" ? { message: "" } : {});
    const send = (kind: string) => async (chat: string, text: string) => {
      push(`${kind} ${chat} ${J(text)}`);
      if (s.send === "throws") throw failing(new Error("channel down"));
    };
    const controller = new AbortController();
    if (s.aborted) controller.abort();
    await announceSupervisorFallback(
      { sendText: send("sendText"), sendMarkdown: send("sendMarkdown"), ...(s.system ? { sendSystemMessage: send("sendSystem") } : {}) } as any,
      { chatId: "chat-1", prompt: s.prompt, signal: controller.signal, ...(s.report === "none" ? {} : { reportUpdate: async (markdown: string) => { push(`report ${J(markdown)}`); if (s.report === "throws") throw failing(new TypeError("no store")); } }) },
      new Error(s.error),
    );
    await turn();
    push("end");
    return trace;
  });
}

// ─── reviewer choices and the assignment stamp ───────────────────────────────
const SEATS = ["openai", "claude", "kimi", "Claude "];
const MODELS = ["m1", "m2"];
const roleSpec = () => clean({ providerName: pick(SEATS), modelId: maybe(0.7, () => pick(MODELS)), reason: soup(2), traceSource: maybe(0.3, () => "tool-turn-affinity"), assignmentVersion: maybe(0.5, () => int(5)), catalogVersion: maybe(0.5, () => "v1") });
for (let i = 0; i < 200; i++) {
  const spec = clean({
    fn: pick(["substituted", "substituted", "clarification", "clarification", "stamp"]), apart: pick(["other-seat", "other-model"]),
    reviewer: roleSpec(), worker: roleSpec(), strategy: chance(0.5),
    picks: maybe(0.85, () => some(1 + int(2), () => ({ seat: pick(["openai", "claude", "kimi"]), model: pick(MODELS), why: "w" }))),
    canBuild: chance(0.9), info: maybe(0.7, () => clean({ providerName: pick(SEATS), model: maybe(0.6, () => pick(MODELS)) })), available: some(int(3), () => clean({ name: pick(SEATS), defaultModel: maybe(0.7, () => pick(MODELS)) })),
    stamp: maybe(0.7, () => ({ pick: { seat: "kimi", model: "m2" }, baseline: { seat: "openai", model: "m1" } })),
  });
  await turn();
  await rec.caseAsync(`review ${i}`, "review", spec, async () => {
    const s: any = JSON.parse(J(spec));
    const trace: string[] = [];
    const push = (line: string) => { for (const l of logs()) trace.push(`log ${l}`); trace.push(line); };
    logs();
    const stub = (name: string): any => ({ name });
    const ctx: any = {
      providerManager: {
        getProvider: () => (push("getProvider"), stub("current")),
        getActiveInfo: () => (push("getActiveInfo"), s.info),
        listAvailable: () => (push("listAvailable"), s.available),
        ...(s.canBuild ? { buildPickedProvider: (p: any, b: any, order: string[]) => (push(`build ${p.seat} ${p.model} from ${b.seat} ${b.model} ${J(order)}`), stub(`built:${p.seat}:${p.model}`)) } : {}),
      },
    };
    const out = (a: any) => [a.role, a.providerName, a.modelId ?? null, a.provider.name, a.reason, a.traceSource ?? null, a.assignmentVersion ?? null, a.catalogVersion ?? null, a.substitution ? [a.substitution.pick.seat, a.substitution.pick.model] : null];
    const assignment = (role: string, a: any): any => ({ role, ...a, provider: stub(`${role}-provider`) });
    const strategy: any = { task, planner: assignment("planner", s.worker), executor: assignment("executor", s.worker), reviewer: assignment("reviewer", s.reviewer), synthesizer: assignment("synthesizer", s.reviewer), usesMultipleProviders: true };
    let asked = 0;
    // The chooser offers its picks in turn and keeps only one the asking place allows.
    const remove = s.picks
      ? installModelSelector(new ModelSelector(
          { choose: (r: any) => { const p = s.picks[asked++ % s.picks.length]; const allowed = r.allows ? r.allows({ seat: p.seat, model: p.model }) : true; push(`choose ${r.kind} ${r.role} ${r.baseline.seat} ${r.baseline.model} ${allowed}`); return allowed ? { ...p, newcomer: false, accountListedModel: false } : undefined; }, trial: () => undefined, standing: () => ({ label: "good", n: 3, price: "unknown" }), stands: () => true } as any,
          (d: any) => push(`decision ${J([d.provider, d.model ?? null, d.reason])}`),
          () => 1_800_000_000_000,
        ))
      : () => {};
    let result: unknown;
    try {
      if (s.fn === "substituted") result = out(substitutedReviewer(ctx, assignment("reviewer", s.reviewer), assignment("executor", s.worker), "id-1", s.apart));
      else if (s.fn === "clarification") result = out(clarificationReviewAssignment(ctx, "id-1", s.strategy ? strategy : undefined));
      else {
        const stamped: any = withAssignment(strategy, s.stamp);
        result = [out(stamped.planner), out(stamped.executor), out(stamped.reviewer), out(stamped.synthesizer), stamped.usesMultipleProviders];
      }
    } catch (error: any) {
      result = ["threw", error.message];
    } finally {
      remove();
    }
    push("end");
    return { trace, result };
  });
}
rec.write();
