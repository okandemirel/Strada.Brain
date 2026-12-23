import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ROUTING_PRESETS } from "../../../agent-core/routing/routing-presets.js";
import type { RoutingDecision } from "../../../agent-core/routing/routing-types.js";
import type { ModelSelectionConfig } from "../../../config/model-selection-settings.js";
import { withRunProvenance, taskProvenance } from "../../../learning/run-provenance.js";
import { HOLD_IDLE_MS, seatModelKey, withSelectionConversation, type SelectionRun } from "./conversation-hold.js";
import { ModelChooser, type ChooserDeps, type ChoiceRequest } from "./model-chooser.js";
import { ModelRoster } from "./model-roster.js";
import { ModelSelector, type PickedProviders } from "./model-selector.js";
import { recordOf, type ModelRecord } from "./model-verdicts.js";
import { OwnerLimits } from "./owner-limits.js";

const log = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../../../utils/logger.js", () => ({ getLogger: () => log, getLoggerSafe: () => log }));

const HOUR = 60 * 60 * 1000;
const PRICES: Record<string, number | undefined> = {
  "base-1": 4, "other-1": 4, "new-cheap": 1, "new-mid": 2, "new-dear": 40, "new-unpriced": undefined,
};

/** `wins` successes out of `n`, for one kind and pooled. */
function record(seat: string, model: string, wins: number, n: number, kind = "implementation"): ModelRecord {
  const verdicts = recordOf(Array.from({ length: n }, (_, i) => ({ success: i < wins })));
  return { seat, model, kinds: { [kind]: verdicts }, pooled: verdicts };
}

interface World {
  settings?: Partial<ModelSelectionConfig>;
  records?: ModelRecord[];
  passed?: Array<[string, string]>;
  unavailable?: string[];
  seats?: Array<{ seat: string; configuredModel: string }>;
  windows?: Record<string, number>;
}

let roster: ModelRoster;
let now: number;
beforeEach(() => {
  roster = new ModelRoster(":memory:");
  now = 1_000_000_000;
});
afterEach(() => roster.close());

function chooser(world: World): ModelChooser {
  const seats = world.seats ?? [{ seat: "alpha", configuredModel: "base-1" }, { seat: "beta", configuredModel: "other-1" }];
  const listed: Record<string, string[]> = Object.fromEntries(seats.map(({ seat, configuredModel }) => [seat, [configuredModel]]));
  for (const [seat, model] of world.passed ?? []) {
    listed[seat]!.push(model);
    roster.sync(seat, listed[seat]!, now);
    roster.record(seat, model, { state: "passed" }, now);
  }
  const price: ChooserDeps["price"] = (_seat, model) => {
    const value = model.endsWith("-free") ? 0 : PRICES[model];
    return value === undefined ? undefined : { input: value, output: value };
  };
  const list = { list: () => seats };
  const limits = new OwnerLimits({
    settings: { mode: "auto", pins: [], exclude: [], probesPerDay: 3, ...world.settings },
    seats: list,
    configuredSpecs: [],
    price,
  });
  return new ModelChooser({
    limits,
    seats: list,
    served: (seat) => (listed[seat] ?? []).map((id) => ({ id })),
    roster,
    records: () => world.records ?? [],
    price,
    facts: (_seat, model) => (world.windows?.[model] === undefined ? undefined : { contextWindow: world.windows[model] }),
    available: (seat) => !(world.unavailable ?? []).includes(seat),
    weights: () => ROUTING_PRESETS.balanced,
    now: () => now,
  });
}

const ask: ChoiceRequest = { kind: "implementation", role: "worker", baseline: { seat: "alpha", model: "base-1" } };
const picked = (world: World, request: Partial<ChoiceRequest> = {}) => {
  const pick = chooser(world).choose({ ...ask, ...request });
  return pick && `${pick.seat}:${pick.model}`;
};
const proven = (model: string, seat = "alpha") => record(seat, model, 6, 6);

describe("what makes a model replace the current one", () => {
  it("price alone never does", () => {
    expect(picked({ passed: [["alpha", "new-cheap"]] })).toBeUndefined();
  });

  it("a newcomer good at the kind of work does, and says why", () => {
    const pick = chooser({ passed: [["alpha", "new-cheap"]], records: [proven("new-cheap")] }).choose(ask);

    expect(pick).toMatchObject({ seat: "alpha", model: "new-cheap", newcomer: true, accountListedModel: true, label: "strong", n: 6, price: 1 });
    expect(pick!.why).toContain("implementation");
  });

  it("not one that scores under the measured current model", () => {
    const records = [record("alpha", "base-1", 20, 20), record("alpha", "new-cheap", 5, 7)];
    expect(picked({ passed: [["alpha", "new-cheap"]], records })).toBeUndefined();
  });

  it("not one proven on another kind of work", () => {
    const records = [record("alpha", "new-cheap", 6, 6, "planning")];
    expect(picked({ passed: [["alpha", "new-cheap"]], records })).toBeUndefined();
  });

  it("another of the owner's own models only when the current one is weak", () => {
    const good = proven("other-1", "beta");
    expect(picked({ records: [good] })).toBeUndefined();
    expect(picked({ records: [good, record("alpha", "base-1", 4, 6)] })).toBeUndefined();
    expect(picked({ records: [good, record("alpha", "base-1", 1, 8)] })).toBe("beta:other-1");
  });

  it("a reviewer's seat only for a strong record of ten", () => {
    const world = (n: number): World => ({ passed: [["alpha", "new-cheap"]], records: [record("alpha", "new-cheap", n, n)] });
    expect(picked(world(9), { role: "unmeasured", kind: "review" })).toBeUndefined();
    expect(picked(world(10), { role: "unmeasured", kind: "review" })).toBe("alpha:new-cheap");
  });

  it("the better worth of two, by the preset's weights", () => {
    const world: World = {
      passed: [["alpha", "new-mid"], ["alpha", "new-cheap"]],
      records: [record("alpha", "new-mid", 6, 6), record("alpha", "new-cheap", 6, 6)],
    };
    expect(picked(world)).toBe("alpha:new-cheap");
  });
});

describe("the owner's limits", () => {
  const world = (model: string, more: World = {}): World => ({ passed: [["alpha", model]], records: [proven(model)], ...more });

  it.each([
    ["an unknown price", world("new-unpriced")],
    ["a price over the ceiling", world("new-dear")],
    ["MODEL_EXCLUDE", world("new-cheap", { settings: { exclude: ["new-*"] } })],
    ["a seat pinned to its current model", world("new-cheap", { settings: { pins: [{ seat: "alpha", model: "base-1" }] } })],
    ["a smaller context window", world("new-cheap", { windows: { "base-1": 200_000, "new-cheap": 100_000 } })],
  ])("never pick a model with %s", (_why, limited) => {
    expect(picked(limited)).toBeUndefined();
  });

  it("an explicit ceiling admits what the derived one refuses", () => {
    expect(picked(world("new-dear", { settings: { priceCeiling: 50 } }))).toBe("alpha:new-dear");
  });

  it("MODEL_PINS moves the pinned seat to its pin without any verdict", () => {
    const pins = [{ seat: "alpha", model: "new-mid" }];
    expect(chooser({ settings: { pins } }).choose(ask)).toMatchObject({ seat: "alpha", model: "new-mid", newcomer: false });
    expect(picked({ settings: { pins } }, { failed: new Set([seatModelKey("alpha", "new-mid")]) })).toBeUndefined();
  });

  it("reads an OpenCode id the same with and without the seat's namespace", () => {
    const seats = [{ seat: "opencode", configuredModel: "opencode/base-1" }, { seat: "beta", configuredModel: "other-1" }];
    const records = [record("opencode", "base-1", 1, 8), record("beta", "other-1", 6, 6)];

    expect(picked({ seats, records }, { baseline: { seat: "opencode", model: "opencode/base-1" } })).toBe("beta:other-1");
  });

  it("never pick a benched model, one that left its list, or one that failed the conversation", () => {
    const base = world("new-cheap");
    expect(picked(base)).toBe("alpha:new-cheap");
    expect(picked(base, { failed: new Set([seatModelKey("alpha", "new-cheap")]) })).toBeUndefined();
    roster.bench("alpha", "new-cheap", HOUR, "refused", now);
    expect(picked(base)).toBeUndefined();
    now += 2 * HOUR;
    roster.sync("alpha", ["base-1"], now);
    expect(chooser({ records: base.records }).choose(ask)).toBeUndefined();
  });

  it("a paid model never takes over from a free one while a free seat is live", () => {
    const seats = [{ seat: "alpha", configuredModel: "base-free" }, { seat: "beta", configuredModel: "other-1" }];
    const free = (more: World = {}): World => ({ seats, passed: [["beta", "new-cheap"]], records: [proven("new-cheap", "beta")], settings: { priceCeiling: 10 }, ...more });
    const baseline = { seat: "alpha", model: "base-free" };

    expect(picked(free(), { baseline })).toBeUndefined();
    expect(picked(free({ unavailable: ["alpha"] }), { baseline })).toBe("beta:new-cheap");
  });
});

describe("the choice is held for the conversation", () => {
  const providers: PickedProviders = { buildPickedProvider: () => null };
  const request = { kind: "implementation" as const, seat: "alpha", model: "base-1" };
  let records: ModelRecord[];
  let selector: ModelSelector;

  beforeEach(() => {
    records = [proven("new-cheap")];
    const live: World = {
      passed: [["alpha", "new-cheap"]],
      get records() { return records; },
    };
    selector = new ModelSelector(chooser(live), () => {}, () => now);
  });

  const chat: SelectionRun = { chatId: "owner", taskRunId: "run-1" };
  const choose = (run: SelectionRun = chat, task?: Parameters<typeof taskProvenance>[0], more: Partial<typeof request & { identityKey: string }> = {}) =>
    withRunProvenance(task ? taskProvenance(task) : null, () =>
      withSelectionConversation(run, () => selector.substitute(providers, { ...request, ...more })?.pick.model));

  it("the next message of the chat keeps the model, and a new chat decides again", () => {
    expect(choose()).toBe("new-cheap");
    records = [];
    expect(choose({ chatId: "owner", taskRunId: "run-2" }, { id: "run-2", origin: "user" })).toBe("new-cheap");
    expect(choose({ chatId: "guest", taskRunId: "run-3" })).toBeUndefined();
  });

  it("a kept 'no change' stays too", () => {
    records = [];
    expect(choose()).toBeUndefined();
    records = [proven("new-cheap")];
    expect(choose()).toBeUndefined();
    now += HOLD_IDLE_MS + 1;
    expect(choose()).toBe("new-cheap");
  });

  it.each([
    ["campaign", { id: "run-2", campaignId: "c1" }],
    ["daemon", { id: "run-2", origin: "daemon" }],
    ["agent", { id: "run-2", agentId: "a1" }],
  ])("a %s task run decides for itself", (_kind, task) => {
    expect(choose()).toBe("new-cheap");
    records = [];
    expect(choose({ chatId: "owner", taskRunId: "run-2" }, task)).toBeUndefined();
  });

  it("a model that failed a conversation is not picked for it again", () => {
    expect(choose()).toBe("new-cheap");
    withSelectionConversation(chat, () => selector.memberFailed("alpha", "new-cheap"));
    expect(choose()).toBeUndefined();
    now += HOUR;
    expect(choose()).toBeUndefined();
    expect(choose({ chatId: "guest" })).toBe("new-cheap");
  });

  it("only the current model failing opens a kept 'no change' again", () => {
    records = [];
    expect(choose()).toBeUndefined();
    records = [proven("new-cheap")];
    withSelectionConversation(chat, () => selector.memberFailed("beta", "other-1"));
    expect(choose()).toBeUndefined();
    withSelectionConversation(chat, () => selector.memberFailed("alpha", "base-1"));
    expect(choose()).toBe("new-cheap");
  });

  it("an owner's change of the chat's model opens the choice again", () => {
    let model = "base-1";
    const live: PickedProviders = { ...providers, getActiveInfo: () => ({ providerName: "alpha", model, selectionMode: "strada-preference-bias" }) };
    const pick = () => withSelectionConversation(chat, () => selector.substitute(live, { ...request, identityKey: "owner" })?.pick.model);
    records = [];
    expect(pick()).toBeUndefined();
    records = [proven("new-cheap")];
    model = "base-2";
    // An unpinned /model choice is what the pick is measured against, not a pin.
    expect(pick()).toBe("new-cheap");
  });

  it("leaves a hard pin, a delegated node and a sub-agent's own tier alone", () => {
    const pinned: PickedProviders = { ...providers, getActiveInfo: () => ({ providerName: "alpha", model: "base-1", selectionMode: "strada-hard-pin" }) };
    expect(withSelectionConversation(chat, () => selector.substitute(pinned, { ...request, identityKey: "owner" }))).toBeUndefined();
    expect(withSelectionConversation({ ...chat, delegated: true }, () => selector.substitute(providers, request))).toBeUndefined();
    expect(withSelectionConversation(chat, () => selector.substitute({ ...providers, choosesModels: false }, request))).toBeUndefined();
    expect(log.info.mock.calls.filter(([message]) => message === "Model pick")).toEqual([]);
  });

  it("shows a substitution in the routing view, naming both models", () => {
    const decisions: RoutingDecision[] = [];
    const shown = new ModelSelector(chooser({ passed: [["alpha", "new-cheap"]], records: [proven("new-cheap")] }), (d) => decisions.push(d), () => now);

    shown.substitute(providers, { ...request, identityKey: "owner", task: { type: "debugging", complexity: "moderate", criticality: "medium" } });

    expect(decisions).toEqual([expect.objectContaining({ provider: "alpha", model: "new-cheap", identityKey: "owner" })]);
    expect(decisions[0]!.reason).toContain("alpha:new-cheap instead of alpha:base-1");
  });

  it("explains a choice in one line, once per conversation", () => {
    log.info.mockClear();
    choose();
    choose();
    const lines = log.info.mock.calls.filter(([message]) => message === "Model pick");
    expect(lines).toEqual([["Model pick", expect.objectContaining({ seat: "alpha", model: "new-cheap", baseline: "alpha:base-1", substituted: true, label: "strong", n: 6, held: true })]]);
  });
});

describe("the line of a choice that changes nothing", () => {
  it("carries the current model's own record and price, and is written though nothing holds it", () => {
    log.info.mockClear();
    const world: World = { records: [record("alpha", "base-1", 3, 6)] };
    new ModelSelector(chooser(world), () => {}, () => now).substitute(
      { buildPickedProvider: () => ({}) as never },
      { kind: "implementation", seat: "alpha", model: "base-1", held: false },
    );

    expect(log.info.mock.calls).toEqual([["Model pick", {
      kind: "implementation", seat: "alpha", model: "base-1", baseline: "alpha:base-1", substituted: false,
      label: "mixed", n: 6, price: chooser(world).standing({ kind: "implementation", role: "worker" }, { seat: "alpha", model: "base-1" }).price,
      held: false, why: "nothing is measured better, so today's choice stands",
    }]]);
  });

  it("says unproven, no verdict and an unknown price of a model nothing is known about", () => {
    const standing = chooser({}).standing({ kind: "review", role: "unmeasured" }, { seat: "alpha", model: "nobody-priced" });

    expect(standing).toEqual({ label: "unproven", n: 0, price: "unknown" });
  });
});

describe("what the asking place may take", () => {
  const world: World = { passed: [["alpha", "new-cheap"], ["alpha", "new-mid"]], records: [proven("new-cheap"), proven("new-mid")] };

  it("leaves out what it does not allow, a pinned model included", () => {
    expect(picked(world, { allows: (candidate) => candidate.model !== "new-cheap" })).toBe("alpha:new-mid");
    const pinned: World = { ...world, settings: { pins: [{ seat: "alpha", model: "new-cheap" }] } };
    expect(picked(pinned, { allows: (candidate) => candidate.model !== "new-cheap" })).toBeUndefined();
  });

  it("never costs more than the current model for a cheap tier, and takes the best for a premium one", () => {
    const dear: World = { passed: [["alpha", "new-dear"]], records: [proven("new-dear")], settings: { priceCeiling: 100 } };
    expect(picked(dear)).toBe("alpha:new-dear");
    expect(picked(dear, { tier: "cheap" })).toBeUndefined();
    const ranked: World = {
      passed: [["alpha", "new-cheap"], ["alpha", "new-mid"]],
      records: [record("alpha", "new-cheap", 7, 9), proven("new-mid")],
    };
    expect(picked(ranked, { tier: "premium" })).toBe("alpha:new-mid");
  });

  it("keeps a local tier on local seats", () => {
    expect(picked(world, { tier: "local" })).toBeUndefined();
  });

  it("takes only a model known to see images when the work needs it", () => {
    expect(picked(world, { vision: true })).toBeUndefined();
  });
});

describe("the trial", () => {
  const passed: Array<[string, string]> = [["alpha", "new-cheap"], ["alpha", "new-mid"]];
  const tried = (world: World, request: Partial<ChoiceRequest> = {}) => {
    const pick = chooser(world).trial({ ...ask, ...request });
    return pick && `${pick.seat}:${pick.model}`;
  };

  it("finishes the newcomer with the most verdicts before starting another", () => {
    expect(tried({ passed, records: [record("alpha", "new-mid", 2, 3)] })).toBe("alpha:new-mid");
  });

  it("stops at weak, and at ten verdicts without good", () => {
    const only: Array<[string, string]> = [["alpha", "new-cheap"]];
    expect(tried({ passed: only, records: [record("alpha", "new-cheap", 0, 4)] })).toBe("alpha:new-cheap");
    expect(tried({ passed: only, records: [record("alpha", "new-cheap", 0, 5)] })).toBeUndefined();
    expect(tried({ passed: only, records: [record("alpha", "new-cheap", 5, 9)] })).toBe("alpha:new-cheap");
    expect(tried({ passed: only, records: [record("alpha", "new-cheap", 5, 10)] })).toBeUndefined();
  });

  it.each([[30, 30], [28, 30], [27, 30], [25, 25]])(
    "keeps trying a good newcomer until it can replace a current model with %i of %i, and then it does",
    (successes, n) => {
      const only: Array<[string, string]> = [["alpha", "new-cheap"]];
      const current = record("alpha", "base-1", successes, n);
      // A flawless newcomer: tried until it qualifies, chosen from then on.
      let flawless = 5;
      for (; flawless < 30; flawless++) {
        const world: World = { passed: only, records: [current, record("alpha", "new-cheap", flawless, flawless)] };
        if (picked(world)) break;
        expect(tried(world), `after ${flawless} of ${flawless}`).toBe("alpha:new-cheap");
      }
      expect(flawless).toBeLessThan(30);
      expect(tried({ passed: only, records: [current, record("alpha", "new-cheap", flawless, flawless)] })).toBeUndefined();
    },
  );

  it("ends a good newcomer's trial at thirty verdicts, when more cannot change its record", () => {
    const only: Array<[string, string]> = [["alpha", "new-cheap"]];
    const current = record("alpha", "base-1", 30, 30);
    expect(tried({ passed: only, records: [current, record("alpha", "new-cheap", 24, 29)] })).toBe("alpha:new-cheap");
    expect(tried({ passed: only, records: [current, record("alpha", "new-cheap", 24, 30)] })).toBeUndefined();
  });

  it("gives a model that files no verdict thirty turns on a kind, then the next one its turn", () => {
    const same = chooser({ passed });
    const turns = Array.from({ length: 62 }, () => same.trial(ask)?.model);
    expect(new Set(turns.slice(0, 30)).size).toBe(1);
    expect(new Set(turns.slice(30, 60)).size).toBe(1);
    expect(turns[30]).not.toBe(turns[0]);
    expect(turns.slice(60)).toEqual([undefined, undefined]);
    expect(same.trial({ ...ask, kind: "analysis" })).toBeDefined();
  });

  it("never takes one of the owner's own models, a model over the limits, or a paid one while a free seat is live", () => {
    expect(tried({})).toBeUndefined();
    expect(tried({ passed, settings: { exclude: ["new-*"] } })).toBeUndefined();
    expect(tried({ passed, settings: { pins: [{ seat: "alpha", model: "base-1" }] } })).toBeUndefined();
    const free: World = { seats: [{ seat: "alpha", configuredModel: "own-free" }], passed: [["alpha", "new-cheap"]] };
    expect(tried(free, { baseline: { seat: "alpha", model: "own-free" } })).toBeUndefined();
  });

  it("takes every fifth low-risk pick of a kind, and no other pick", () => {
    const selector = new ModelSelector(chooser({ passed: [["alpha", "new-cheap"]] }), () => {}, () => now);
    const providers: PickedProviders = { buildPickedProvider: () => null };
    const turn = (trial: boolean, kind: ChoiceRequest["kind"] = "implementation", role: ChoiceRequest["role"] = "worker") =>
      selector.substitute(providers, { kind, role, seat: "alpha", model: "base-1", held: false, trial })?.pick.model;

    expect(Array.from({ length: 20 }, () => turn(false)).filter(Boolean)).toEqual([]);
    const low = Array.from({ length: 10 }, () => [turn(true), turn(true, "analysis")]);
    expect(low.map(([first]) => first)).toEqual([
      undefined, undefined, undefined, undefined, "new-cheap", undefined, undefined, undefined, undefined, "new-cheap",
    ]);
    expect(low.filter(([, second]) => second === "new-cheap")).toHaveLength(2);
    expect(Array.from({ length: 10 }, () => turn(true, "review", "unmeasured")).filter(Boolean)).toEqual([]);
  });
});
