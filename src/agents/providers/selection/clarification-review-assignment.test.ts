import { describe, expect, it } from "vitest";
import type { SupervisorRoutingContext } from "../../orchestrator-supervisor-routing.js";
import { FallbackChainProvider } from "../fallback-chain.js";
import type { IAIProvider } from "../provider.interface.js";
import { clarificationReviewAssignment } from "./clarification-review-assignment.js";

const seatProvider = { name: "alpha", capabilities: {} } as unknown as IAIProvider;

function context(): { ctx: SupervisorRoutingContext; chain: IAIProvider } {
  const chain = new FallbackChainProvider([seatProvider], { attemptMeta: [{ provider: "alpha", model: "alpha-large" }] });
  const providerManager = {
    getProvider: () => chain,
    getActiveInfo: () => ({ providerName: "alpha", model: "alpha-large" }),
  };
  return { ctx: { providerManager } as unknown as SupervisorRoutingContext, chain };
}

describe("the clarification reviewer without a strategy", () => {
  it("is named by the active seat and model, not by the chain that carries the call", () => {
    const { ctx, chain } = context();

    const reviewer = clarificationReviewAssignment(ctx, "owner");

    expect(chain.name).toBe("chain(alpha)");
    expect(reviewer).toMatchObject({ providerName: "alpha", modelId: "alpha-large", provider: chain });
  });
});
