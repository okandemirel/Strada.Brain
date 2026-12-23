import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { PROBE_ARGUMENTS, PROBE_CSHARP, PROBE_SUMMARY } from "../../../tests/helpers/probe-endpoint.js";
import { UnifiedBudgetManager } from "../../../budget/unified-budget-manager.js";
import { DaemonStorage } from "../../../daemon/daemon-storage.js";
import { createLogger } from "../../../utils/logger.js";
import type { ModelSelectionConfig } from "../../../config/model-selection-settings.js";
import type { IAIProvider } from "../provider.interface.js";
import type { ProviderResponse, ServedModel } from "../provider-core.interface.js";
import { DAY_MS, ModelRoster } from "./model-roster.js";
import { ProbeScheduler, type ProbeSchedulerDeps } from "./probe-scheduler.js";

const dir = mkdtempSync(join(tmpdir(), "probe-scheduler-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));

type Behaviour = "passes" | "429" | "cut off";

const reply = (text: string, extra: Partial<ProviderResponse> = {}): ProviderResponse => ({
  text,
  toolCalls: [],
  stopReason: "end_turn",
  usage: { inputTokens: 1, outputTokens: 1, totalTokens: 2 },
  ...extra,
});

/** A provider object that answers the probe's five calls in order. */
function fakeProvider(behaviour: Behaviour): IAIProvider {
  const answers = [
    reply("ready"),
    reply("", { toolCalls: [{ id: "1", name: "record_greenhouse_reading", input: PROBE_ARGUMENTS as never }], stopReason: "tool_use" }),
    reply("Recorded."),
    reply(PROBE_SUMMARY),
    reply(PROBE_CSHARP),
  ];
  return {
    name: "fake",
    capabilities: { maxTokens: 8_192, structuredOutput: true },
    chat: async () => {
      if (behaviour === "429") throw new Error("fake API error 429: rate limit reached");
      if (behaviour === "cut off") return reply("so", { stopReason: "max_tokens" });
      return answers.shift()!;
    },
  } as unknown as IAIProvider;
}

interface Setup {
  readonly lists: Record<string, ServedModel[]>;
  readonly behaviour?: (model: string) => Behaviour;
  readonly settings?: Partial<ModelSelectionConfig>;
  readonly budget?: ProbeSchedulerDeps["budget"] | null;
  readonly specs?: string[];
}

const configuredModel: Record<string, string> = { alpha: "incumbent", beta: "other-incumbent" };
/** $ per million, both directions; a "-free" id is 0, "unpriced" is unknown. */
const PRICES: Record<string, number> = { incumbent: 4, "other-incumbent": 1, cheap: 1, dear: 9, "tier-model": 20, newer: 1, older: 1, "paid-new": 2 };

/** The owner runs a free model himself, so found ones may be probed. */
const OWN_FREE = ["alpha:own-free", "beta:own-free"];

function setup({ lists, behaviour = () => "passes", settings, budget, specs = OWN_FREE }: Setup) {
  let now = 10 * DAY_MS;
  const probed: string[] = [];
  const roster = new ModelRoster(":memory:");
  const scheduler = new ProbeScheduler({
    catalog: { getProviderModels: (seat) => lists[seat] ?? [], onRefresh: () => () => {} },
    roster,
    settings: { mode: "auto", pins: [], exclude: [], probesPerDay: 3, ...settings },
    seats: {
      list: () => Object.keys(lists).map((seat) => ({ seat, configuredModel: configuredModel[seat] ?? "incumbent" })),
      sendsSchema: () => true,
      create: (_seat, model) => {
        probed.push(model);
        return fakeProvider(behaviour(model));
      },
    },
    configuredSpecs: specs,
    price: (_seat, model) => {
      if (model.endsWith("-free")) return { input: 0, output: 0 };
      const price = PRICES[model];
      return price === undefined ? undefined : { input: price, output: price };
    },
    budget: budget === null ? undefined : budget ?? { canSpend: () => true },
    now: () => now,
  });
  return { scheduler, roster, probed, advance: (ms: number) => (now += ms) };
}

const models = (...ids: string[]): ServedModel[] => ids.map((id) => ({ id }));

describe("who is probed", () => {
  it("probes only models inside the owner's limits, and says why not for the rest", async () => {
    const { scheduler, probed } = setup({
      lists: { alpha: [...models("incumbent", "cheap", "dear", "unpriced", "banned-free", "tts-1-free"), { id: "draw-free", type: "image" }] },
      settings: { exclude: ["banned*"], probesPerDay: 100 },
      specs: [],
    });
    await scheduler.runOnce();

    expect(probed).toEqual(["cheap"]);
    expect(Object.fromEntries(scheduler.view().candidates.map((c) => [c.model, c.reason ?? c.state]))).toEqual({
      incumbent: "configured",
      cheap: "passed",
      dear: "price above the ceiling",
      unpriced: "price unknown",
      "banned-free": "excluded by MODEL_EXCLUDE",
      "tts-1-free": "not a chat model",
      "draw-free": "not a chat model",
    });
    expect(scheduler.view()).toMatchObject({ priceCeiling: 4, ceilingFrom: "configured models" });
  });

  it("takes the ceiling from the dearest configured model, tiers included, or from the setting", () => {
    const lists = { alpha: models("incumbent"), beta: models("other-incumbent") };
    expect(setup({ lists }).scheduler.ceiling().value).toBe(4);
    expect(setup({ lists, specs: ["beta:tier-model", "gamma:dear"] }).scheduler.ceiling().value).toBe(20);
    expect(setup({ lists, settings: { priceCeiling: 2 } }).scheduler.ceiling()).toEqual({ value: 2, from: "MODEL_PRICE_CEILING" });
    expect(setup({ lists: {} }).scheduler.ceiling().value).toBe(0);
  });

  it("calls no other model on a pinned seat", async () => {
    const { scheduler, probed } = setup({
      lists: { alpha: models("cheap", "a-free"), beta: models("b-free") },
      settings: { pins: [{ seat: "alpha", model: "incumbent" }] },
    });
    await scheduler.runOnce();
    expect(probed).toEqual(["b-free"]);
  });

  it("probes never-tried models first, free before paid and newest first", async () => {
    const { scheduler, probed } = setup({
      lists: { alpha: [{ id: "older", createdAt: 1 }, { id: "newer", createdAt: 2 }, { id: "a-free", createdAt: 0 }] },
      settings: { probesPerDay: 100 },
    });
    await scheduler.runOnce();
    expect(probed).toEqual(["a-free", "newer", "older"]);
  });

  it("is not held by three free models that always answer 429", async () => {
    const { scheduler, roster, probed, advance } = setup({
      lists: { alpha: models("one-free", "two-free", "three-free", "paid-new") },
      behaviour: (model) => (model.endsWith("-free") ? "429" : "passes"),
    });
    await scheduler.runOnce();
    expect(probed).toEqual(["one-free", "two-free", "three-free"]);

    advance(DAY_MS);
    await scheduler.runOnce();
    expect(probed[3]).toBe("paid-new");
    expect(roster.get("alpha", "paid-new")?.state).toBe("passed");
    expect(probed).toHaveLength(6);
  });

  it("starts at most MODEL_PROBES_PER_DAY probes in a day, and none when it is 0", async () => {
    const lists = { alpha: models("one-free", "two-free", "three-free", "four-free") };
    const run = setup({ lists, settings: { probesPerDay: 2 } });
    await run.scheduler.runOnce();
    await run.scheduler.runOnce();
    expect(run.probed).toHaveLength(2);

    const none = setup({ lists, settings: { probesPerDay: 0 } });
    await none.scheduler.runOnce();
    expect(none.probed).toEqual([]);
    expect(none.roster.list()).toHaveLength(4);
  });
});

describe("results", () => {
  it("rejects a model that keeps stopping at max_tokens, for 30 days", async () => {
    const { scheduler, roster, probed, advance } = setup({
      lists: { alpha: models("long-free") },
      behaviour: () => "cut off",
    });
    await scheduler.runOnce();
    expect(roster.get("alpha", "long-free")).toMatchObject({ state: "rejected", failedCheck: "answers" });

    advance(30 * DAY_MS - 1);
    await scheduler.runOnce();
    expect(probed).toHaveLength(1);
    advance(1);
    await scheduler.runOnce();
    expect(probed).toHaveLength(2);
  });

  it("writes a roster row for a failed probe", async () => {
    const { scheduler, roster } = setup({ lists: { alpha: models("one-free") }, behaviour: () => "429" });
    await scheduler.runOnce();
    expect(roster.get("alpha", "one-free")).toMatchObject({ state: "unmeasured", reason: expect.stringContaining("429") });
  });
});

describe("the budget gate", () => {
  const lists = { alpha: models("paid-new", "a-free") };

  it("starts no paid call once the wall is reached, while free models are still probed", async () => {
    const canSpend = vi.fn(() => false);
    const { scheduler, roster, probed } = setup({ lists, budget: { canSpend } });
    await scheduler.runOnce();
    expect(probed).toEqual(["a-free", "paid-new"]);
    expect(canSpend.mock.calls.every((call) => call[1 as never] === "daemon")).toBe(true);
    // Refused: not an attempt and no verdict.
    expect(roster.get("alpha", "paid-new")).toMatchObject({ state: "found", attempts: 0 });
    expect(roster.attemptsSince(0)).toBe(1);
  });

  it("probes no paid model without a budget manager", async () => {
    const { scheduler, roster } = setup({ lists, budget: null });
    await scheduler.runOnce();
    expect(roster.get("alpha", "paid-new")).toMatchObject({ state: "found", attempts: 0 });
    expect(roster.get("alpha", "a-free")?.state).toBe("passed");
  });

  it.each([
    ["daily", { dailyLimitUsd: 1 }],
    ["daemon", { subLimits: { daemonDailyUsd: 1, agentDefaultUsd: 0, verificationPct: 0.15 } }],
  ])("sends nothing for a paid model once the %s wall of the real budget manager is reached", async (wall, limits) => {
    const storage = new DaemonStorage(join(dir, `${wall}.db`));
    storage.initialize();
    storage.migrateBudgetSource();
    try {
      const budget = new UnifiedBudgetManager(storage, { emit: () => {} }, {});
      budget.updateConfig(limits);
      budget.recordCost(1, "daemon", {});
      const { scheduler, roster, probed } = setup({ lists, budget });
      await scheduler.runOnce();
      // The fake provider answers in order, so a paid probe that called it would have a verdict.
      expect(probed).toEqual(["a-free", "paid-new"]);
      expect(roster.get("alpha", "a-free")?.state).toBe("passed");
      expect(roster.get("alpha", "paid-new")).toMatchObject({ state: "found", attempts: 0 });
    } finally {
      storage.close();
    }
  });

  it("gives no verdict when the wall is reached part way", async () => {
    let calls = 0;
    const { scheduler, roster } = setup({
      lists: { alpha: models("paid-new") },
      budget: { canSpend: () => ++calls <= 2 },
    });
    await scheduler.runOnce();
    expect(roster.get("alpha", "paid-new")).toMatchObject({ state: "found", attempts: 1, nextAttemptAt: undefined });
  });
});

describe("what an operator reads", () => {
  it("shows the pins, the owner's model a list does not name, and a bench", () => {
    const { scheduler, roster } = setup({
      lists: { alpha: models("cheap"), beta: [] },
      settings: { pins: [{ seat: "alpha", model: "incumbent" }] },
    });
    roster.sync("alpha", ["cheap", "incumbent"], 1);
    roster.sync("alpha", ["cheap"], 2);
    const until = roster.bench("alpha", "cheap", DAY_MS, "refused", 10 * DAY_MS);

    const view = scheduler.view();

    expect(view.pins).toEqual(["alpha:incumbent"]);
    // Offered though unlisted, so it is not also reported as gone.
    expect(view.candidates.filter((c) => c.model === "incumbent")).toEqual([
      { seat: "alpha", model: "incumbent", state: "configured", price: 4, reason: "not on the seat's list" },
    ]);
    expect(view.candidates).toContainEqual(
      { seat: "beta", model: "other-incumbent", state: "configured", price: 1, reason: "the seat's list was never read" },
    );
    expect(view.candidates.find((c) => c.model === "cheap")).toMatchObject({ benchedUntil: until });
  });
});
