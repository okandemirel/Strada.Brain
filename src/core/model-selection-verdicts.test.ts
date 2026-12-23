/**
 * The verdict path as production builds it: the roster from `startModelSelection`,
 * the real router, and the engine's `recordPhaseOutcome`.
 */

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { reviewShellCommandWithProvider, type ReviewDeps } from "../agent-core/engine/review.js";
import {
  recordExecutionTrace,
  recordPhaseOutcome,
  type AccountingDeps,
  type RecordExecutionTraceParams,
  type RecordPhaseOutcomeParams,
} from "../agent-core/engine/accounting.js";
import { ProviderRouter } from "../agent-core/routing/provider-router.js";
import { DynamicBehavioralProfileStore } from "../agents/providers/dynamic-behavioral-profiles.js";
import { FallbackChainProvider } from "../agents/providers/fallback-chain.js";
import type { IAIProvider } from "../agents/providers/provider.interface.js";
import { probeSeats } from "../agents/providers/selection/probe-seats.js";
import { readRosterView } from "../agents/providers/selection/roster-view.js";
import { supervisorNodeRunId } from "../supervisor/node-scope.js";
import type { NodeResult, SupervisorContext } from "../supervisor/supervisor-types.js";
import { createSupervisorNodeVerifier } from "../supervisor/supervisor-verification.js";
import { createLogger, getLogger } from "../utils/logger.js";
import { startModelSelection, type ModelSelectionParams } from "./model-selection-boot.js";

const dir = mkdtempSync(join(tmpdir(), "model-selection-verdicts-"));
let selection: ReturnType<typeof startModelSelection>;

beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
  selection = startModelSelection({
    config: {
      modelSelection: { mode: "off", pins: [], exclude: [], probesPerDay: 0 },
      modelIntelligence: { dbPath: join(dir, "model-intelligence.db") },
    },
    served: {
      catalog: { getProviderModels: () => [] },
      seats: probeSeats(
        { listAvailable: () => [{ name: "claude", label: "Anthropic Claude", defaultModel: "large-1" }], allowsProvider: () => true },
        {},
        {},
      ),
    },
    logger: getLogger(),
  } as unknown as ModelSelectionParams);
});
afterAll(() => {
  selection?.stop();
  rmSync(dir, { recursive: true, force: true });
});

function router() {
  const profiles = new DynamicBehavioralProfileStore();
  const real = new ProviderRouter({ listAvailable: () => [] }, "balanced", { dynamicProfiles: profiles });
  return { real, profiles };
}

const countsOf = (model: string) => readRosterView()!.records!.find((record) => record.model === model)?.pooled.n ?? 0;

describe("verdicts from the engine to the roster", () => {
  it("a recorded phase outcome shows on the roster view under its exact seat and model", () => {
    const deps = { providerRouter: router().real, resolveTaskRunId: () => "run-1" } as unknown as AccountingDeps;

    recordPhaseOutcome(deps, {
      identityKey: "owner",
      assignment: { providerName: "claude", modelId: "large-1", role: "executor", reason: "r", provider: { name: "claude" } },
      phase: "executing",
      status: "approved",
      task: { type: "debugging", complexity: "moderate", criticality: "medium" },
    } as unknown as RecordPhaseOutcomeParams);

    expect(readRosterView()!.records).toEqual([
      expect.objectContaining({ seat: "claude", model: "large-1", kinds: { debugging: expect.objectContaining({ n: 1, label: "unproven" }) } }),
    ]);
  });

  it("a stop that waits for the owner reaches no verdict, through the engine", () => {
    const real = router().real;
    const deps = { providerRouter: real, resolveTaskRunId: () => "run-owner" } as unknown as AccountingDeps;

    recordPhaseOutcome(deps, {
      identityKey: "owner",
      assignment: { providerName: "claude", modelId: "asker-1", role: "executor", reason: "r", provider: { name: "claude" } },
      phase: "executing",
      status: "blocked",
      awaitsOwner: true,
      task: { type: "debugging", complexity: "moderate", criticality: "medium" },
    } as unknown as RecordPhaseOutcomeParams);

    expect(real.getRecentPhaseOutcomes(1)[0]).toMatchObject({ status: "blocked", awaitsOwner: true });
    expect(countsOf("asker-1")).toBe(0);
  });

  it("a node's traced worker and its verification reach the roster together", async () => {
    const context = { chatId: "chat-1", taskRunId: "task-1" } as unknown as SupervisorContext;
    const run = supervisorNodeRunId(context, "node-1");
    const deps = { providerRouter: router().real, resolveTaskRunId: (_chat: string, id: string) => id } as unknown as AccountingDeps;
    recordExecutionTrace(deps, {
      identityKey: "owner",
      assignment: { providerName: "claude", modelId: "worker-1", role: "executor", reason: "r", provider: { name: "claude" } },
      phase: "executing",
      task: { type: "debugging", complexity: "moderate", criticality: "medium" },
      taskRunId: run,
    } as unknown as RecordExecutionTraceParams);
    const reviewer = {
      name: "OpenAI",
      capabilities: {},
      chat: async () => ({ text: '{"verdict":"approve"}', toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } }),
    } as unknown as IAIProvider;
    const verify = createSupervisorNodeVerifier(
      { listAvailable: () => [{ name: "openai", defaultModel: "judge-1" }], getProviderByName: () => reviewer },
      { streamingEnabled: false },
    );

    await verify(
      { nodeId: "node-1", status: "ok", output: "done", artifacts: [], toolResults: [], provider: "claude", model: "worker-1", cost: 0, duration: 0 } as unknown as NodeResult,
      context,
    );

    expect(countsOf("worker-1")).toBe(1);
  });

  it("a shell review through a chain leaves no chain key and no roster verdict", async () => {
    const { real, profiles } = router();
    const answers = ['{"decision":"approve"}', '{"decision":"reject"}'];
    const member = {
      name: "Claude",
      capabilities: {},
      chat: async () => ({ text: answers.shift() ?? "", toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 3, outputTokens: 2, totalTokens: 5 } }),
    } as unknown as IAIProvider;
    const chain = new FallbackChainProvider([member], { attemptMeta: [{ provider: "claude", model: "reviewer-1" }] });
    const providerManager = { getProvider: () => chain, getActiveInfo: () => ({ providerName: "claude", model: "reviewer-1" }) };
    const deps = {
      providerManager,
      getSupervisorRoutingContext: () => ({ providerManager }),
      resolveTaskRunId: () => "run-2",
      providerRouter: real,
      taskClassifier: { classify: () => ({ type: "analysis", complexity: "simple", criticality: "low" }) },
      streamingEnabled: false,
    } as unknown as ReviewDeps;

    // Approved, then rejected and overridden by the allowlist.
    for (const command of ["ls", "dotnet test"]) {
      await reviewShellCommandWithProvider(deps, "chat-1", command, "background", { projectPath: dir }, { command });
    }

    expect(real.getRecentPhaseOutcomes(5).map((outcome) => `${outcome.provider}/${outcome.model}/${outcome.status}`)).toEqual([
      "claude/reviewer-1/approved",
      "claude/reviewer-1/blocked",
      "claude/reviewer-1/approved",
    ]);
    expect(real.getRecentExecutionTraces(5).map((trace) => `${trace.provider}/${trace.model}`)).toEqual(["claude/reviewer-1", "claude/reviewer-1"]);
    expect(profiles.toRows()).toEqual([]);
    expect(countsOf("reviewer-1")).toBe(0);
  });
});
