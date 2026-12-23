/**
 * The chooser (design sections 4 to 6): a substitution over what today's code
 * would run. It names another (seat, model) only when the owner's limits allow
 * it and measured work, or his own seat pin, says so; otherwise nothing changes.
 */

import { FreeSeatsFirst } from "../../../agent-core/routing/free-seats-first.js";
import type { RoutingWeights } from "../../../agent-core/routing/routing-types.js";
import type { ModelRates } from "../../../common/cost-model.js";
import type { WorkloadType } from "../provider-behavioral-profiles.js";
import { seatModelKey } from "./conversation-hold.js";
import type { ModelRoster } from "./model-roster.js";
import type { ModelShapeFacts } from "./model-shape.js";
import type { ModelRecord, VerdictRecord } from "./model-verdicts.js";
import { blended, type OwnerLimits } from "./owner-limits.js";
import type { ProbeSeats } from "./probe-seats.js";

/** A newcomer may score this much under the baseline and still replace it. */
const NEWCOMER_MARGIN = 0.05;
/** What an unproven baseline scores. */
const UNPROVEN_SCORE = 0.5;
/** A role nobody can measure needs this many verdicts, over all kinds. */
const UNMEASURED_ROLE_VERDICTS = 10;

export interface SeatModel {
  readonly seat: string;
  readonly model: string;
}

/** `worker` is judged on the kind of work; `unmeasured` (a reviewer) on the whole record. */
export type ChoiceRole = "worker" | "unmeasured";

export interface ChoiceRequest {
  readonly kind: WorkloadType;
  readonly role: ChoiceRole;
  /** What today's code would run. */
  readonly baseline: SeatModel;
  /** seatModelKey of the models that already failed this conversation. */
  readonly failed?: ReadonlySet<string>;
}

export interface ModelPick extends SeatModel {
  /** Neither configured nor chosen by the owner. */
  readonly newcomer: boolean;
  /** The seat's own list holds it, so a subscription may send it. */
  readonly accountListedModel: boolean;
  readonly why: string;
  readonly label?: string;
  readonly n?: number;
  readonly price?: number;
}

export interface ChooserDeps {
  readonly limits: OwnerLimits;
  readonly seats: Pick<ProbeSeats, "list">;
  /** The seat's own list. */
  readonly served: (seat: string) => ReadonlyArray<{ readonly id: string; readonly type?: string }>;
  readonly roster: Pick<ModelRoster, "list" | "benchedUntil">;
  readonly records: () => readonly ModelRecord[];
  readonly price: (seat: string, model: string) => ModelRates | undefined;
  readonly facts: (seat: string, model: string) => Pick<ModelShapeFacts, "contextWindow" | "supportsVision"> | undefined;
  /** The seat passes the health gate. */
  readonly available: (seat: string) => boolean;
  readonly weights: () => RoutingWeights;
  readonly now: () => number;
}

interface Candidate extends SeatModel {
  readonly newcomer: boolean;
}

export class ModelChooser {
  private readonly freeFirst = new FreeSeatsFirst("model selection");

  constructor(private readonly deps: ChooserDeps) {}

  /** The replacement for the baseline; undefined when today's choice stands. */
  choose(request: ChoiceRequest): ModelPick | undefined {
    const { baseline } = request;
    const failed = request.failed ?? new Set<string>();
    const baselineKey = seatModelKey(baseline.seat, baseline.model);
    const pins = this.deps.limits.pinnedModels(baseline.seat);
    if (pins.length > 0 && !pins.some((model) => seatModelKey(baseline.seat, model) === baselineKey)) {
      const model = pins.find((pin) => !failed.has(seatModelKey(baseline.seat, pin)));
      return model === undefined ? undefined : this.pick({ seat: baseline.seat, model, newcomer: false }, "MODEL_PINS pins the seat to it");
    }
    // A pinned seat running its pin is not replaced from elsewhere either.
    if (pins.length > 0) return undefined;

    const records = new Map(this.deps.records().map((record) => [seatModelKey(record.seat, record.model), record]));
    const judged = (model: SeatModel): VerdictRecord | undefined => {
      const record = records.get(seatModelKey(model.seat, model.model));
      return request.role === "worker" ? record?.kinds[request.kind] : record?.pooled;
    };
    const proven = (verdicts: VerdictRecord | undefined): verdicts is VerdictRecord => request.role === "worker"
      ? verdicts?.label === "good" || verdicts?.label === "strong"
      : verdicts?.label === "strong" && verdicts.n >= UNMEASURED_ROLE_VERDICTS;
    const own = judged(baseline);
    const ownScore = own && own.label !== "unproven" ? own.score : UNPROVEN_SCORE;

    const candidates = this.candidates();
    const qualified = candidates.filter((candidate) => {
      const key = seatModelKey(candidate.seat, candidate.model);
      const verdicts = judged(candidate);
      if (key === baselineKey || failed.has(key) || !proven(verdicts)) return false;
      // Another of the owner's own models replaces only a baseline measured weak.
      if (candidate.newcomer ? verdicts.score < ownScore - NEWCOMER_MARGIN : own?.label !== "weak") return false;
      return this.usable(candidate) && this.capableAs(candidate, baseline);
    });
    if (qualified.length === 0) return undefined;

    // A paid model never takes over while a free seat is live.
    const everyone: SeatModel[] = [baseline, ...candidates.filter((c) => !c.newcomer), ...qualified];
    const { chosen } = this.freeFirst.split(
      everyone,
      everyone.filter((entry) => this.deps.available(entry.seat)),
      (entry) => ({ name: entry.seat, model: entry.model }),
    );
    const open = qualified.filter((candidate) => chosen.includes(candidate));
    const weights = this.deps.weights();
    const ceiling = this.deps.limits.ceiling().value;
    const worth = (candidate: Candidate): number => {
      const price = this.deps.price(candidate.seat, candidate.model);
      const share = price === undefined ? 1 : ceiling > 0 ? Math.min(blended(price) / ceiling, 1) : blended(price) > 0 ? 1 : 0;
      return weights.capabilityWeight * judged(candidate)!.score + weights.costWeight * (1 - share);
    };
    // The sort is stable, so a tie goes to configured order.
    const best = [...open].sort((a, b) => worth(b) - worth(a))[0];
    if (!best) return undefined;
    const verdicts = judged(best)!;
    const why = best.newcomer
      ? `${verdicts.label} on ${request.role === "worker" ? request.kind : "all work"}, and the current model is not measured better`
      : `${verdicts.label}, and the current model is weak`;
    return this.pick(best, why, verdicts);
  }

  private pick(candidate: Candidate, why: string, verdicts?: VerdictRecord): ModelPick {
    const { seat, model, newcomer } = candidate;
    const price = this.deps.price(seat, model);
    return {
      seat,
      model,
      newcomer,
      accountListedModel: this.listed(seat, model) !== undefined,
      why,
      label: verdicts?.label,
      n: verdicts?.n,
      price: price && blended(price),
    };
  }

  private listed(seat: string, model: string): { readonly id: string; readonly type?: string } | undefined {
    const key = seatModelKey(seat, model);
    return this.deps.served(seat).find((entry) => seatModelKey(seat, entry.id) === key);
  }

  /** The owner's own models, then the newcomers that passed the probe and stay inside his limits. */
  private candidates(): Candidate[] {
    const found = new Map<string, Candidate>();
    for (const { seat, model } of this.deps.limits.configuredModels()) {
      const pins = this.deps.limits.pinnedModels(seat);
      const key = seatModelKey(seat, model);
      if (this.deps.limits.excluded(seat, model)) continue;
      if (pins.length > 0 && !pins.some((pin) => seatModelKey(seat, pin) === key)) continue;
      found.set(key, { seat, model, newcomer: false });
    }
    const seats = new Set(this.deps.seats.list().map((entry) => entry.seat));
    const ceiling = this.deps.limits.ceiling().value;
    for (const row of this.deps.roster.list()) {
      const key = seatModelKey(row.seat, row.model);
      if (row.state !== "passed" || row.goneAt !== undefined || !seats.has(row.seat) || found.has(key)) continue;
      const entry = this.listed(row.seat, row.model);
      if (!entry || this.deps.limits.refusal(row.seat, entry, this.deps.price(row.seat, entry.id), ceiling)) continue;
      found.set(key, { seat: row.seat, model: entry.id, newcomer: true });
    }
    return [...found.values()];
  }

  private usable(candidate: SeatModel): boolean {
    return this.deps.available(candidate.seat)
      && this.deps.roster.benchedUntil(candidate.seat, candidate.model, this.deps.now()) === undefined;
  }

  /** It can do what the current model can: the history was sized for that one. */
  private capableAs(candidate: SeatModel, baseline: SeatModel): boolean {
    const own = this.deps.facts(baseline.seat, baseline.model);
    const other = this.deps.facts(candidate.seat, candidate.model);
    if (own?.supportsVision === true && other?.supportsVision !== true) return false;
    return own?.contextWindow === undefined || (other?.contextWindow ?? 0) >= own.contextWindow;
  }
}
