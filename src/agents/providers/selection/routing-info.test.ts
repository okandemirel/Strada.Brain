import { describe, expect, it } from "vitest";
import type { RoutingDecision } from "../../../agent-core/routing/routing-types.js";
import { recordOf } from "./model-verdicts.js";
import { withRecords, type RosterView } from "./roster-view.js";
import { decisionModel, routingInfoText, type RoutingInfo, type SeatModels } from "./routing-info.js";

const seats: SeatModels = {
  getActiveInfo: (key) => key === "chooser-chat"
    ? { providerName: "alpha", model: "lantern-picked", selectionMode: "strada-preference-bias" }
    : { providerName: "beta", model: "other-1", selectionMode: "strada-hard-pin" },
  listAvailable: () => [{ name: "alpha", defaultModel: "lantern-1" }, { name: "beta", defaultModel: "other-1" }],
};

const decision = (extra: Partial<RoutingDecision> = {}): RoutingDecision => ({
  provider: "alpha",
  reason: "routed",
  task: { type: "debugging", complexity: "moderate", criticality: "medium" },
  timestamp: 1,
  ...extra,
});

const view: RosterView = {
  mode: "auto",
  priceCeiling: 12,
  ceilingFrom: "MODEL_PRICE_CEILING",
  probesPerDay: 3,
  probesLastDay: 0,
  pins: ["beta:other-1"],
  seats: [],
  candidates: [
    { seat: "alpha", model: "lantern-1", state: "configured", price: 12 },
    { seat: "opencode", model: "opencode/lantern-2", state: "passed", price: "unknown", benchedUntil: 5 },
    { seat: "alpha", model: "lantern-3", state: "gone", price: "unknown" },
  ],
};

const info = (extra: Partial<RoutingInfo> = {}): RoutingInfo => ({
  identityKey: "chooser-chat",
  seats,
  decisions: [],
  executionTraces: [],
  phaseOutcomes: [],
  phaseScores: [],
  artifacts: [],
  ...extra,
});

describe("the model of a routing decision", () => {
  it("is the one a substitution named", () => {
    expect(decisionModel(decision({ model: "lantern-new" }), seats, "chooser-chat")).toBe("lantern-new");
  });

  it("is otherwise the identity's own choice on that seat, under any spelling of the seat", () => {
    expect(decisionModel(decision({ provider: "Alpha" }), seats, "chooser-chat")).toBe("lantern-picked");
    expect(decisionModel(decision({ identityKey: "chooser-chat" }), seats, "someone-else")).toBe("lantern-picked");
  });

  it("is otherwise the seat's configured model, and nothing for a seat that is not there", () => {
    expect(decisionModel(decision(), seats, "someone-else")).toBe("lantern-1");
    expect(decisionModel(decision({ provider: "gamma" }), seats, "someone-else")).toBeUndefined();
  });
});

describe("/routing info", () => {
  it("says the mode, the ceiling, the pins and the counts per state, with no decision recorded", () => {
    const text = routingInfoText(info({ roster: view }))!;

    expect(text).toContain("Mode: `auto`");
    expect(text).toContain("`$12` per million tokens (from MODEL_PRICE_CEILING)");
    expect(text).toContain("`beta:other-1` (MODEL_PINS; remove the entry to undo)");
    expect(text).toContain("Models: configured 1, found 0, passed 1, rejected 0, unmeasured 0, gone 1, benched 1");
    expect(text).not.toContain("/model reset");
  });

  it("tells a pinned chat how to undo its pin", () => {
    expect(routingInfoText(info({ identityKey: "pinned-chat", roster: view })))
      .toContain("This chat is pinned to `beta` (model: `other-1`); undo with `/model reset`");
  });

  it("names the model of each decision", () => {
    expect(routingInfoText(info({ decisions: [decision()] })))
      .toContain("`debugging` -> `alpha` model=`lantern-picked` (routed)");
  });

  it("is nothing where there is nothing to show", () => {
    expect(routingInfoText(info())).toBeUndefined();
  });
});

describe("a candidate's record", () => {
  it("is joined to it though the list spells the model with its namespace", () => {
    const verdicts = recordOf([{ success: true }]);
    const joined = withRecords(view, [{ seat: "opencode", model: "lantern-2", kinds: { debugging: verdicts }, pooled: verdicts }]);

    expect(joined.candidates[1]).toMatchObject({ kinds: { debugging: { n: 1 } }, pooled: { n: 1 } });
    expect(joined.candidates[0]).toEqual(view.candidates[0]);
    expect(joined.records).toHaveLength(1);
  });
});
