/**
 * The reviewing and writing roles ask the chooser with today's choice as the
 * baseline: the real verifier, consensus and clarification resolvers and the
 * acceptance writer, with a chooser that records what it was asked.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AcceptanceAuthor } from "../../../campaign/acceptance-author.js";
import { createSupervisorNodeVerifier } from "../../../supervisor/supervisor-verification.js";
import { supervisorNodeRunId } from "../../../supervisor/node-scope.js";
import type { NodeResult, SupervisorContext } from "../../../supervisor/supervisor-types.js";
import type { ExecutionTrace } from "../../../agent-core/routing/routing-types.js";
import {
  buildStaticSupervisorAssignment,
  resolveConsensusReviewAssignment,
  type SupervisorExecutionStrategy,
  type SupervisorRoutingContext,
} from "../../orchestrator-supervisor-routing.js";
import { ProviderHealthRegistry } from "../provider-health.js";
import type { IAIProvider } from "../provider.interface.js";
import { clarificationReviewAssignment } from "./clarification-review-assignment.js";
import type { ChoiceRequest, ModelPick, SeatModel } from "./model-chooser.js";
import { ModelRoster } from "./model-roster.js";
import { installModelSelector, ModelSelector } from "./model-selector.js";
import { installModelVerdicts, ModelVerdicts, noteModelTrace } from "./model-verdicts.js";

vi.mock("../../../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop };
});

const reply = (text: string) => ({ text, toolCalls: [], stopReason: "end_turn", usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 } });
const provider = (name: string, text = '{"verdict":"approve"}'): IAIProvider => ({
  name,
  capabilities: {} as IAIProvider["capabilities"],
  chat: vi.fn(async () => reply(text)) as unknown as IAIProvider["chat"],
});

/** The chooser's answer: the first of `offers` the asking place allows. */
let offers: SeatModel[];
let asked: ChoiceRequest[];
let built: Array<{ pick: ModelPick; baseline: SeatModel; order?: readonly string[] }>;
let uninstall: () => void;
beforeEach(() => {
  ProviderHealthRegistry.resetInstance();
  offers = [];
  asked = [];
  built = [];
  const choose = (request: ChoiceRequest): ModelPick | undefined => {
    asked.push(request);
    const offer = offers.find((candidate) => request.allows?.(candidate) !== false);
    return offer && { ...offer, newcomer: true, accountListedModel: true, why: "test" };
  };
  uninstall = installModelSelector(new ModelSelector({ choose, trial: () => { throw new Error("a role asked for a trial"); }, standing: () => ({ label: "unproven", n: 0, price: "unknown" }) }, () => {}, Date.now));
});
afterEach(() => uninstall());

/** Two seats: alpha did the work, beta is today's reviewer and writer. */
const seats = [{ name: "alpha", defaultModel: "a-1" }, { name: "beta", defaultModel: "b-1" }];
function manager() {
  return {
    listAvailable: () => seats,
    listRoutable: () => seats,
    listExecutionCandidates: () => seats,
    getActiveInfo: () => ({ providerName: "alpha", model: "a-1" }),
    getProvider: () => provider("alpha"),
    getProviderByName: (name: string) => provider(name),
    getPrimaryProviderByName: (name: string) => provider(name),
    buildPickedProvider: (pick: ModelPick, baseline: SeatModel, order?: readonly string[]) => {
      built.push({ pick, baseline, order });
      return provider(`picked-${pick.seat}`);
    },
  };
}
const baseline = { seat: "beta", model: "b-1" };

describe("the node verifier", () => {
  const context = { chatId: "chat-1", taskRunId: "task-1" } as unknown as SupervisorContext;
  const node = (seat = "alpha") => ({
    nodeId: "n1", status: "ok", output: "done", artifacts: [], toolResults: [], provider: seat, model: "a-1", cost: 0, duration: 0,
  }) as unknown as NodeResult;
  const verify = (seat?: string) => createSupervisorNodeVerifier(manager(), { streamingEnabled: false })(node(seat), context);

  it("keeps today's reviewer when nothing is measured better", async () => {
    expect((await verify()).verifierProvider).toBe("beta");
    expect(asked).toMatchObject([{ kind: "review", role: "unmeasured", baseline }]);
    expect(built).toEqual([]);
  });

  it("takes a chosen model with only today's reviewer behind it, never on the worker's seat", async () => {
    offers = [{ seat: "alpha", model: "a-9" }, { seat: "gamma", model: "g-1" }];
    expect((await verify()).verifierProvider).toBe("gamma");
    expect(built).toMatchObject([{ pick: { seat: "gamma", model: "g-1" }, baseline, order: [] }]);
  });

  it("judges independence by the seat that served the work, not the one the node names", async () => {
    const roster = new ModelRoster(":memory:");
    const remove = installModelVerdicts(new ModelVerdicts(roster, () => true, Date.now));
    noteModelTrace({
      provider: "beta", model: "b-1", role: "executor", phase: "executing", source: "supervisor-strategy",
      task: { type: "analysis", complexity: "moderate", criticality: "medium" },
      taskRunId: supervisorNodeRunId(context, "n1"),
    } as unknown as ExecutionTrace);
    offers = [{ seat: "beta", model: "b-9" }];
    // Assigned to gamma, served by beta: beta may neither review nor be chosen to.
    expect((await verify("gamma")).verifierProvider).toBe("alpha");
    expect(built).toEqual([]);
    remove();
    roster.close();
  });
});

const routing = () => ({ providerManager: manager() }) as unknown as SupervisorRoutingContext;
const assignment = (role: "executor" | "reviewer", seat: string, model: string) =>
  buildStaticSupervisorAssignment(role, seat, model, provider(seat), "today");

describe("the consensus and clarification reviewers", () => {
  const worker = assignment("executor", "alpha", "a-1");
  const reviewer = assignment("reviewer", "beta", "b-1");
  const consensus = () => resolveConsensusReviewAssignment(routing(), reviewer, worker, "chat-1")!;
  const strategy = { executor: worker, reviewer } as unknown as SupervisorExecutionStrategy;
  const clarification = () => clarificationReviewAssignment(routing(), "chat-1", strategy);

  it("stay as routed when nothing is measured better", () => {
    expect(consensus()).toMatchObject({ providerName: "beta", modelId: "b-1" });
    expect(clarification()).toMatchObject({ providerName: "beta", modelId: "b-1" });
    expect(asked.map((request) => request.role)).toEqual(["unmeasured", "unmeasured"]);
    expect(built).toEqual([]);
  });

  it("a consensus replacement is never on the worker's seat", () => {
    offers = [{ seat: "alpha", model: "a-9" }, { seat: "gamma", model: "g-1" }];
    expect(consensus()).toMatchObject({ providerName: "gamma", modelId: "g-1" });
    expect(built).toMatchObject([{ baseline, order: [] }]);
  });

  it("a clarification replacement is never the worker's model", () => {
    offers = [{ seat: "alpha", model: "a-1" }, { seat: "gamma", model: "g-1" }];
    expect(clarification()).toMatchObject({ providerName: "gamma", modelId: "g-1" });
  });
});

describe("the acceptance writer", () => {
  const author = (configured?: { provider: string; model?: string }) =>
    new AcceptanceAuthor({ providers: manager(), isHealthy: () => true, ...(configured ? { configured } : {}) });
  const writer = (configured?: { provider: string; model?: string }) => {
    const picked = author(configured).pickWriter(["a-1"])!;
    return `${picked.writer.provider}:${picked.writer.model}:${picked.writer.independence}`;
  };

  it("is today's when nothing is measured better", () => {
    expect(writer()).toBe("beta:b-1:different-model");
    expect(asked).toMatchObject([{ role: "unmeasured", baseline }]);
  });

  it("may be a chosen model that did not work on the milestone", () => {
    offers = [{ seat: "gamma", model: "a-1" }, { seat: "gamma", model: "g-1" }];
    expect(writer()).toBe("gamma:g-1:different-model");
    expect(built).toMatchObject([{ baseline, order: [] }]);
  });

  it("may be a chosen model when every configured model worked on the milestone", () => {
    offers = [{ seat: "gamma", model: "g-1" }];
    const picked = author().pickWriter(["a-1", "b-1"])!;
    expect(`${picked.writer.provider}:${picked.writer.model}:${picked.writer.independence}`).toBe("gamma:g-1:different-model");
    expect(picked.disclosure).toBeUndefined();
  });

  it("stays as configured, and a configured seat with no model keeps the seat", () => {
    offers = [{ seat: "gamma", model: "g-1" }, { seat: "beta", model: "b-9" }];
    expect(writer({ provider: "beta", model: "b-1" })).toBe("beta:b-1:different-model");
    expect(asked).toEqual([]);
    expect(writer({ provider: "beta" })).toBe("beta:b-9:different-model");
  });
});
