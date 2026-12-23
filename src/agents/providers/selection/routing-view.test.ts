/** Every substitution reaches the routing view, also one made where no task was classified. */

import { afterEach, describe, expect, it, vi } from "vitest";
import { ProviderRouter } from "../../../agent-core/routing/provider-router.js";
import { installModelSelector, ModelSelector, substituteModel } from "./model-selector.js";

vi.mock("../../../utils/logger.js", () => {
  const noop = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => noop, getLoggerSafe: () => noop, getLogRingBuffer: () => [] };
});

let uninstall: () => void = () => {};
afterEach(() => uninstall());

describe("the routing view", () => {
  it("lists a choice made with no task, in every chat's view, and a chat's own only in its view", () => {
    const router = new ProviderRouter({ listAvailable: () => [], isAvailable: () => true } as never, "balanced");
    const pick = { seat: "opencode", model: "new-model", newcomer: true, accountListedModel: true, why: "strong on planning" };
    const chooser = { choose: () => pick, trial: () => undefined, stands: () => true, standing: () => ({ label: "strong", n: 9, price: 1 }) };
    uninstall = installModelSelector(new ModelSelector(chooser as never, (decision) => router.recordDecision(decision), () => 1));
    const providers = { buildPickedProvider: () => null };
    const ask = { seat: "opencode", model: "own-model", held: false as const };

    substituteModel(providers, { ...ask, kind: "planning", identityKey: "" });
    substituteModel(providers, { ...ask, kind: "debugging", identityKey: "someone-else" });

    const view = router.getRecentDecisions(10, "owner");
    expect(view.map((decision) => [decision.model, decision.task.type])).toEqual([["new-model", "planning"]]);
    expect(view[0]!.reason).toContain("instead of opencode:own-model");
    expect(router.getRecentDecisions(10, "someone-else").map((decision) => decision.task.type)).toEqual(["planning", "debugging"]);
  });
});
