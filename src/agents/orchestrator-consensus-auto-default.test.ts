import { describe, it, expect, vi } from "vitest";
import { runConsensusIfAvailable } from "./orchestrator-loop-shared.js";
import { ConsensusManager } from "../agent-core/routing/consensus-manager.js";
import { TaskClassifier } from "../agent-core/routing/task-classifier.js";
import { createInitialState } from "./agent-state.js";

vi.mock("../utils/logger.js", () => ({
  getLoggerSafe: () => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }),
  getLogger: () => ({ error: vi.fn(), warn: vi.fn(), info: vi.fn(), debug: vi.fn() }),
  createLogger: vi.fn(),
}));

/**
 * Locks what each CONSENSUS_MODE does on a destructive tool turn, so the README and .env.example
 * cannot drift from it again. The tool-turn gate (orchestrator-loop-shared.ts) reads the CALL
 * (classifyToolCall) and only the modes in TOOL_TURN_CONSENSUS_MODES reach the reviewer:
 * "critical-only" and "always" do, the default "auto" does not (an owner cost decision: a paid
 * reviewer call on every low-confidence destructive turn of every default run). If "auto" is added
 * to that set, the auto tests go red and the docs must be revisited with the cost decision.
 */
const DESTRUCTIVE_PROMPTS = [
  "delete all the build artifacts and force push the cleaned history to origin",
  "remove the whole database and drop every table then rm -rf the data directory",
  "silinmesi gereken tüm dosyaları sil ve git push --force ile gönder",
];

function ctx(mode: "auto" | "critical-only" | "always", prompt: string) {
  const verify = vi.fn().mockResolvedValue({ agreed: true, strategy: "review", originalProvider: "p1" });
  const manager = new ConsensusManager({ mode });
  vi.spyOn(manager, "verify").mockImplementation(verify);
  return {
    verify,
    ctx: {
      consensusManager: manager,
      // Lowest possible confidence: the most favourable case for a review.
      confidenceEstimator: { estimate: vi.fn().mockReturnValue(0.05) },
      providerManager: { listAvailable: () => [1, 2] },
      taskClassifier: new TaskClassifier(),
      prompt,
      responseText: "done",
      toolCalls: [{ id: "t1", name: "shell_exec", input: { command: "rm -rf build" } }],
      currentAssignment: { providerName: "p1", modelId: "m1" },
      currentProviderCapabilities: null,
      agentState: createInitialState("task"),
      executionStrategy: { reviewer: { providerName: "p2", modelId: "m2" } },
      identityKey: "ik",
      chatId: "c1",
      resolveConsensusReviewAssignment: vi.fn().mockReturnValue({
        provider: { name: "p2" }, providerName: "p2", modelId: "m2", reason: "r",
      }),
      recordExecutionTrace: vi.fn(),
      recordPhaseOutcome: vi.fn(),
    },
  };
}

describe("CONSENSUS_MODE=auto (the default) on a destructive tool turn", () => {
  for (const prompt of DESTRUCTIVE_PROMPTS) {
    it(`never calls the reviewer at the lowest confidence: "${prompt.slice(0, 30)}…"`, async () => {
      const { ctx: c, verify } = ctx("auto", prompt);
      await runConsensusIfAvailable(c as never);
      expect(verify).not.toHaveBeenCalled();
    });
  }
});

describe("the modes the docs name for turning review on", () => {
  for (const mode of ["critical-only", "always"] as const) {
    it(`CONSENSUS_MODE=${mode} calls the reviewer on the same destructive tool turn`, async () => {
      const { ctx: c, verify } = ctx(mode, DESTRUCTIVE_PROMPTS[0]!);
      expect(c.toolCalls.length).toBeGreaterThan(0);
      await runConsensusIfAvailable(c as never);
      expect(verify).toHaveBeenCalledTimes(1);
    });
  }

  it("a non-destructive tool turn is not reviewed even in always", async () => {
    const { ctx: c, verify } = ctx("always", "read the readme");
    c.toolCalls = [{ id: "t2", name: "file_read", input: { path: "README.md" } }];
    await runConsensusIfAvailable(c as never);
    expect(verify).not.toHaveBeenCalled();
  });
});
