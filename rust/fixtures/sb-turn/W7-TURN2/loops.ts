// The three async steps both loops share: running and tracking a turn's calls, the memory
// refresh and the consensus review. Every collaborator call is stamped with its microtask turn.
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { atCut, chance, clean, int, maybe, pick, seed, some } from "../W7-TURN1/common.js";
import { logs } from "../W7-TURN1/logs.js";
import { createLogger } from "../../../../src/utils/logger.js";
import { createInitialState } from "../../../../src/agents/agent-state.js";
import { ConfidenceEstimator } from "../../../../src/agent-core/routing/confidence-estimator.js";
import { TaskClassifier } from "../../../../src/agent-core/routing/task-classifier.js";
import * as s from "../../../../src/agents/orchestrator-loop-shared.js";

pin({ now: 1_800_000_000_000, seed });
createLogger("debug", join(tmpdir(), "turn2-loops.log"));
const rec = recorder("W7-TURN2-loops");
const J = (v: any) => JSON.stringify(v) ?? "undefined";

type Push = (line: string) => void;
type Thrown = (who: string) => void;

async function traced(x: any, body: (push: Push, thrown: Thrown) => Promise<string>, after: () => string[] = () => []): Promise<string[]> {
  const trace: string[] = [];
  let ticks = 0;
  let running = true;
  const spin = () => { if (running && ticks < 400) { ticks++; queueMicrotask(spin); } };
  const push: Push = (line) => { trace.push(`${ticks} ${line}`); };
  const thrown: Thrown = (who) => { if (x.fail === who) throw new Error(`${who} broke`); };
  await new Promise((resolve) => setImmediate(resolve));
  logs();
  queueMicrotask(spin);
  try {
    push(`result ${await body(push, thrown)}`);
  } catch (error: any) {
    push(`threw ${error.message}`);
  }
  running = false;
  // The tracker's own lines belong to another unit.
  return [...trace, ...after(), ...logs().filter((l: string) => /Memory re-retrieval|Consensus/.test(l)).map((l: string) => `log ${l}`)];
}

function execute(x: any): Promise<string[]> {
  const session = { messages: [] as any[] };
  const quiet = () => {};
  return traced(x, async (push, thrown) => {
    const out = await s.executeAndTrackTools({
      chatId: "chat-1", responseText: x.text, toolCalls: x.calls, session,
      split: x.split && { asMade: x.split.asMade, runnable: x.calls, refusals: new Map(x.split.refusals.map((r: any) => [r.toolCallId, r])) } as any,
      executeToolCalls: async (chatId, calls) => { push(`execute ${J([chatId, calls, session.messages.length])}`); thrown("execute"); return x.results; },
      executeOptions: {},
      trackingParams: {
        taskPlanner: { trackToolCall: quiet, recordError: quiet },
        selfVerification: { track: () => { thrown("track"); } , ingestWorkerResult: quiet },
        stradaConformance: { trackToolCall: quiet },
        errorRecovery: { analyze: () => null },
        executionJournal: { recordToolBatch: quiet },
        agentPhase: "executing", providerName: "p", emitToolResult: quiet,
      } as any,
    });
    return J(out.toolResults.map((r) => [r.toolCallId, r.content, r.isError]));
  }, () => [`session ${J(session.messages)}`]);
}

const text = (t: any): string | undefined => t && t.text.repeat(t.times) + t.tail;
const shown = (t: string | undefined) => t === undefined ? null : [t.length, t.slice(0, 80), t.slice(5950, 6060), t.slice(-60)];

function refresh(x: any): Promise<string[]> {
  const refresher: any = {
    shouldRefresh: async (...args: any[]) => { push2(`shouldRefresh ${J(args)}`); throw2("should"); return { should: x.should, reason: x.reason, cosineDistance: x.distance }; },
    refresh: async (...args: any[]) => {
      push2(`refresh ${J(args)}`);
      throw2("refresh");
      return { triggered: x.triggered, reason: x.reason, newMemoryContext: text(x.memory), newRagContext: text(x.rag), newInsights: x.insights, newInstinctIds: x.ids, durationMs: 1 };
    },
  };
  let push2: Push = () => {};
  let throw2: Thrown = () => {};
  return traced(x, async (push, thrown) => {
    push2 = push;
    throw2 = thrown;
    const out = await s.refreshMemoryIfNeeded({
      memoryRefresher: x.absent ? null : refresher, iteration: x.iteration, queryContext: x.query, chatId: "chat-1",
      agentState: { ...createInitialState("t"), learnedInsights: x.known },
      onNewInstinctIds: x.told ? (ids) => { push(`told ${J(ids)}`); thrown("told"); } : undefined,
    });
    return J([out.agentState.learnedInsights, shown(out.recalled), "recalled" in out]);
  });
}

function consensus(x: any): Promise<string[]> {
  return traced(x, async (push, thrown) => {
    const seat = (role: string) => ({ role, providerName: `p-${role}`, modelId: `m-${role}`, provider: { name: `n-${role}` }, reason: `r-${role}` });
    const manager = {
      mode: x.mode,
      shouldConsult: (confidence: number, task: any, count: number) => { push(`consult ${J([Math.round(confidence * 1e6), task, count])}`); return x.strategy; },
      verify: async (p: any) => { push(`verify ${J([p.originalOutput, p.originalProvider, p.task, p.reviewProvider.name, p.prompt])}`); return x.verdict; },
    };
    const out = await s.runConsensusIfAvailable({
      consensusManager: x.noManager ? undefined : manager,
      confidenceEstimator: x.noEstimator ? undefined : new ConfidenceEstimator(),
      providerManager: { listAvailable: () => { push("list"); thrown("list"); return Array.from({ length: x.providers }); } },
      taskClassifier: new TaskClassifier(),
      prompt: x.prompt, responseText: x.response, toolCalls: x.calls,
      currentAssignment: seat("executor"), currentProviderCapabilities: undefined,
      agentState: { ...createInitialState("t"), consecutiveErrors: x.errors },
      executionStrategy: { reviewer: seat("reviewer") }, identityKey: "user-1", chatId: "chat-1", logLabel: x.label,
      onUsage: x.booked ? (u: any) => push(`usage ${J(u)}`) : undefined,
      resolveConsensusReviewAssignment: (reviewer: any, current: any, key: string) => { push(`resolve ${J([reviewer.role, current.role, key])}`); thrown("resolve"); return x.unseated ? null : reviewer; },
      recordExecutionTrace: (p: any) => push(`trace ${J([p.assignment.role, p.phase, p.task, p.reason])}`),
      recordPhaseOutcome: (p: any) => push(`outcome ${J([p.assignment.role, p.phase, p.status, p.reason])}`),
    } as any);
    return J(out && [out.agreed, out.reasoning ?? null]);
  });
}

const CALLS = ["file_read", "file_write", "file_delete", "shell_exec", "git_push", "ask_user"];
const call = () => clean({ id: `tc-${int(5)}`, name: pick(CALLS), input: pick([{}, { path: "a.cs" }, { command: "rm -rf build" }]), providerMetadata: maybe(0.2, () => ({ sig: "x" })) });
const result = (id: string) => clean({ toolCallId: id, content: pick(["ok", "", "Error: no file", "\ud83d cut"]), isError: maybe(0.7, () => chance(0.4)) });

for (let i = 0; i < 160; i++) {
  const calls = some(int(4), call);
  const refused = some(int(3), call);
  const x = clean({
    text: pick(["", "Reading.", "😀"]), calls, results: calls.filter(() => chance(0.85)).map((c: any) => result(c.id)),
    split: maybe(0.5, () => ({ asMade: [...refused, ...calls], refusals: refused.map((c: any) => ({ toolCallId: c.id, content: `refused ${c.name}`, isError: true })) })),
    fail: maybe(0.5, () => pick(["execute", "track"])),
  });
  await rec.caseAsync(`execute ${i}`, "execute", x, () => execute(JSON.parse(JSON.stringify(x))));
}
// Around the bound, with a pair at each cut.
const block = () => maybe(0.8, () => pick([
  { text: "", times: 0, tail: "" }, { text: "  ", times: 2, tail: "\n" }, { text: "memory ", times: 3, tail: "end" }, { text: "😀", times: 3000 + int(6000), tail: pick(["", "a"]) },
  { text: "a", times: 11_900 + int(80), tail: "" }, { text: "a😀", times: 4_100, tail: "" },
]));
for (let i = 0; i < 160; i++) {
  const insights = (n: number) => some(int(n), () => `insight ${int(30)}`);
  const x = clean({
    absent: maybe(0.05, () => true), iteration: int(9), query: pick(["", "the spawner", atCut(20, "x")]), should: chance(0.9), triggered: chance(0.9),
    reason: pick(["periodic", "topic_shift"]), distance: maybe(0.4, () => 0.5), memory: block(), rag: block(),
    insights: maybe(0.7, () => insights(20)), known: insights(25), ids: maybe(0.6, () => pick([[], ["i1"], ["i1", "i2"]])), told: maybe(0.6, () => true),
    fail: maybe(0.25, () => pick(["should", "refresh", "told"])),
  });
  await rec.caseAsync(`refresh ${i}`, "refresh", x, () => refresh(JSON.parse(JSON.stringify(x))));
}
for (let i = 0; i < 160; i++) {
  const x = clean({
    noManager: maybe(0.05, () => true), noEstimator: maybe(0.05, () => true), mode: pick(["auto", "always", "always", "critical-only", "critical-only"]), strategy: pick(["skip", "review", "review", "re-execute"]),
    verdict: { agreed: chance(0.5), strategy: pick(["review", "re-execute"]), originalProvider: "p", usages: maybe(0.5, () => [clean({ provider: maybe(0.6, () => pick(["n-reviewer", "p-other"])), model: maybe(0.5, () => "m-x"), inputTokens: 5, outputTokens: 2, cacheReadInputTokens: maybe(0.3, () => 1) })]), reasoning: maybe(0.8, () => pick(["", "  ", " The write is unsafe. ", atCut(200, " tail")])), unanswered: maybe(0.2, () => ({ error: "seat down" })) },
    prompt: pick(["delete every save file", "fix the build", "", "hello there", "\ud83d"]), response: pick(["", "Done.", "x".repeat(4000)]), calls: maybe(0.5, () => some(1 + int(3), call)) ?? [],
    providers: pick([0, 1, 2, 3, 3, 3]), errors: int(4), booked: maybe(0.8, () => true), label: maybe(0.5, () => pick(["", "background"])), unseated: maybe(0.1, () => true), fail: maybe(0.15, () => pick(["list", "resolve"])),
  });
  await rec.caseAsync(`consensus ${i}`, "consensus", x, () => consensus(JSON.parse(JSON.stringify(x))));
}
rec.write();
