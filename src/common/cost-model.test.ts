/**
 * isFreeSeat: the one answer routing reads to tell a free seat from a paid one
 * (task #101). It must agree with what the cost ledger prices at $0 and must
 * never call a seat free whose price is unknown.
 */
import { describe, expect, it, vi } from "vitest";

const warnSpy = vi.hoisted(() => vi.fn());
vi.mock("../utils/logger.js", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../utils/logger.js")>()),
  getLoggerSafe: () => ({ info: vi.fn(), warn: warnSpy, error: vi.fn(), debug: vi.fn() }),
}));

import {
  estimateCost,
  getUnpricedProvidersSeen,
  isFreeSeat,
  markProviderFlatFee,
  PROVIDER_COSTS,
} from "./cost-model.js";

describe("isFreeSeat", () => {
  it("calls a model whose id ends in -free or :free free, on any provider", () => {
    expect(isFreeSeat("opencode", "alpha-coder-free")).toBe(true);
    expect(isFreeSeat("opencode3", "Beta-Chat-FREE")).toBe(true);
    expect(isFreeSeat("openrouter", "vendor/model:free")).toBe(true);
  });

  it("calls a priced model on a priced provider paid", () => {
    expect(isFreeSeat("opencode2", "gamma-pro")).toBe(false);
    expect(isFreeSeat("claude", "claude-sonnet-4-6")).toBe(false);
    expect(isFreeSeat("opencode", "free-but-not-a-suffix")).toBe(false);
  });

  it("calls a provider whose table rate is 0 free, as the ledger prices it", () => {
    expect(isFreeSeat("ollama", "llama3.3")).toBe(true);
    expect(estimateCost(1_000, 1_000, "ollama", "llama3.3")).toBe(0);
  });

  it("follows a provider marked flat-fee at bootstrap", () => {
    const name = "flat-fee-seat-under-test";
    PROVIDER_COSTS[name] = { input: 1, output: 2 };
    try {
      expect(isFreeSeat(name)).toBe(false);
      markProviderFlatFee(name);
      expect(isFreeSeat(name)).toBe(true);
    } finally {
      delete PROVIDER_COSTS[name];
    }
  });

  it("never calls an unpriced provider free, and asking neither warns nor reports it as spent", () => {
    expect(isFreeSeat("provider-nobody-priced", "some-model")).toBe(false);
    expect(warnSpy).not.toHaveBeenCalled();
    expect(getUnpricedProvidersSeen()).not.toContain("provider-nobody-priced");
  });
});
