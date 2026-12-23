/**
 * A call is priced by the seat that serves it and the exact model (design
 * sections 2 and 3). Driven through the real service, fed by local fixtures,
 * and read back through the cost model every ledger uses.
 */

import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { markProviderFlatFee, resolveCostRates } from "../../../common/cost-model.js";
import { ModelIntelligenceService } from "../model-intelligence.js";
import { getProviderIntelligenceSnapshot } from "../provider-knowledge.js";
import { createProvider } from "../provider-registry.js";
import { OPENCODE_GO_BASE_URL, OPENCODE_ZEN_BASE_URL } from "../opencode.js";
import { fakeKey } from "../../../tests/helpers/fake-key.js";

vi.mock("../../../utils/logger.js", () => {
  const logger = { info: vi.fn(), warn: vi.fn(), error: vi.fn(), debug: vi.fn() };
  return { getLogger: () => logger, getLoggerSafe: () => logger };
});

const priced = (id: string, input: number, output: number) => ({ id, limit: { context: 100_000 }, cost: { input, output } });

const MODELS_DEV = {
  anthropic: { models: { "seed-large": priced("seed-large", 3, 15), "seed-maker-only": priced("seed-maker-only", 3, 15) } },
  opencode: { models: { "seed-large": priced("seed-large", 1, 5) } },
  "opencode-go": { models: { "seed-large": priced("seed-large", 0.5, 2) } },
  google: { models: { "seed-bloom": priced("seed-bloom", 0.3, 2.5) } },
  moonshotai: { models: { "seed-root": priced("seed-root", 0.6, 2.5) } },
};

const mockFetch = vi.fn();
let dir: string;
let service: ModelIntelligenceService;

const opencodeSeat = (baseUrl: string): void => {
  createProvider({ name: "opencode", apiKey: fakeKey("sk-", "seat-price"), baseUrl });
};

beforeEach(async () => {
  dir = mkdtempSync(join(tmpdir(), "strada-seat-price-"));
  mockFetch.mockReset().mockImplementation(async (url: unknown) => {
    if (String(url).includes("models.dev")) return { ok: true, json: async () => MODELS_DEV };
    throw new Error("offline");
  });
  vi.stubGlobal("fetch", mockFetch);
  opencodeSeat(OPENCODE_ZEN_BASE_URL);
  service = new ModelIntelligenceService({ providerSourcesPath: join(dir, "no-sources.json") });
  await service.initialize(join(dir, "models.db"));
});

afterEach(() => {
  service.shutdown();
  vi.unstubAllGlobals();
  rmSync(dir, { recursive: true, force: true });
});

describe("price by seat and model", () => {
  it("a gateway seat takes its own feed provider's row, a direct seat the maker's", () => {
    expect(resolveCostRates("claude", "seed-large")).toEqual({ input: 3, output: 15, source: "model" });
    for (const seat of ["opencode", "opencode2", "OpenCode (Zen/Go)"]) {
      expect(resolveCostRates(seat, "seed-large"), seat).toEqual({ input: 1, output: 5, source: "model" });
    }
  });

  it("an OpenCode seat on the Go endpoint takes the opencode-go row", () => {
    opencodeSeat(OPENCODE_GO_BASE_URL);

    expect(resolveCostRates("opencode", "seed-large")).toMatchObject({ input: 0.5, output: 2 });
    opencodeSeat(OPENCODE_ZEN_BASE_URL);
  });

  it("a provider built without a base URL does not move a Go seat back to Zen", () => {
    opencodeSeat(OPENCODE_GO_BASE_URL);
    createProvider({ name: "opencode", apiKey: fakeKey("sk-", "seat-price") });

    expect(resolveCostRates("opencode", "seed-large")).toMatchObject({ input: 0.5, output: 2 });
    opencodeSeat(OPENCODE_ZEN_BASE_URL);
  });

  it("with no row for the gateway the price is unknown, not the maker's", () => {
    expect(service.getSeatPrice("opencode", "seed-maker-only")).toBeUndefined();
    // Billing keeps the seat's own table rate, and routing reads no price.
    expect(resolveCostRates("opencode", "seed-maker-only")).toEqual({ input: 0.6, output: 3, source: "table" });
    expect(getProviderIntelligenceSnapshot("opencode", "seed-maker-only", service).economics).toEqual({
      inputPricePerMillion: undefined,
      outputPricePerMillion: undefined,
    });
    expect(getProviderIntelligenceSnapshot("opencode", "seed-large", service).economics).toEqual({
      inputPricePerMillion: 1,
      outputPricePerMillion: 5,
    });
  });

  it("a seat the feed spells differently still finds its rows", () => {
    expect(service.getSeatPrice("gemini", "seed-bloom")).toEqual({ input: 0.3, output: 2.5 });
    expect(service.getSeatPrice("kimi", "seed-root")).toEqual({ input: 0.6, output: 2.5 });
  });

  it("a free id is free on any seat, and a declared model no feed lists keeps its hand-written price", () => {
    expect(service.getSeatPrice("opencode", "seed-large-free")).toEqual({ input: 0, output: 0 });
    expect(service.getSeatPrice("opencode2", "qwen3.6-plus")).toEqual({ input: 0.6, output: 3 });
    expect(service.getSeatPrice("claude", "claude-haiku-4-5-20251001")).toEqual({ input: 1, output: 5 });
    expect(service.getSeatPrice("openrouter", "claude-haiku-4-5")).toBeUndefined();
  });

  it("the lookup goes with the service", () => {
    service.shutdown();

    expect(resolveCostRates("claude", "seed-large")).toEqual({ input: 3, output: 15, source: "table" });
    expect(resolveCostRates("kimi", "seed-root")).toEqual({ input: 0.7, output: 1.4, source: "table" });
  });

  // Last: a flat-fee mark lasts for the process.
  it("a flat-fee account costs nothing whatever its model lists at, under its label too", () => {
    markProviderFlatFee("kimi");

    expect(resolveCostRates("kimi", "seed-root")).toMatchObject({ input: 0, output: 0 });
    expect(resolveCostRates("Kimi (Moonshot)", "seed-root")).toMatchObject({ input: 0, output: 0 });
  });
});
