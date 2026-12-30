// The class wired to the real engine: what the usage, trace and outcome records reach, and the
// background epoch rollover.
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import Database from "better-sqlite3";
import { pin, recorder } from "../../../crates/sb-replay/node/recorder.mjs";
import { AgentPhase, createInitialState } from "../../../../src/agents/agent-state.js";
import { ControlLoopTracker } from "../../../../src/agents/autonomy/control-loop-tracker.js";
import { ExecutionJournal } from "../../../../src/agents/autonomy/execution-journal.js";
import { TaskPlanner } from "../../../../src/agents/autonomy/task-planner.js";
import { ProviderRouter } from "../../../../src/agent-core/routing/provider-router.js";
import { MetricsCollector } from "../../../../src/dashboard/metrics.js";
import { TaskExecutionStore } from "../../../../src/memory/unified/task-execution-store.js";
import { RateLimiter } from "../../../../src/security/rate-limiter.js";
import { build, capabilities, logs, providers } from "./common.js";

pin({ now: 1_800_000_000_000, seed: 8 });
const rec = recorder("W8-AG1-engine");

const usage = { inputTokens: 120, outputTokens: 45, totalTokens: 165, cacheReadInputTokens: 20 };

function world(input: any = {}) {
  const provider = {
    name: "mock",
    capabilities: capabilities(),
    chat: async () => {
      if (input.throws) throw new Error("synthesis down");
      return {
        text: input.reply ?? "All three towers stand.",
        toolCalls: [],
        stopReason: "end_turn",
        usage,
        ...(input.servedBy ? { servedBy: input.servedBy } : {}),
      };
    },
  };
  const manager = providers(provider);
  const router = input.noRouter ? undefined : new ProviderRouter(manager as never, "balanced");
  const metrics = new MetricsCollector();
  const rateLimiter = new RateLimiter({});
  const db = new Database(join(mkdtempSync(join(tmpdir(), "ag1-")), "tasks.db"));
  const store = new TaskExecutionStore(db);
  const o = build({
    providerManager: manager,
    ...(router ? { providerRouter: router } : {}),
    metrics,
    rateLimiter,
    streamingEnabled: false,
    taskExecutionStore: store,
  });
  const records = () => {
    const snapshot = metrics.getSnapshot();
    return {
      traces: router ? router.getRecentExecutionTraces(50) : [],
      outcomes: router ? router.getRecentPhaseOutcomes(50) : [],
      tokens: snapshot.totalTokens,
      tokensToday: rateLimiter.getSnapshot().tokensToday,
    };
  };
  return { o, provider, store, records };
}

const strategyOf = (o: any, provider: unknown, pinned = false) => ({
  ...o.buildFixedSupervisorExecutionStrategy("build a tower", "id-1", "mock", "m-1", provider),
  usesMultipleProviders: !pinned,
});

const SYNTHESES: Array<[string, any]> = [
  ["billed", {}],
  ["served by another", { servedBy: { provider: "backup", model: "m-9" } }],
  ["inside a run", { run: "run-7" }],
  ["nothing safe to show", { reply: "DONE" }],
  ["the provider fails", { throws: true }],
  ["one provider", { pinned: true }],
  ["no router", { noRouter: true }],
];

for (const [name, input] of SYNTHESES) {
  await rec.caseAsync(`synthesis ${name}`, "synthesis", input, async () => {
    const { o, provider, records } = world(input);
    const strategy = strategyOf(o, provider, input.pinned);
    const used: unknown[] = [];
    const call = () =>
      o.synthesizeUserFacingResponse({
        chatId: "chat-1",
        identityKey: "id-1",
        prompt: "build a tower",
        draft: "Three towers were built. DONE",
        agentState: createInitialState("build a tower"),
        strategy,
        systemPrompt: "base",
        usageHandler: (e: unknown) => used.push(e),
      });
    const result = input.run
      ? await o.withTaskExecutionContext({ chatId: "chat-1", userId: "u-1", taskRunId: input.run }, call)
      : await call();
    return { result, used, ...records() };
  });
}

// Each of the three records, called as the second half calls them.
rec.case("records", "records", {}, () => {
  const { o, provider, records } = world();
  const strategy = strategyOf(o, provider);
  const used: unknown[] = [];
  o.recordProviderUsage("mock", usage, (e: unknown) => used.push(e), "m-1");
  o.recordProviderUsage("mock", undefined, (e: unknown) => used.push(e), undefined);
  o.recordExecutionTrace({ chatId: "chat-1", identityKey: "id-1", assignment: strategy.planner, phase: "planning", task: strategy.task, reason: "why" });
  o.recordPhaseOutcome({ chatId: "chat-1", identityKey: "id-1", assignment: strategy.reviewer, phase: "completion-review", status: "approved", task: strategy.task, taskRunId: "given" });
  return { used, ...records() };
});

for (const continued of [true, false]) {
  for (const strategy of [true, false]) {
    for (const tracker of ["absent", "read", "mutated"]) {
      const input = { continued, strategy, tracker };
      rec.case(`rollover ${continued ? "continued" : "stopped"} ${strategy ? "strategy" : "bare"} ${tracker}`, "rollover", input, () => {
        const { o, provider, store, records } = world();
        const planner = new TaskPlanner();
        for (let i = 0; i < 200; i++) planner.trackToolCall("file_read", false, {}, "ok");
        const loop = tracker === "absent" ? undefined : new ControlLoopTracker();
        if (tracker === "read") for (let i = 0; i < 3; i++) loop!.markToolExecution("file_read", `f${i}`, `r${i}`);
        if (tracker === "mutated") loop!.markToolExecution("file_write", "f", "r");
        const runCtx = {
          chatId: "chat-1",
          identityKey: "id-1",
          executionStrategy: strategy ? strategyOf(o, provider) : undefined,
          executionJournal: new ExecutionJournal("build a tower"),
          taskPlanner: planner,
          controlLoopTracker: loop,
          projectWorldFingerprint: "fp-1",
        };
        const agentState = { ...createInitialState("build a tower"), iteration: 7, phase: AgentPhase.EXECUTING };
        const before = planner.getStateInjection();
        logs();
        o.portOnEpochRollover(continued, 3, agentState, runCtx);
        return {
          ...records(),
          persisted: store.getMemory("id-1") !== null,
          before,
          after: planner.getStateInjection(),
          mutated: loop?.hadMutationsSinceLastReset() ?? null,
          readOnly: loop?.getConsecutiveReadOnlyToolCalls() ?? null,
          logs: logs().filter((l) => l.startsWith("warn")),
        };
      });
    }
  }
}

rec.write();
