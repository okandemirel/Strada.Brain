/**
 * What an operator sees of model selection (design section 10): the `roster`
 * block of `/api/models/scores`. Boot installs the reader.
 */

import type { ModelRecord } from "./model-verdicts.js";

export interface RosterCandidate {
  readonly seat: string;
  readonly model: string;
  /** "configured" needs no probe; "gone" left the seat's list. */
  readonly state: "configured" | "found" | "passed" | "rejected" | "unmeasured" | "gone";
  /** Blended $ per million tokens. */
  readonly price: number | "unknown";
  /** Why it is not probed, or why the last probe ended as it did. */
  readonly reason?: string;
  readonly failedCheck?: string;
  readonly responseFormat?: boolean;
  readonly probedAt?: number;
  readonly nextAttemptAt?: number;
}

export interface RosterView {
  readonly mode: "auto" | "off";
  readonly priceCeiling: number;
  readonly ceilingFrom: "MODEL_PRICE_CEILING" | "configured models";
  readonly probesPerDay: number;
  readonly probesLastDay: number;
  /** `listed` false: the seat's list was never read, so only its configured model is offered. */
  readonly seats: ReadonlyArray<{ readonly seat: string; readonly configuredModel: string; readonly listed: boolean }>;
  readonly candidates: readonly RosterCandidate[];
  /** Label and n per kind, and pooled, for every (seat, model) judged in the last 30 days. */
  readonly records?: readonly ModelRecord[];
}

let reader: (() => RosterView) | undefined;

/** The returned function removes the reader unless another has replaced it. */
export function installRosterView(read: () => RosterView): () => void {
  reader = read;
  return () => {
    if (reader === read) reader = undefined;
  };
}

export function readRosterView(): RosterView | undefined {
  return reader?.();
}
