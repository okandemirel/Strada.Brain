/**
 * MODEL_PINS at the doors that build a provider: a pinned seat runs its pinned
 * model, whoever asks for another (a fallback chain, a delegation tier, a
 * conversation's preference), with model selection on or off.
 */

import type { ModelSelectionConfig } from "../../../config/model-selection-settings.js";
import { providerRecordKey } from "../provider-identity.js";
import { seatModelKey } from "./conversation-hold.js";

let pins: ModelSelectionConfig["pins"] = [];

export function installModelPins(configured: ModelSelectionConfig["pins"]): () => void {
  pins = configured;
  return () => {
    if (pins === configured) pins = [];
  };
}

/**
 * The model a pinned seat runs when `requested` is asked for: the request if it
 * is one of the seat's pins, else its first pin. Undefined: the seat is free.
 */
export function pinFor(seat: string, requested: string | undefined): string | undefined {
  const key = providerRecordKey(seat);
  const own = pins.filter((pin) => providerRecordKey(pin.seat) === key).map((pin) => pin.model);
  if (requested !== undefined && own.some((model) => seatModelKey(key, model) === seatModelKey(key, requested))) return requested;
  return own[0];
}
