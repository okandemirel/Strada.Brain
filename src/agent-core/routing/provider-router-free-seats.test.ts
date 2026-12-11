/**
 * Free seats first in ProviderRouter (task #101).
 *
 * With two free seats and one paid seat, the router's diversity weight sent
 * turns to the paid seat while both free seats were healthy. The rule: while a
 * free seat is live, resolve() never picks a paid seat, and resolveRanked()
 * keeps paid seats only at the tail of the fallback chain it orders. The paid
 * seat is chosen only when every free seat is measured unavailable, and that
 * switch writes one log line, not one per turn.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ProviderRouter, type ProviderManagerRef } from "./provider-router.js";
import type { TaskClassification, TaskType } from "./routing-types.js";
import { ProviderHealthRegistry } from "../../agents/providers/provider-health.js";

const log = vi.hoisted(() => ({ info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() }));
vi.mock("../../utils/logger.js", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../utils/logger.js")>()),
  getLoggerSafe: () => log,
}));

const PAID_SWITCH = "Free seats unavailable — routing to paid seats";

const CAPABILITIES = {
  maxTokens: 8192, streaming: true, structuredStreaming: false, toolCalling: true, vision: false,
  systemPrompt: true, contextWindow: 128_000, thinkingSupported: true, specialFeatures: [],
};

// The paid seat is listed first so it wins every tie; a second paid seat with
// a strong profile (claude) competes on capability. Invented model ids.
const SEATS = [
  { name: "opencode2", label: "Paid seat", defaultModel: "gamma-pro", capabilities: CAPABILITIES },
  { name: "claude", label: "Claude", defaultModel: "claude-sonnet-4-6-20250514", capabilities: CAPABILITIES },
  { name: "opencode", label: "Free seat A", defaultModel: "alpha-coder-free", capabilities: CAPABILITIES },
  { name: "opencode3", label: "Free seat B", defaultModel: "beta-chat-free", capabilities: CAPABILITIES },
];
const PAID = new Set(["opencode2", "claude"]);

function manager(seats = SEATS): ProviderManagerRef {
  return {
    listAvailable: () => seats.map(({ capabilities: _c, ...seat }) => seat),
    listExecutionCandidates: () => seats.map((seat) => ({ ...seat })),
    isAvailable: (name) => seats.some((seat) => seat.name === name),
  };
}

const TASK_TYPES: TaskType[] = [
  "planning", "code-generation", "code-review", "simple-question", "conversational",
  "analysis", "refactoring", "destructive-operation", "debugging",
];
const PHASES = [undefined, "planning", "executing", "reflecting", "completion-review"];

function task(type: TaskType): TaskClassification {
  return { type, complexity: "complex", criticality: "high" };
}

function warnings(): number {
  return log.warn.mock.calls.filter(([text]) => text === PAID_SWITCH).length;
}

afterEach(() => {
  vi.clearAllMocks();
});

describe("ProviderRouter — free seats first", () => {
  for (const preset of ["balanced", "performance", "budget"] as const) {
    it(`never picks a paid seat while a free seat is live (${preset}, every task type and phase, 10 turns each)`, () => {
      const router = new ProviderRouter(manager(), preset);
      const picked = new Set<string>();
      for (const type of TASK_TYPES) {
        for (const phase of PHASES) {
          for (let turn = 0; turn < 10; turn++) picked.add(router.resolve(task(type), phase).provider);
        }
      }
      expect([...picked].filter((name) => PAID.has(name))).toEqual([]);
      expect(warnings()).toBe(0);
    });
  }

  it("still spreads turns between the free seats on reflection", () => {
    const router = new ProviderRouter(manager(), "balanced");
    const first = router.resolve(task("code-generation")).provider;
    const reflect = router.resolve(task("code-generation"), "reflecting").provider;
    expect(new Set([first, reflect])).toEqual(new Set(["opencode", "opencode3"]));
  });

  it("orders the fallback chain free seats first, with the paid seats kept at its tail", () => {
    const router = new ProviderRouter(manager(), "performance");
    const ranked = router.resolveRanked(task("planning"));
    expect(ranked.slice(0, 2).sort()).toEqual(["opencode", "opencode3"]);
    expect(ranked.slice(2).sort()).toEqual(["claude", "opencode2"]);
  });

  it("keeps the paid seat for the tail when one free seat is the only live candidate", () => {
    const router = new ProviderRouter(manager(), "performance", {
      providerHealth: { isAvailable: (name) => name !== "opencode3" },
    });
    const decision = router.resolve(task("planning"));
    expect(decision.provider).toBe("opencode");
    expect(decision.reason).toMatch(/paid seats held back while a free seat is live/);
    expect(router.resolveRanked(task("planning"))[0]).toBe("opencode");
  });

  it("opens a paid seat only when every free seat is benched, and logs the switch once", () => {
    const router = new ProviderRouter(manager(), "balanced", {
      providerHealth: { isAvailable: (name) => PAID.has(name) },
    });
    for (let turn = 0; turn < 10; turn++) {
      const decision = router.resolve(task("code-generation"), "executing");
      expect(PAID.has(decision.provider)).toBe(true);
      expect(decision.reason).toMatch(/every free seat is benched/);
    }
    router.resolveRanked(task("code-generation"));
    expect(warnings()).toBe(1);
    const [, meta] = log.warn.mock.calls.find(([text]) => text === PAID_SWITCH)!;
    expect(meta).toMatchObject({
      component: "provider-router",
      freeSeats: ["opencode:alpha-coder-free", "opencode3:beta-chat-free"],
    });
  });

  it("keeps the paid seats closed without a health source, and with a registry that recorded nothing", () => {
    const registry = new ProviderHealthRegistry();
    for (const router of [
      new ProviderRouter(manager(), "performance"),
      new ProviderRouter(manager(), "performance", { providerHealth: registry }),
    ]) {
      expect(PAID.has(router.resolve(task("planning")).provider)).toBe(false);
    }

    const measured = new ProviderRouter(manager(), "performance", { providerHealth: registry });
    registry.recordFreeTierExhausted("opencode", "429 free tier exhausted");
    registry.recordQuotaExhausted("opencode3", "quota exceeded");
    expect(PAID.has(measured.resolve(task("planning")).provider)).toBe(true);
    expect(warnings()).toBe(1);
  });

  it("leaves a pool with no free seat to scoring, with no log line", () => {
    const paidOnly = SEATS.filter((seat) => PAID.has(seat.name));
    const router = new ProviderRouter(manager(paidOnly), "balanced");
    const first = router.resolve(task("code-generation")).provider;
    const reflect = router.resolve(task("code-generation"), "reflecting").provider;
    expect(first).not.toBe(reflect);
    expect(router.resolveRanked(task("planning")).sort()).toEqual(["claude", "opencode2"]);
    expect(log.warn).not.toHaveBeenCalled();
  });
});
