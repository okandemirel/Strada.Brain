/**
 * A conversation keeps its choice for hours. The owner's limits and the seat's
 * own list are read at every use, and a current model the account stops serving
 * is left for one inside the limits.
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ROUTING_PRESETS } from "../../../agent-core/routing/routing-presets.js";
import { withSelectionConversation } from "./conversation-hold.js";
import { ModelChooser, type ChoiceRequest } from "./model-chooser.js";
import { ModelRoster } from "./model-roster.js";
import { ModelSelector, type PickedProviders } from "./model-selector.js";
import { recordOf, type ModelRecord } from "./model-verdicts.js";
import { OwnerLimits } from "./owner-limits.js";

vi.mock("../../../utils/logger.js", () => {
  const log = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => log, getLoggerSafe: () => log };
});

const SEATS = [{ seat: "alpha", configuredModel: "base-free" }, { seat: "beta", configuredModel: "harbor-chat" }];

let roster: ModelRoster;
let listed: Record<string, string[]>;
let prices: Record<string, number>;
let down: Set<string>;
let records: ModelRecord[];

beforeEach(() => {
  roster = new ModelRoster(":memory:");
  listed = {};
  relist("alpha", ["base-free"]);
  relist("beta", ["harbor-chat"]);
  prices = { "base-free": 0, "harbor-chat": 1.75, "harbor-next": 1.75 };
  down = new Set();
  records = [];
});
afterEach(() => roster.close());

/** What the account answers with now, as the scheduler takes it into the roster. */
function relist(seat: string, models: string[]): void {
  listed[seat] = models;
  roster.sync(seat, models, 1);
}

function passed(seat: string, model: string): void {
  relist(seat, [...listed[seat]!, model]);
  roster.record(seat, model, { state: "passed" }, 1);
}

function proven(seat: string, model: string, wins: number, n: number): void {
  const verdicts = recordOf(Array.from({ length: n }, (_, i) => ({ success: i < wins })));
  records.push({ seat, model, kinds: { implementation: verdicts }, pooled: verdicts });
}

function chooser(): ModelChooser {
  const price = (_seat: string, model: string) =>
    prices[model] === undefined ? undefined : { input: prices[model]!, output: prices[model]! };
  const seats = { list: () => SEATS };
  const limits = new OwnerLimits({
    settings: { mode: "auto", pins: [], exclude: [], probesPerDay: 3 },
    seats,
    configuredSpecs: [],
    price,
  });
  return new ModelChooser({
    limits,
    seats,
    served: (seat) => (listed[seat] ?? []).map((id) => ({ id })),
    roster,
    records: () => records,
    price,
    facts: () => undefined,
    available: (seat) => !down.has(seat),
    weights: () => ROUTING_PRESETS.balanced,
    now: () => 2,
  });
}

const providers: PickedProviders = { buildPickedProvider: () => null };
const chat = (selector: ModelSelector, seat: string, model: string): string | undefined =>
  withSelectionConversation({ chatId: "owner" }, () => {
    const pick = selector.substitute(providers, { kind: "implementation", seat, model })?.pick;
    return pick && `${pick.seat}:${pick.model}`;
  });
const selector = () => new ModelSelector(chooser(), () => {}, () => 2);

describe("a held choice", () => {
  /** A paid pick made while the free seat was down. */
  function held(): ModelSelector {
    passed("beta", "harbor-next");
    proven("beta", "harbor-next", 9, 9);
    down.add("alpha");
    const chosen = selector();
    expect(chat(chosen, "beta", "harbor-chat")).toBe("beta:harbor-next");
    return chosen;
  }

  it("is kept while the limits still allow it", () => {
    const chosen = held();
    expect(chat(chosen, "beta", "harbor-chat")).toBe("beta:harbor-next");
  });

  it("ends when the free seat is back", () => {
    const chosen = held();
    down.clear();
    expect(chat(chosen, "alpha", "base-free")).toBeUndefined();
  });

  it("outlives a cooldown of its seat", () => {
    const chosen = held();
    down.add("beta");
    expect(chat(chosen, "beta", "harbor-chat")).toBe("beta:harbor-next");
    down.delete("beta");
    expect(chat(chosen, "beta", "harbor-chat")).toBe("beta:harbor-next");
  });

  it("ends when its price goes above the ceiling", () => {
    const chosen = held();
    prices["harbor-next"] = 500;
    expect(chat(chosen, "beta", "harbor-chat")).toBeUndefined();
  });

  it("ends when the account stops listing it", () => {
    const chosen = held();
    relist("beta", ["harbor-chat"]);
    expect(chat(chosen, "beta", "harbor-chat")).toBeUndefined();
  });

  it("of 'no change' ends when the current model leaves the account's list", () => {
    passed("beta", "harbor-next");
    down.add("alpha");
    const chosen = selector();
    expect(chat(chosen, "beta", "harbor-chat")).toBeUndefined();
    relist("beta", ["harbor-next"]);
    expect(chat(chosen, "beta", "harbor-chat")).toBe("beta:harbor-next");
  });
});

describe("a current model the account no longer serves", () => {
  const ask: ChoiceRequest = { kind: "implementation", role: "worker", baseline: { seat: "beta", model: "harbor-chat" } };
  const picked = (request: Partial<ChoiceRequest> = {}) => chooser().choose({ ...ask, ...request });

  it("is left for a passed model with no record", () => {
    passed("beta", "harbor-next");
    down.add("alpha");
    expect(picked()).toBeUndefined();
    relist("beta", ["harbor-next"]);
    expect(picked()).toMatchObject({ model: "harbor-next", why: expect.stringContaining("no longer on the seat's list") });
  });

  it("is left for a dearer model on a cheap tier rather than asked again", () => {
    prices["harbor-chat"] = 1;
    prices["harbor-next"] = 1.5;
    SEATS.push({ seat: "gamma", configuredModel: "dear" });
    listed.gamma = [];
    prices.dear = 9;
    passed("beta", "harbor-next");
    down.add("alpha");
    down.add("gamma");
    relist("beta", ["harbor-next"]);
    try {
      expect(picked({ tier: "cheap" })?.model).toBe("harbor-next");
    } finally {
      SEATS.pop();
    }
  });

  it("is left for a listed model, never for one measured weak while another is there", () => {
    passed("beta", "harbor-next");
    passed("beta", "harbor-weak");
    prices["harbor-weak"] = 1;
    proven("beta", "harbor-weak", 0, 6);
    down.add("alpha");
    relist("beta", ["harbor-next", "harbor-weak"]);
    expect(picked()?.model).toBe("harbor-next");
  });

  it("is not one the list never named, as with an alias of a dated id", () => {
    passed("beta", "harbor-next");
    relist("beta", ["harbor-chat-0801", "harbor-next"]);
    down.add("alpha");
    expect(picked()).toBeDefined();
    roster.close();
    roster = new ModelRoster(":memory:");
    relist("beta", ["harbor-chat-0801"]);
    passed("beta", "harbor-next");
    expect(picked()).toBeUndefined();
  });

  it("does not count as a live free seat", () => {
    passed("beta", "harbor-next");
    relist("alpha", ["other-free"]);
    expect(picked({ baseline: { seat: "alpha", model: "base-free" } })).toBeDefined();
  });
});
