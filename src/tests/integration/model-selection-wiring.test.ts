/**
 * The construction site of model selection: the REAL bootstrap() runs every
 * stage (golden-run harness), and what it hands the probe scheduler is read.
 */

import { describe, it, expect, vi } from "vitest";

const seen = vi.hoisted(() => ({
  schedulers: [] as Array<{ budget?: unknown; catalog: unknown }>,
  budgets: [] as unknown[],
}));

vi.mock("../../agents/providers/selection/probe-scheduler.js", async (original) => {
  const actual = await original<typeof import("../../agents/providers/selection/probe-scheduler.js")>();
  class Recorded extends actual.ProbeScheduler {
    constructor(...args: ConstructorParameters<typeof actual.ProbeScheduler>) {
      super(...args);
      seen.schedulers.push(args[0]);
    }
  }
  return { ...actual, ProbeScheduler: Recorded };
});
vi.mock("../../budget/unified-budget-manager.js", async (original) => {
  const actual = await original<typeof import("../../budget/unified-budget-manager.js")>();
  class Recorded extends actual.UnifiedBudgetManager {
    constructor(...args: ConstructorParameters<typeof actual.UnifiedBudgetManager>) {
      super(...args);
      seen.budgets.push(this);
    }
  }
  return { ...actual, UnifiedBudgetManager: Recorded };
});
vi.mock("../../agents/providers/provider-registry.js", async (original) =>
  (await import("../helpers/golden-run-edges.js")).scriptedProviderRegistry(original));
vi.mock("../../core/bootstrap-channels.js", async (original) =>
  (await import("../helpers/golden-run-edges.js")).scriptedChannels(original));
vi.mock("../../vault/framework-vault-targets.js", async (original) =>
  (await import("../helpers/golden-run-edges.js")).noFrameworkVaultTargets(original));

import { ProviderModelCatalog } from "../../agents/providers/provider-model-catalog.js";
import { readRosterView } from "../../agents/providers/selection/roster-view.js";
import { GOLDEN_RUN_TIMEOUT_MS, runGolden } from "../helpers/golden-run-harness.js";

describe("bootstrap wires model selection", () => {
  it("hands the scheduler the shared budget manager and the served catalog, and stops it at shutdown", { timeout: GOLDEN_RUN_TIMEOUT_MS }, async () => {
    const created = vi.spyOn(ProviderModelCatalog, "create");
    const run = await runGolden({ name: "model-selection", request: "hello", script: [], settled: () => true });

    expect(seen.budgets).toHaveLength(1);
    expect(created).toHaveBeenCalledTimes(1);
    expect(seen.schedulers).toHaveLength(1);
    expect(seen.schedulers[0]!.budget).toBe(seen.budgets[0]);
    expect(seen.schedulers[0]!.catalog).toBe(await created.mock.results[0]!.value);
    expect(JSON.stringify(run.logged)).toContain("Model selection");
    // Shutdown removed the dashboard reader.
    expect(readRosterView()).toBeUndefined();
  });
});
