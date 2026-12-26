// Stateful flows with collaborators that record every call: tool result tracking, consensus
// verification and the loop transitions (on a real agent state and execution journal).
//
//   node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/flows.ts \
//     rust/fixtures/sb-turn/W7-TURN1/flows.json
//
// `SB_SEED` draws other inputs.
import { join } from "node:path";
import { tmpdir } from "node:os";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { atCut, chance, clean, int, maybe, pick, seed, some, soup } from "./common.js";
import { logs } from "./logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { createInitialState, AgentPhase } from "../../../../src/agents/agent-state.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";
import { ErrorRecoveryEngine } from "../../../../src/agents/autonomy/error-recovery.js";
import { trackAndRecordToolResults } from "../../../../src/agents/orchestrator-tool-execution.js";
import { runConsensusVerification } from "../../../../src/agents/orchestrator-consensus.js";
import * as loop from "../../../../src/agents/orchestrator-loop-utils.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "turn1-flows.log"));
const rec = recorder("W7-TURN1-flows");
const J = (v: any) => JSON.stringify(v) ?? "undefined";
// The logger's stream holds lines back past its buffer until the loop turns.
const turn = () => new Promise((resolve) => setImmediate(resolve));

// ─── tool result tracking ────────────────────────────────────────────────────
const TOOL_NAMES = ["file_read", "file_write", "file_edit", "shell_exec", "dotnet_build", "dotnet_test", "unity_scene_build", "delegate_analysis", "batch_execute", "grep_search", ""];
const FAILURES = [
  "Scene NOT assembled.\nProblems:\n  - missing prefab 😀\n  - another", "Assets/A.cs(12,5): error CS0103: The name 'x' does not exist", "error: ENOENT: no such file or directory, open 'a.txt'",
  "Command failed with exit code 1\n[stderr]\nnpm ERR! missing script", "Error: connect ECONNREFUSED 127.0.0.1:9", "Test failed: expected 3 received 4", "",
];
const content = () => chance(0.4) ? pick(FAILURES) : chance(0.08) ? atCut(pick([200, 8192]), "e".repeat(int(40))) + (chance(0.2) ? "x".repeat(8300) : "") : soup(14);
const toolInput = () => Object.fromEntries(some(int(3), () => [pick(["path", "command", "query", "name", "content"]), chance(0.8) ? pick(["a.cs", "dotnet build", "Assets/B.cs", soup(3), ""]) : pick([3, null, true])]));
const worker = () => clean({
  status: pick(["completed", "completed", "failed", "blocked"]), finalSummary: soup(4), visibleResponse: soup(4), provider: "p", model: maybe(0.5, () => "m"), catalogVersion: "c", assignmentVersion: int(5),
  workspaceId: maybe(0.3, () => "w"), touchedFiles: some(int(3), () => pick(["a.cs", "b.txt"])), toolTrace: [], verificationResults: some(int(2), () => ({ name: "build", status: pick(["clean", "issues"]), summary: soup(2) })),
  reviewFindings: some(int(2), () => ({ source: "code-review", severity: pick(["info", "warning", "error"]), message: soup(2) })), artifacts: [], reason: maybe(0.3, () => soup(2)),
});
const workerSeen = (w: any) => J([w.status, w.finalSummary, w.visibleResponse, w.model ?? null, w.touchedFiles, w.verificationResults.map((v: any) => v.status), w.reviewFindings.map((f: any) => f.severity)]);

for (let i = 0; i < 120; i++) {
  const calls = some(int(5), (k) => ({ id: `c${k}`, name: pick(TOOL_NAMES), input: toolInput() }));
  const results = calls.map((c) => clean({
    toolCallId: c.id, content: content(), isError: maybe(0.8, () => chance(0.5)),
    metadata: maybe(0.45, () => clean({ workerResult: maybe(0.5, worker), archivedFailure: maybe(0.4, () => pick(["/x/failure.log", "", 7])), filesAffected: maybe(0.2, () => ["a.cs"]) })),
  }));
  if (chance(0.06)) results.pop();
  const spec = clean({
    calls, results, collector: chance(0.5), workspaceId: maybe(0.3, () => "lease-1"), phase: pick([AgentPhase.EXECUTING, AgentPhase.REFLECTING, AgentPhase.PLANNING]),
    provider: "prov", modelId: maybe(0.5, () => "model-1"), fail: maybe(0.15, () => ({ who: pick(["verify", "conform", "recover"]), at: int(3) })),
  });
  await turn();
  await rec.caseAsync(`track ${i}`, "track", spec, async () => {
    const s: any = JSON.parse(J(spec));
    const trace: string[] = [];
    const push = (line: string) => { for (const l of logs()) trace.push(`log ${l}`); trace.push(line); };
    logs();
    const count: Record<string, number> = {};
    const maybeFail = (who: string) => {
      const at = (count[who] = (count[who] ?? -1) + 1);
      if (s.fail?.who === who && s.fail.at === at) throw new Error(`${who} broke`);
    };
    const engine = new ErrorRecoveryEngine();
    const toolResults = s.results;
    const collector = s.collector ? { childWorkerResults: [] as any[], toolTrace: [] as any[] } : undefined;
    let thrown: string | null = null;
    try {
      trackAndRecordToolResults({
        chatId: "chat-1", toolCalls: s.calls, toolResults,
        taskPlanner: {
          trackToolCall: (name: string, isError: boolean, input: any, output: any, metadata: any) => push(`plan ${name} ${isError} ${J(input)} ${J(output)} ${J(metadata)}`),
          recordError: (summary: string) => push(`planError ${J(summary)}`),
        } as any,
        selfVerification: {
          track: (name: string, input: any, result: any) => { push(`verify ${name} ${J(input)} ${J(result.content)} ${result.isError ?? null}`); maybeFail("verify"); },
          ingestWorkerResult: (w: any) => push(`ingest ${workerSeen(w)}`),
        } as any,
        stradaConformance: { trackToolCall: (name: string, input: any, isError: boolean, c: string, metadata: any) => { push(`conform ${name} ${J(input)} ${isError} ${J(c)} ${J(metadata)}`); maybeFail("conform"); } } as any,
        errorRecovery: { analyze: (name: string, tr: any) => { push(`analyze ${name} ${J(tr.content)}`); maybeFail("recover"); return engine.analyze(name, tr); } } as any,
        executionJournal: { recordToolBatch: (b: any) => push(`journal ${b.phase} ${J(b.toolCalls.map((c: any) => c.name))} ${J(b.toolResults.map((r: any) => r.content))} ${b.providerName} ${b.modelId ?? "-"}`) } as any,
        agentPhase: s.phase, providerName: s.provider, modelId: s.modelId,
        emitToolResult: (chatId: string, tc: any, tr: any, sig: any) => push(`emit ${chatId} ${tc.name} ${J(tr.content)} ${sig ? J([sig.category, sig.code ?? null, sig.file ?? null, sig.line ?? null]) : "-"}`),
        workerCollector: collector, workspaceId: s.workspaceId,
      });
    } catch (error: any) {
      thrown = `${error.name}: ${error.message}`;
    }
    await turn();
    push("end");
    return {
      trace, thrown,
      results: toolResults.map((r: any) => r.content),
      collector: collector ? { children: collector.childWorkerResults.map(workerSeen), trace: collector.toolTrace.map((t) => [t.toolName, t.success, t.summary, t.workspaceId ?? null, t.args ?? null]) } : null,
    };
  });
}

// ─── consensus verification ──────────────────────────────────────────────────
for (let i = 0; i < 140; i++) {
  const spec = clean({
    strategy: pick(["skip", "review", "review", "re-execute"]), count: pick([0, 1, 2, 2, 3]), confidence: pick([0, 0.5, 1]),
    assignment: chance(0.1) ? undefined : clean({ providerName: "rev", name: pick(["rev", "rev-wire"]), modelId: maybe(0.5, () => "rev-model"), reason: soup(4) }),
    chatId: maybe(0.7, () => pick(["chat-1", ""])), logLabel: maybe(0.5, () => pick(["bg", ""])), onUsage: chance(0.8),
    result: clean({
      agreed: chance(0.5), strategy: pick(["review", "re-execute"]),
      reasoning: maybe(0.7, () => pick([soup(6), "", "  \n ", " padded\u00a0", atCut(200, "z".repeat(30))])),
      usages: maybe(0.6, () => some(int(3), () => clean({ provider: maybe(0.6, () => pick(["rev", "rev-wire", "other"])), model: maybe(0.5, () => pick(["x", ""])), inputTokens: int(100), outputTokens: int(100), cacheCreationInputTokens: maybe(0.3, () => int(9)), cacheReadInputTokens: maybe(0.3, () => int(9)) }))),
      unanswered: maybe(0.2, () => ({ error: chance(0.5) ? soup(8) : atCut(465, "timeout ".repeat(20)) })),
    }),
  });
  await turn();
  await rec.caseAsync(`consensus ${i}`, "consensus", spec, async () => {
    const s: any = JSON.parse(J(spec));
    const trace: string[] = [];
    const push = (line: string) => { for (const l of logs()) trace.push(`log ${l}`); trace.push(line); };
    logs();
    const assignment = s.assignment && { role: "reviewer", providerName: s.assignment.providerName, modelId: s.assignment.modelId, provider: { name: s.assignment.name }, reason: s.assignment.reason };
    const task = { type: "code-generation", complexity: "moderate", criticality: "high" };
    const verdict = await runConsensusVerification({
      consensusManager: {
        shouldConsult: (confidence: number, t: any, n: number) => { push(`shouldConsult ${confidence} ${t.type} ${n}`); return s.strategy; },
        verify: async (p: any) => { push(`verify ${p.originalProvider} ${p.confidence} ${p.reviewProvider.name} ${J(p.prompt)} ${J(p.originalOutput)}`); return { originalProvider: p.originalProvider, ...s.result }; },
      } as any,
      availableProviderCount: s.count, taskClass: task as any, confidence: s.confidence,
      originalOutput: { text: "answer" }, originalProviderName: "orig", prompt: "the prompt", reviewAssignment: assignment as any,
      chatId: s.chatId, identityKey: "id-1", logLabel: s.logLabel,
      ...(s.onUsage ? { onUsage: (u: any) => push(`usage ${J([u.provider, u.model ?? null, u.inputTokens, u.outputTokens, u.cacheCreationInputTokens ?? null, u.cacheReadInputTokens ?? null])}`) } : {}),
      recordExecutionTrace: (p: any) => push(`trace ${p.chatId ?? "-"} ${p.identityKey} ${p.assignment.providerName} ${p.phase} ${p.source} ${J(p.reason)}`),
      recordPhaseOutcome: (p: any) => push(`outcome ${p.chatId ?? "-"} ${p.identityKey} ${p.assignment.providerName} ${p.phase} ${p.source} ${p.status} ${J(p.reason)}`),
    });
    push("end");
    return { trace, verdict: verdict ? { agreed: verdict.agreed, reasoning: verdict.reasoning ?? null } : null };
  });
}

// ─── loop transitions ────────────────────────────────────────────────────────
const stateOut = (s: any) => ({
  phase: s.phase, iteration: s.iteration, plan: s.plan ?? null,
  stepResults: s.stepResults.map((r: any) => [r.toolName, r.success, r.summary, r.errorCategory ?? null, r.inputSignature ?? null, r.targetPath ?? null, r.command ?? null]),
  consequentialStepCount: s.consequentialStepCount ?? null, failedApproaches: s.failedApproaches, reflectionCount: s.reflectionCount,
  lastReflection: s.lastReflection ?? null, consecutiveErrors: s.consecutiveErrors, reflectionOverrideCount: s.reflectionOverrideCount,
});
const reply = () => pick([undefined, "", soup(8), "1. Read the file\n2. Edit it\n\n**CONTINUE**", "It is fine. **DONE**", "**REPLAN**: the approach fails", "DONE_WITH_SUGGESTIONS", "done", soup(30), atCut(200, "w".repeat(120))]);
const calls = () => some(int(5), (k) => ({ id: `t${k}`, name: pick(TOOL_NAMES), input: toolInput() }));
const loopStep = (): any => {
  const op = pick(["record", "record", "record", "preamble", "preamble", "plan", "continuation", "replan", "verifierReplan", "prompt", "blocks"]);
  if (op === "record") {
    const c = calls();
    return { op, calls: c, results: c.map((x) => clean({ toolCallId: x.id, content: content(), isError: maybe(0.8, () => chance(0.4)) })), interval: pick([1, 2, 3, 5]) };
  }
  if (op === "plan" || op === "replan") return clean({ op, text: reply(), auto: maybe(0.3, () => chance(0.5)) });
  if (op === "preamble") return clean({ op, text: reply(), label: maybe(0.5, () => pick(["bg", ""])) });
  if (op === "continuation") return clean({ op, text: reply(), skip: maybe(0.3, () => true) });
  if (op === "verifierReplan") return clean({ op, text: reply(), reason: soup(6) });
  if (op === "prompt") return { op, goals: chance(0.5) };
  return clean({ op, context: pick([null, "", "state: ok"]), results: some(int(3), (k) => clean({ toolCallId: `t${k}`, content: soup(4), isError: maybe(0.5, () => chance(0.5)) })), health: maybe(0.3, () => soup(4)), notes: maybe(0.3, () => some(int(3), () => soup(3))) });
};
for (let i = 0; i < 60; i++) {
  const spec = { task: pick(["Fix the build", "Add a health bar 😀", "", soup(10)]), first: pick([AgentPhase.PLANNING, AgentPhase.EXECUTING, AgentPhase.EXECUTING, AgentPhase.REFLECTING, AgentPhase.REPLANNING, AgentPhase.COMPLETE]), steps: some(3 + int(10), loopStep) };
  await rec.caseAsync(`loop ${i}`, "loop", JSON.parse(J(spec)), async () => {
    const s: any = JSON.parse(J(spec));
    let state: any = { ...createInitialState(s.task), phase: s.first };
    const journal = new ExecutionJournal(s.task);
    const out: any[] = [];
    logs();
    for (const step of s.steps) {
      const params = { agentState: state, executionJournal: journal, responseText: step.text, providerName: "prov", modelId: "model-1" };
      const row: any = {};
      try {
        if (step.op === "record") {
          const r = loop.recordStepResultsAndCheckReflection({ agentState: state, toolCalls: step.calls, toolResults: step.results, reflectInterval: step.interval });
          state = r.agentState;
          row.shouldReflect = r.shouldReflect;
        } else if (step.op === "plan") state = loop.handlePlanPhaseTransition({ ...params, autoTransition: step.auto });
        else if (step.op === "replan") state = loop.handleReplanDecision({ ...params, autoTransition: step.auto });
        else if (step.op === "preamble") {
          const r = await loop.processReflectionPreamble({ ...params, logLabel: step.label });
          row.decision = r.decision;
          row.wasOverride = r.wasOverride;
        } else if (step.op === "continuation") state = loop.applyReflectionContinuation(state, step.text, { skipLastReflection: step.skip });
        else if (step.op === "verifierReplan") {
          state = loop.handleVerifierReplan({ ...params, reason: step.reason, onBeforeTransition: (a: any) => { row.before = a.phase; } });
        } else if (step.op === "prompt") row.prompt = loop.buildPhasePromptSection(state, journal, { enableGoalDetection: step.goals });
        else row.blocks = loop.buildToolResultContentBlocks(step.context, state, step.results, { providerHealthContext: step.health, notes: step.notes }).map((b: any) => (b.type === "text" ? ["text", b.text] : ["tool_result", b.tool_use_id, b.content, b.is_error ?? null]));
      } catch (error: any) {
        row.thrown = error.message;
      }
      await turn();
      row.state = stateOut(state);
      row.journal = journal.buildPromptSection(state.phase);
      row.logs = logs();
      out.push(row);
    }
    return out;
  });
}
rec.write();
