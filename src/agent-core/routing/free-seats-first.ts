/**
 * Free seats first: while a free seat can take work, a paid seat is not chosen.
 *
 * Owner's rule (task #101, 2026-11-16): prefer free models so a run can keep
 * going without spending. A three-seat chain (two "-free" seats, one paid)
 * still sent model turns to the paid seat while both free seats were healthy:
 * the supervisor's diversity cap pushed 40% of the nodes off the best seat,
 * and the router's diversity weight did the same per turn. Nothing in either
 * knew which seat was free.
 *
 * Whether a seat is free comes from one place, `isFreeSeat` in
 * src/common/cost-model.ts, the rates the rate limiter and the cost ledger use.
 * A paid seat opens only on a measured fact: every free seat is missing from
 * the caller's health-gated list (benched by the provider health registry
 * after a 429, a quota error or repeated failures, or marked unhealthy). A seat
 * whose health nobody recorded is live, so unknown health keeps paid closed.
 */

import { isFreeSeat } from "../../common/cost-model.js";
import { getLoggerSafe } from "../../utils/logger.js";

export interface Seat {
  readonly name: string;
  readonly model?: string;
}

export interface FreeFirstSplit<T> {
  /** The seats that may be chosen now. */
  readonly chosen: T[];
  /** Live paid seats held back because a free seat is live: a fallback chain may end with them, a choice may not pick them. */
  readonly held: T[];
  /** Says why seats were held back, for a routing decision's reason; null when none were. */
  readonly note: string | null;
}

const label = (seat: Seat): string => (seat.model ? `${seat.name}:${seat.model}` : seat.name);

/**
 * One per choosing component. It remembers whether it last chose paid because
 * the free seats were out, so the switch to paid and the return to free each
 * write one log line, not one per turn.
 */
export class FreeSeatsFirst {
  private onPaid = false;

  constructor(private readonly component: string) {}

  /**
   * @param configured every seat the caller may use, before its health gate
   * @param live the seats that passed the caller's health gate
   */
  split<T>(configured: readonly T[], live: readonly T[], seatOf: (entry: T) => Seat): FreeFirstSplit<T> {
    const isFree = (entry: T): boolean => {
      const seat = seatOf(entry);
      return isFreeSeat(seat.name, seat.model);
    };
    const liveFree = live.filter(isFree);
    const livePaid = live.filter((entry) => !isFree(entry));
    if (liveFree.length > 0) {
      if (this.onPaid) {
        this.onPaid = false;
        getLoggerSafe().info("Free seat available again — paid seats held back", {
          component: this.component,
          freeSeats: liveFree.map((entry) => label(seatOf(entry))),
        });
      }
      const note = livePaid.length > 0
        ? `paid seats held back while a free seat is live (${livePaid.map((entry) => seatOf(entry).name).join(", ")})`
        : null;
      return { chosen: liveFree, held: livePaid, note };
    }
    const configuredFree = configured.filter(isFree);
    const paidFallback = configuredFree.length > 0 && livePaid.length > 0;
    if (paidFallback && !this.onPaid) {
      this.onPaid = true;
      getLoggerSafe().warn("Free seats unavailable — routing to paid seats", {
        component: this.component,
        freeSeats: configuredFree.map((entry) => label(seatOf(entry))),
        paidSeats: livePaid.map((entry) => label(seatOf(entry))),
        measured: "no free seat passed the health gate (benched by the provider health registry or marked unhealthy)",
      });
    }
    const note = paidFallback ? "every free seat is benched — paid seats are the fallback" : null;
    return { chosen: [...live], held: [], note };
  }
}
