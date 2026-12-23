/**
 * Boot wiring of model selection: the roster, what it and the served lists tell
 * the providers about request shapes, the probe scheduler, the verdicts on the
 * work each model does and the dashboard view.
 */

import { dirname, join } from "node:path";
import type * as winston from "winston";
import type { ProviderRouter } from "../agent-core/routing/provider-router.js";
import { ROUTING_PRESETS } from "../agent-core/routing/routing-presets.js";
import type { ModelIntelligenceService } from "../agents/providers/model-intelligence.js";
import { ProviderHealthRegistry } from "../agents/providers/provider-health.js";
import { installModelBenches, rosterBenches } from "../agents/providers/selection/chain-model-failure.js";
import { feedModelId } from "../agents/providers/selection/model-facts.js";
import { ModelRoster } from "../agents/providers/selection/model-roster.js";
import { ModelChooser } from "../agents/providers/selection/model-chooser.js";
import { installModelSelector, ModelSelector } from "../agents/providers/selection/model-selector.js";
import { installProbedShape, installServedLimits, statedFacts } from "../agents/providers/selection/model-shape.js";
import { ProbeScheduler } from "../agents/providers/selection/probe-scheduler.js";
import { installModelVerdicts, ModelVerdicts } from "../agents/providers/selection/model-verdicts.js";
import { installRosterView, withRecords } from "../agents/providers/selection/roster-view.js";
import { seatPrice } from "../agents/providers/selection/seat-price.js";
import type { UnifiedBudgetManager } from "../budget/unified-budget-manager.js";
import type { Config } from "../config/config.js";
import type { ProviderInitResult } from "./bootstrap-stages/bootstrap-stages-types.js";

export interface ModelSelectionParams {
  readonly config: Config;
  /** The served catalog and the seats, from provider initialization. */
  readonly served: ProviderInitResult["served"];
  readonly budget: UnifiedBudgetManager | undefined;
  readonly modelIntelligence: ModelIntelligenceService | undefined;
  readonly logger: winston.Logger;
  /** The router: its preset weighs two measured candidates, its view shows a substitution. */
  readonly router?: Pick<ProviderRouter, "getWeights" | "recordDecision">;
}

/** Returns what shutdown must stop; undefined when there is nothing to wire or the roster cannot be opened. */
export function startModelSelection(params: ModelSelectionParams): { stop(): void } | undefined {
  const { config, served, budget, modelIntelligence, logger, router } = params;
  const settings = config.modelSelection;
  if (!settings || !served) return undefined;
  const { catalog, seats } = served;

  let roster: ModelRoster;
  try {
    roster = new ModelRoster(join(dirname(config.modelIntelligence.dbPath), "model-roster.db"));
  } catch (error) {
    logger.warn("Model selection is off: the roster cannot be opened", {
      error: error instanceof Error ? error.message : String(error),
    });
    return undefined;
  }

  const listed = (seat: string, model: string) =>
    catalog.getProviderModels(seat).find((entry) => entry.id === feedModelId(seat, model) || entry.id === model);
  // Without the feeds only what is free by rule has a price.
  const price = (seat: string, model: string) => modelIntelligence
    ? modelIntelligence.getSeatPrice(seat, model)
    : seatPrice(seat, model, { get: () => undefined }, new Map());
  const writer = config.campaign?.acceptanceWriter;
  const scheduler = new ProbeScheduler({
    catalog,
    roster,
    settings,
    seats,
    configuredSpecs: [
      ...Object.values(config.delegation?.tiers ?? {}),
      writer?.model ? `${writer.provider}:${writer.model}` : undefined,
    ].filter((spec): spec is string => typeof spec === "string"),
    price,
    releaseDate: (seat, model) => statedFacts(seat, model)?.releaseDate,
    budget,
    now: Date.now,
  });

  const benches = installModelBenches(rosterBenches(roster, Date.now, (seat) => void catalog.refresh({ seat })));
  // Kept with selection off too: a verdict is a measurement, not a choice.
  const verdicts = new ModelVerdicts(roster, (seat) => seats.list().some((entry) => entry.seat === seat), Date.now);
  const uninstall = [
    benches,
    installModelVerdicts(verdicts),
    installRosterView(() => withRecords(scheduler.view(), verdicts.records())),
    // A shape fact, not a choice: it holds with selection off too.
    installServedLimits((seat, model) => {
      const entry = listed(seat, model);
      return entry && { contextWindow: entry.contextWindow, maxOutputTokens: entry.maxOutput };
    }),
  ];
  const ceiling = scheduler.ceiling();
  logger.info("Model selection", {
    mode: settings.mode,
    priceCeiling: ceiling.value,
    ceilingFrom: ceiling.from,
    probesPerDay: settings.probesPerDay,
    pins: settings.pins.map((pin) => `${pin.seat}:${pin.model}`),
    exclude: settings.exclude,
    undoModelPin: "/model reset",
  });
  if (settings.mode === "auto") {
    uninstall.push(installProbedShape(
      (seat, model) => roster.responseFormat(seat, model),
      (seat, model) => roster.setResponseFormat(seat, model, false),
    ));
    scheduler.start();
    const chooser = new ModelChooser({
      limits: scheduler.limits,
      seats,
      served: (seat) => catalog.getProviderModels(seat),
      roster,
      records: () => verdicts.records(),
      price,
      facts: statedFacts,
      available: (seat) => ProviderHealthRegistry.getInstance().isAvailable(seat),
      weights: () => router?.getWeights() ?? ROUTING_PRESETS.balanced,
      now: Date.now,
    });
    uninstall.push(installModelSelector(
      new ModelSelector(chooser, (decision) => router?.recordDecision(decision), Date.now),
    ));
  }

  let stopped = false;
  return {
    stop: () => {
      if (stopped) return;
      stopped = true;
      scheduler.stop();
      for (const remove of uninstall) remove();
      roster.close();
    },
  };
}
