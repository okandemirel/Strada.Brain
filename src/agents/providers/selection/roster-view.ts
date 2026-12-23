/**
 * What an operator sees of model selection (design section 10): the `roster`
 * block of `/api/models/scores`. Boot installs the reader.
 */

import { seatModelKey } from "./conversation-hold.js";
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
  /** Set while the model is benched and not picked. */
  readonly benchedUntil?: number;
  /** Label and n per kind of work, and pooled, from the last 30 days; absent when nothing judged it. */
  readonly kinds?: ModelRecord["kinds"];
  readonly pooled?: ModelRecord["pooled"];
}

export interface RosterView {
  readonly mode: "auto" | "off";
  readonly priceCeiling: number;
  readonly ceilingFrom: "MODEL_PRICE_CEILING" | "configured models";
  readonly probesPerDay: number;
  readonly probesLastDay: number;
  /** MODEL_PINS, as "seat:model". */
  readonly pins: readonly string[];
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

/** The view an operator reads: each candidate carries its own record. Records use feed-style ids, lists their own. */
export function withRecords(view: RosterView, records: readonly ModelRecord[]): RosterView {
  const byModel = new Map(records.map((record) => [seatModelKey(record.seat, record.model), record]));
  const candidates = view.candidates.map((candidate) => {
    const record = byModel.get(seatModelKey(candidate.seat, candidate.model));
    return record ? { ...candidate, kinds: record.kinds, pooled: record.pooled } : candidate;
  });
  return { ...view, candidates, records };
}
