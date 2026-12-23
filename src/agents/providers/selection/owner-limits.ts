/**
 * The owner's limits on what may be chosen (design section 4): excluded models,
 * pinned seats, the price ceiling, and which models he configured himself. The
 * probe scheduler and the chooser both read them here.
 */

import { isFreeModelId, type ModelRates } from "../../../common/cost-model.js";
import type { ModelSelectionConfig } from "../../../config/model-selection-settings.js";
import { blendedPrice, isNeverAutoSelected, parseTierSpec } from "../../multi/delegation/tier-resolution.js";
import { providerRecordKey } from "../provider-identity.js";
import { feedModelId } from "./model-facts.js";
import type { ProbeSeats } from "./probe-seats.js";
import type { RosterView } from "./roster-view.js";

const NON_CHAT_TYPE = /image|video|transcri|speech|audio|embed|rerank|moderation/iu;

export interface OwnerLimitsDeps {
  readonly settings: ModelSelectionConfig;
  readonly seats: Pick<ProbeSeats, "list">;
  /** "seat:model" specs the owner configured besides each seat's own model (delegation tiers, writer). */
  readonly configuredSpecs: readonly string[];
  /** The price of a model on its seat; undefined when unknown. */
  readonly price: (seat: string, model: string) => ModelRates | undefined;
}

export const blended = (price: ModelRates): number =>
  blendedPrice({ inputPricePerMillion: price.input, outputPricePerMillion: price.output });

/**
 * Every way one (seat, model) may be written: the seat under its alias too, the
 * model as listed, without the seat's own namespace and with it ("opencode/x"
 * is how Brain writes an OpenCode model elsewhere).
 */
function spellings(seat: string, model: string): string[] {
  const bare = feedModelId(seat, model);
  const ids = [...new Set([model, bare, ...(seat.startsWith("opencode") ? [`opencode/${bare}`] : [])])];
  const seats = seat === "claude" ? [seat, "anthropic"] : [seat];
  return [...ids, ...seats.flatMap((name) => ids.map((id) => `${name}:${id}`))];
}

/** A MODEL_EXCLUDE entry, matched against "model" and against "seat:model". */
function matcher(pattern: string): (seat: string, model: string) => boolean {
  const expression = new RegExp(
    `^${pattern.split("*").map((part) => part.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&")).join(".*")}$`,
    "iu",
  );
  return (seat, model) => spellings(seat, model).some((spelling) => expression.test(spelling));
}

export class OwnerLimits {
  private readonly matchers: ReadonlyArray<(seat: string, model: string) => boolean>;

  constructor(private readonly deps: OwnerLimitsDeps) {
    this.matchers = deps.settings.exclude.map(matcher);
  }

  excluded(seat: string, model: string): boolean {
    return this.matchers.some((matches) => matches(seat, model));
  }

  /** The models MODEL_PINS allows on this seat; empty when the seat is not pinned. */
  pinnedModels(seat: string): string[] {
    return this.deps.settings.pins.filter((pin) => providerRecordKey(pin.seat) === seat).map((pin) => pin.model);
  }

  /** Every model the owner configured, seat by seat in configured order. */
  configuredModels(): Array<{ seat: string; model: string }> {
    const own = this.deps.seats.list().map(({ seat, configuredModel }) => ({ seat, model: configuredModel }));
    const seats = new Set(own.map((entry) => entry.seat));
    const stated = this.deps.configuredSpecs.flatMap((spec) => {
      const parsed = parseTierSpec(spec);
      const seat = parsed && providerRecordKey(parsed.provider);
      return parsed && seat && seats.has(seat) ? [{ seat, model: parsed.model }] : [];
    });
    return [...own, ...stated];
  }

  /** The owner's own models, by seat: never probed, and they set the derived ceiling. */
  configured(): Map<string, Set<string>> {
    const bySeat = new Map<string, Set<string>>();
    for (const { seat, model } of this.configuredModels()) {
      const models = bySeat.get(seat);
      if (models) models.add(feedModelId(seat, model));
      else bySeat.set(seat, new Set([feedModelId(seat, model)]));
    }
    return bySeat;
  }

  /** The price above which no newcomer is probed or picked, and where it came from. */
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

  /** Why a model the owner did not configure is not called; undefined when his limits allow it. */
  refusal(
    seat: string,
    entry: { readonly id: string; readonly type?: string },
    price: ModelRates | undefined,
    ceiling: number,
  ): string | undefined {
    if (this.excluded(seat, entry.id)) return "excluded by MODEL_EXCLUDE";
    const pins = this.pinnedModels(seat);
    if (pins.length > 0 && !pins.some((pin) => feedModelId(seat, pin) === feedModelId(seat, entry.id))) {
      return "the seat is pinned to another model";
    }
    if (NON_CHAT_TYPE.test(entry.type ?? "") || isNeverAutoSelected(entry.id)) return "not a chat model";
    // A free tier may keep or train on what it is sent, so using one is the owner's decision (a pin that got here names it).
    if (pins.length === 0 && isFreeModelId(entry.id) && !this.configuredModels().some(({ model }) => isFreeModelId(model))) {
      return "free tier, and no free model is configured";
    }
    if (!price) return "price unknown";
    if (blended(price) > ceiling) return "price above the ceiling";
    return undefined;
  }
}
