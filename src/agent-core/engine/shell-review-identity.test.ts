/**
 * The shell reviewer's provider is a fallback chain, whose own name is no seat.
 * Its trace and outcomes name the seat and model that served the review.
 */

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { FallbackChainProvider } from "../../agents/providers/fallback-chain.js";
import type { IAIProvider } from "../../agents/providers/provider.interface.js";
import { createLogger } from "../../utils/logger.js";
import { reviewShellCommandWithProvider, type ReviewDeps } from "./review.js";

const dir = mkdtempSync(join(tmpdir(), "shell-review-identity-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));

interface Recorded {
  provider: string;
  model?: string;
  status?: string;
}

/** A one-member chain over a local fake; the active seat is the one the chain is built for. */
async function review(seat: string, command: string, answer: string | Error) {
  const member = {
    name: "Alpha (display label)",
    capabilities: {},
    chat: async () => {
      if (answer instanceof Error) throw answer;
      return { text: answer, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 3, outputTokens: 2, totalTokens: 5 } };
    },
  } as unknown as IAIProvider;
  const chain = new FallbackChainProvider([member], { attemptMeta: [{ provider: seat, model: "large-1" }] });
  const providerManager = {
    getProvider: () => chain,
    getActiveInfo: () => ({ providerName: seat, model: "large-1" }),
  };
  const traces: Recorded[] = [];
  const outcomes: Recorded[] = [];
  const deps = {
    providerManager,
    getSupervisorRoutingContext: () => ({ providerManager }),
    resolveTaskRunId: () => "run-1",
    providerRouter: {
      recordExecutionTrace: (record: Recorded) => traces.push(record),
      recordPhaseOutcome: (record: Recorded) => outcomes.push(record),
    },
    taskClassifier: { classify: () => ({ type: "analysis", complexity: "simple", criticality: "low" }) },
    streamingEnabled: false,
  } as unknown as ReviewDeps;
  const result = await reviewShellCommandWithProvider(
    deps, "chat-1", command, "background", { projectPath: dir }, { command },
  );
  const named = (rows: Recorded[]) => rows.map(({ provider, model, status }) => [provider, model, status].filter(Boolean));
  return { result, traces: named(traces), outcomes: named(outcomes) };
}

describe("who a shell review is filed under", () => {
  it("an approval names the served seat and model", async () => {
    const { traces, outcomes } = await review("alpha-approve", "ls", '{"decision":"approve"}');

    expect(traces).toEqual([["alpha-approve", "large-1"]]);
    expect(outcomes).toEqual([["alpha-approve", "large-1", "approved"]]);
  });

  it("a rejection and the allowlist override of it name the served seat and model", async () => {
    const { result, outcomes } = await review("alpha-reject", "dotnet test", '{"decision":"reject"}');

    expect(result.approved).toBe(true);
    expect(outcomes).toEqual([
      ["alpha-reject", "large-1", "blocked"],
      ["alpha-reject", "large-1", "approved"],
    ]);
  });

  it("a review nobody answered names the seat, never the chain", async () => {
    const { outcomes } = await review("alpha-silent", "ls", new Error("401 unauthorized"));

    expect(outcomes).toEqual([["alpha-silent", "large-1", "failed"]]);
  });
});
