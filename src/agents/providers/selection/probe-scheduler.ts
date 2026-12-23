/**
 * Decides which model is probed next, and runs the probe (design section 5).
 *
 * Only a model that already passes the owner's limits is ever called, at most
 * MODEL_PROBES_PER_DAY models a day, and every paid call is asked of the shared
 * budget first. It reads the served catalog and writes the roster; it makes
 * nothing eligible.
 */

import type { UnifiedBudgetManager } from "../../../budget/unified-budget-manager.js";
import type { ModelRates } from "../../../common/cost-model.js";
import type { ModelSelectionConfig } from "../../../config/model-selection-settings.js";
import { getLoggerSafe } from "../../../utils/logger.js";
import type { ProviderModelCatalog } from "../provider-model-catalog.js";
import { feedModelId } from "./model-facts.js";
import { PROBE_MAX_TOKENS, probeModel } from "./model-probe.js";
import { DAY_MS, type ModelRoster, type RosterRow } from "./model-roster.js";
import { blended, OwnerLimits } from "./owner-limits.js";
import type { ProbeSeats } from "./probe-seats.js";
import type { RosterCandidate, RosterView } from "./roster-view.js";

/** The prompts and the probe's tool schema, rounded up: what the budget is asked for. */
const PROBE_INPUT_TOKENS = 3_000;
const PROBE_TIMEOUT_MS = 120_000;
/** Due retries and newly priced models are picked up on this beat. */
export const PROBE_TICK_MS = 30 * 60 * 1000;

export interface ProbeSchedulerDeps {
  readonly catalog: Pick<ProviderModelCatalog, "getProviderModels" | "onRefresh">;
  readonly roster: ModelRoster;
  readonly settings: ModelSelectionConfig;
  readonly seats: ProbeSeats;
  /** "seat:model" specs the owner configured besides each seat's own model (delegation tiers, writer). */
  readonly configuredSpecs: readonly string[];
  /** The price of a model on its seat; undefined when unknown. */
  readonly price: (seat: string, model: string) => ModelRates | undefined;
  readonly releaseDate?: (seat: string, model: string) => string | undefined;
  /** Without it no paid model is probed. */
  readonly budget?: Pick<UnifiedBudgetManager, "canSpend">;
  readonly now: () => number;
}

interface Due {
  readonly seat: string;
  readonly model: string;
  readonly price: ModelRates;
  readonly released: number;
  readonly row: RosterRow;
}

export class ProbeScheduler {
  /** The owner's limits, which the chooser applies too. */
  readonly limits: OwnerLimits;
  private readonly abort = new AbortController();
  private timer: ReturnType<typeof setInterval> | undefined;
  private unsubscribe: (() => void) | undefined;
  private running = false;

  constructor(private readonly deps: ProbeSchedulerDeps) {
    this.limits = new OwnerLimits(deps);
  }

  /** Probe after each list refresh and on a slow tick, until `stop`. */
  start(tickMs: number = PROBE_TICK_MS): void {
    this.unsubscribe = this.deps.catalog.onRefresh(() => void this.runOnce());
    this.timer = setInterval(() => void this.runOnce(), tickMs);
    this.timer.unref?.();
    void this.runOnce();
  }

  stop(): void {
    this.abort.abort();
    if (this.timer) clearInterval(this.timer);
    this.unsubscribe?.();
  }

  /** Bring the roster up to date with the lists, then probe until the day's count or the queue is used up. */
  async runOnce(): Promise<void> {
    if (this.running || this.abort.signal.aborted) return;
    this.running = true;
    try {
      const { roster, settings, now } = this.deps;
      for (const { seat } of this.deps.seats.list()) {
        const served = this.deps.catalog.getProviderModels(seat);
        if (served.length > 0) roster.sync(seat, served.map((model) => model.id), now());
      }
      const tried = new Set<string>();
      while (!this.abort.signal.aborted && roster.attemptsSince(now() - DAY_MS) < settings.probesPerDay) {
        const next = this.queue().find((due) => !tried.has(`${due.seat}\u0000${due.model}`));
        if (!next) break;
        tried.add(`${next.seat}\u0000${next.model}`);
        await this.probe(next);
      }
    } catch (error) {
      getLoggerSafe().warn("Model probing failed", { error: error instanceof Error ? error.message : String(error) });
    } finally {
      this.running = false;
    }
  }

  ceiling(): { readonly value: number; readonly from: RosterView["ceilingFrom"] } {
    return this.limits.ceiling();
  }

  view(): RosterView {
    const ceiling = this.ceiling();
    const configured = this.limits.configured();
    const seats = this.deps.seats.list().map((entry) => ({
      ...entry,
      listed: this.deps.catalog.getProviderModels(entry.seat).length > 0,
    }));
    const rows = this.deps.roster.list();
    const shown = (seat: string, model: string): RosterCandidate["price"] => {
      const price = this.deps.price(seat, model);
      return price ? blended(price) : "unknown";
    };
    const benched = (candidate: RosterCandidate): RosterCandidate => {
      const until = this.deps.roster.benchedUntil(candidate.seat, candidate.model, this.deps.now());
      return until === undefined ? candidate : { ...candidate, benchedUntil: until };
    };
    const candidates = seats.flatMap(({ seat }): RosterCandidate[] => {
      const served = this.deps.catalog.getProviderModels(seat);
      const listed = served.map((entry): RosterCandidate => {
        if (configured.get(seat)?.has(feedModelId(seat, entry.id))) {
          return { seat, model: entry.id, state: "configured", price: shown(seat, entry.id) };
        }
        const row = this.deps.roster.get(seat, entry.id);
        return {
          seat,
          model: entry.id,
          state: row?.state ?? "found",
          price: shown(seat, entry.id),
          reason: this.limits.refusal(seat, entry, this.deps.price(seat, entry.id), ceiling.value) ?? row?.reason,
          failedCheck: row?.failedCheck,
          responseFormat: row?.responseFormat,
          probedAt: row?.probedAt,
          nextAttemptAt: row?.nextAttemptAt,
        };
      });
      // The owner's own models are offered even when the seat's list does not name them.
      const named = new Set(served.map((entry) => feedModelId(seat, entry.id)));
      const own = [...(configured.get(seat) ?? [])]
        .filter((model) => !named.has(model))
        .map((model): RosterCandidate => ({
          seat,
          model,
          state: "configured",
          price: shown(seat, model),
          reason: served.length > 0 ? "not on the seat's list" : "the seat's list was never read",
        }));
      const offered = new Set([...named, ...own.map((entry) => entry.model)]);
      const gone = rows
        .filter((row) => row.seat === seat && row.goneAt !== undefined && !offered.has(feedModelId(seat, row.model)))
        .map((row): RosterCandidate => ({ seat, model: row.model, state: "gone", price: "unknown" }));
      return [...[...listed, ...own].map(benched), ...gone];
    });
    return {
      mode: this.deps.settings.mode,
      priceCeiling: ceiling.value,
      ceilingFrom: ceiling.from,
      probesPerDay: this.deps.settings.probesPerDay,
      probesLastDay: this.deps.roster.attemptsSince(this.deps.now() - DAY_MS),
      pins: this.deps.settings.pins.map((pin) => `${pin.seat}:${pin.model}`),
      seats,
      candidates,
    };
  }

  /** Never probed first (free before paid, then newest), then due retries, fewest attempts first. */
  private queue(): Due[] {
    const now = this.deps.now();
    const ceiling = this.ceiling().value;
    const configured = this.limits.configured();
    const never: Due[] = [];
    const retries: Due[] = [];
    for (const { seat } of this.deps.seats.list()) {
      for (const entry of this.deps.catalog.getProviderModels(seat)) {
        if (configured.get(seat)?.has(feedModelId(seat, entry.id))) continue;
        const row = this.deps.roster.get(seat, entry.id);
        if (!row || row.state === "passed" || (row.nextAttemptAt ?? 0) > now) continue;
        const price = this.deps.price(seat, entry.id);
        if (!price || this.limits.refusal(seat, entry, price, ceiling) !== undefined) continue;
        const released = entry.createdAt
          ?? (Date.parse(this.deps.releaseDate?.(seat, entry.id) ?? "") || row.firstSeenAt);
        (row.attempts === 0 ? never : retries).push({ seat, model: entry.id, price, released, row });
      }
    }
    never.sort((a, b) => Number(blended(a.price) > 0) - Number(blended(b.price) > 0) || b.released - a.released);
    retries.sort((a, b) => a.row.attempts - b.row.attempts || (a.row.nextAttemptAt ?? 0) - (b.row.nextAttemptAt ?? 0));
    return [...never, ...retries];
  }

  private async probe({ seat, model, price }: Due): Promise<void> {
    const { roster, seats, budget, now } = this.deps;
    const provider = seats.create(seat, model);
    if (!provider) return;
    let started = false;
    const mayCall = (maxTokens: number): boolean => {
      if (this.abort.signal.aborted) return false;
      const estimate = (price.input * PROBE_INPUT_TOKENS + price.output * maxTokens) / 1_000_000;
      if (estimate > 0 && budget?.canSpend(estimate, "daemon") !== true) return false;
      if (!started) {
        roster.startAttempt(seat, model, now());
        started = true;
      }
      return true;
    };
    const outcome = await probeModel({
      seat,
      model,
      provider,
      sendsSchema: seats.sendsSchema(seat),
      mayCall,
      timeoutMs: provider.capabilities.firstResponseTimeoutMs ?? PROBE_TIMEOUT_MS,
      signal: this.abort.signal,
    });
    // A shutdown cut it off: nothing was learned, and the store may be closed.
    if (this.abort.signal.aborted) return;
    if (outcome.state === "stopped") {
      if (outcome.responseFormat !== undefined) roster.setResponseFormat(seat, model, outcome.responseFormat);
      if (started) roster.release(seat, model);
      getLoggerSafe().info("Model probe put off: no budget for a paid call", {
        seat,
        model,
        calls: outcome.calls,
        estimate: (price.input * PROBE_INPUT_TOKENS + price.output * PROBE_MAX_TOKENS) / 1_000_000,
      });
      return;
    }
    roster.record(seat, model, outcome, now());
    getLoggerSafe().info(`Model probe: ${outcome.state === "unmeasured" ? "not measured" : outcome.state}`, {
      seat,
      model,
      calls: outcome.calls,
      responseFormat: outcome.responseFormat,
      ...(outcome.state === "rejected" ? { check: outcome.failedCheck } : {}),
      ...(outcome.state === "passed" ? {} : { reason: outcome.reason }),
    });
  }
}
