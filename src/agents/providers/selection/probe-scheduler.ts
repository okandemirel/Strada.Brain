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
import { blendedPrice, isNeverAutoSelected, parseTierSpec } from "../../multi/delegation/tier-resolution.js";
import { providerRecordKey } from "../provider-identity.js";
import type { ProviderModelCatalog } from "../provider-model-catalog.js";
import type { ServedModel } from "../provider-core.interface.js";
import { feedModelId } from "./model-facts.js";
import { PROBE_MAX_TOKENS, probeModel } from "./model-probe.js";
import { DAY_MS, type ModelRoster, type RosterRow } from "./model-roster.js";
import type { ProbeSeats } from "./probe-seats.js";
import type { RosterCandidate, RosterView } from "./roster-view.js";

/** The prompts and the probe's tool schema, rounded up: what the budget is asked for. */
const PROBE_INPUT_TOKENS = 3_000;
const PROBE_TIMEOUT_MS = 120_000;
/** Due retries and newly priced models are picked up on this beat. */
export const PROBE_TICK_MS = 30 * 60 * 1000;
const NON_CHAT_TYPE = /image|video|transcri|speech|audio|embed|rerank|moderation/iu;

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

const blended = (price: ModelRates): number =>
  blendedPrice({ inputPricePerMillion: price.input, outputPricePerMillion: price.output });

/** A MODEL_EXCLUDE entry, matched against "model" and against "seat:model". */
function matcher(pattern: string): (seat: string, model: string) => boolean {
  const expression = new RegExp(
    `^${pattern.split("*").map((part) => part.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&")).join(".*")}$`,
    "iu",
  );
  return (seat, model) => expression.test(model) || expression.test(`${seat}:${model}`);
}

export class ProbeScheduler {
  private readonly excluded: ReadonlyArray<(seat: string, model: string) => boolean>;
  private readonly abort = new AbortController();
  private timer: ReturnType<typeof setInterval> | undefined;
  private unsubscribe: (() => void) | undefined;
  private running = false;

  constructor(private readonly deps: ProbeSchedulerDeps) {
    this.excluded = deps.settings.exclude.map(matcher);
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

  /** The price above which no newcomer is probed, and where it came from. */
  ceiling(): { readonly value: number; readonly from: RosterView["ceilingFrom"] } {
    const set = this.deps.settings.priceCeiling;
    if (set !== undefined) return { value: set, from: "MODEL_PRICE_CEILING" };
    let dearest = 0;
    for (const [seat, models] of this.configured()) {
      for (const model of models) {
        const price = this.deps.price(seat, model);
        if (price) dearest = Math.max(dearest, blended(price));
      }
    }
    return { value: dearest, from: "configured models" };
  }

  view(): RosterView {
    const ceiling = this.ceiling();
    const configured = this.configured();
    const seats = this.deps.seats.list().map((entry) => ({
      ...entry,
      listed: this.deps.catalog.getProviderModels(entry.seat).length > 0,
    }));
    const rows = this.deps.roster.list();
    const candidates = seats.flatMap(({ seat }): RosterCandidate[] => {
      const served = this.deps.catalog.getProviderModels(seat);
      const listed = served.map((entry): RosterCandidate => {
        const price = this.deps.price(seat, entry.id);
        const shown = price ? blended(price) : "unknown";
        if (configured.get(seat)?.has(feedModelId(seat, entry.id))) {
          return { seat, model: entry.id, state: "configured", price: shown };
        }
        const row = this.deps.roster.get(seat, entry.id);
        return {
          seat,
          model: entry.id,
          state: row?.state ?? "found",
          price: shown,
          reason: this.refusal(seat, entry, price, ceiling.value) ?? row?.reason,
          failedCheck: row?.failedCheck,
          responseFormat: row?.responseFormat,
          probedAt: row?.probedAt,
          nextAttemptAt: row?.nextAttemptAt,
        };
      });
      const gone = rows
        .filter((row) => row.seat === seat && row.goneAt !== undefined)
        .map((row): RosterCandidate => ({ seat, model: row.model, state: "gone", price: "unknown" }));
      return [...listed, ...gone];
    });
    return {
      mode: this.deps.settings.mode,
      priceCeiling: ceiling.value,
      ceilingFrom: ceiling.from,
      probesPerDay: this.deps.settings.probesPerDay,
      probesLastDay: this.deps.roster.attemptsSince(this.deps.now() - DAY_MS),
      seats,
      candidates,
    };
  }

  /** The owner's own models, by seat: never probed, and they set the derived ceiling. */
  private configured(): Map<string, Set<string>> {
    const bySeat = new Map<string, Set<string>>();
    for (const { seat, configuredModel } of this.deps.seats.list()) {
      bySeat.set(seat, new Set([feedModelId(seat, configuredModel)]));
    }
    for (const spec of this.deps.configuredSpecs) {
      const parsed = parseTierSpec(spec);
      if (!parsed) continue;
      const seat = providerRecordKey(parsed.provider);
      bySeat.get(seat)?.add(feedModelId(seat, parsed.model));
    }
    return bySeat;
  }

  /** Why this model is not called; undefined when the owner's limits allow it. */
  private refusal(seat: string, entry: ServedModel, price: ModelRates | undefined, ceiling: number): string | undefined {
    if (this.excluded.some((matches) => matches(seat, entry.id))) return "excluded by MODEL_EXCLUDE";
    const pins = this.deps.settings.pins.filter((pin) => providerRecordKey(pin.seat) === seat);
    if (pins.length > 0 && !pins.some((pin) => feedModelId(seat, pin.model) === feedModelId(seat, entry.id))) {
      return "the seat is pinned to another model";
    }
    if (NON_CHAT_TYPE.test(entry.type ?? "") || isNeverAutoSelected(entry.id)) return "not a chat model";
    const blocked = this.deps.seats.blocked(seat);
    if (blocked) return blocked;
    if (!price) return "price unknown";
    if (blended(price) > ceiling) return "price above the ceiling";
    return undefined;
  }

  /** Never probed first (free before paid, then newest), then due retries, fewest attempts first. */
  private queue(): Due[] {
    const now = this.deps.now();
    const ceiling = this.ceiling().value;
    const configured = this.configured();
    const never: Due[] = [];
    const retries: Due[] = [];
    for (const { seat } of this.deps.seats.list()) {
      for (const entry of this.deps.catalog.getProviderModels(seat)) {
        if (configured.get(seat)?.has(feedModelId(seat, entry.id))) continue;
        const row = this.deps.roster.get(seat, entry.id);
        if (!row || row.state === "passed" || (row.nextAttemptAt ?? 0) > now) continue;
        const price = this.deps.price(seat, entry.id);
        if (!price || this.refusal(seat, entry, price, ceiling) !== undefined) continue;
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
