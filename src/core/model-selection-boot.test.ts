import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { createProvider } from "../agents/providers/provider-registry.js";
import { ModelRoster } from "../agents/providers/selection/model-roster.js";
import { createLogger, getLoggerSafe } from "../utils/logger.js";
import { startModelSelection, type ModelSelectionParams } from "./model-selection-boot.js";

const dir = mkdtempSync(join(tmpdir(), "model-selection-boot-"));
beforeAll(() => {
  createLogger("error", join(dir, "test.log"));
});
afterAll(() => rmSync(dir, { recursive: true, force: true }));

const MODEL = "claude-unlisted-9";

function boot(mode: "auto" | "off", name: string) {
  const create = vi.fn(() => null);
  const onRefresh = vi.fn(() => () => {});
  const dbPath = join(dir, name, "model-intelligence.db");
  // What an earlier probe established about an OpenCode model.
  const earlier = new ModelRoster(join(dir, name, "model-roster.db"));
  earlier.sync("opencode", ["probed-free"], 0);
  earlier.record("opencode", "probed-free", { state: "passed", responseFormat: true }, 1);
  earlier.close();

  const running = startModelSelection({
    config: {
      modelSelection: { mode, pins: [], exclude: [], probesPerDay: 3 },
      modelIntelligence: { dbPath },
      delegation: { tiers: {} },
    },
    served: {
      catalog: {
        onRefresh,
        getProviderModels: (seat: string) => seat === "claude"
          ? [{ id: MODEL, maxOutput: 64_000 }]
          : [{ id: "new-free" }],
      },
      seats: {
        list: () => [{ seat: "claude", configuredModel: MODEL }, { seat: "opencode", configuredModel: "base-free" }],
        blocked: () => undefined,
        sendsSchema: () => true,
        create,
      },
    },
    budget: undefined,
    modelIntelligence: undefined,
    logger: getLoggerSafe(),
  } as unknown as ModelSelectionParams)!;
  return { running, create, onRefresh };
}

const takesResponseFormat = (): boolean | undefined =>
  createProvider({ name: "opencode", model: "probed-free", apiKey: "test-key" }).capabilities.structuredOutput;
const claudeCap = (): number =>
  createProvider({ name: "claude", model: MODEL, apiKey: "test-key" }).capabilities.maxTokens;

describe("starting model selection", () => {
  it("probes, sends what probes established and lays the list's cap over a guess", () => {
    const { running, create } = boot("auto", "auto");
    try {
      expect(create).toHaveBeenCalledWith("opencode", "new-free");
      expect(takesResponseFormat()).toBe(true);
      expect(claudeCap()).toBe(64_000);
    } finally {
      running.stop();
      running.stop();
    }
    expect(takesResponseFormat()).toBeFalsy();
    expect(claudeCap()).toBeLessThan(64_000);
  });

  it("with MODEL_SELECTION=off makes no probe call and changes no choice of request field", () => {
    const { running, create, onRefresh } = boot("off", "off");
    try {
      expect(create).not.toHaveBeenCalled();
      expect(onRefresh).not.toHaveBeenCalled();
      expect(takesResponseFormat()).toBeFalsy();
      // A stated limit is a fact, not a choice.
      expect(claudeCap()).toBe(64_000);
    } finally {
      running.stop();
    }
  });
});
