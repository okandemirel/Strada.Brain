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
import { byTrialOrder, stillOnTrial, TRIAL_MAX_RUNS } from "./trial-policy.js";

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
  /** What the asking place may not take: a reviewed worker's seat, say. */
  readonly allows?: (candidate: SeatModel) => boolean;
  /** The delegation tier asked for: cheap never costs more, premium takes the best, local stays local. */
  readonly tier?: "local" | "cheap" | "standard" | "premium";
  /** The work needs to see images. */
  readonly vision?: boolean;
}

/** The label, the verdict count and the blended price of one model on one kind of work. */
export interface Standing {
  readonly label: string;
  readonly n: number;
  readonly price: number | "unknown";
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
  readonly roster: Pick<ModelRoster, "get" | "list" | "benchedUntil">;
  readonly records: () => readonly ModelRecord[];
  readonly price: (seat: string, model: string) => ModelRates | undefined;
  readonly facts: (seat: string, model: string) => Pick<ModelShapeFacts, "contextWindow" | "supportsVision" | "releaseDate"> | undefined;
  /** The seat passes the health gate. */
  readonly available: (seat: string) => boolean;
  readonly weights: () => RoutingWeights;
  readonly now: () => number;
}

interface Candidate extends SeatModel {
  readonly newcomer: boolean;
}

/** The score a newcomer needs to replace a current model with this record. */
function barOf(own: VerdictRecord | undefined): number {
  return (own && own.label !== "unproven" ? own.score : UNPROVEN_SCORE) - NEWCOMER_MARGIN;
}

export class ModelChooser {
  private readonly freeFirst = new FreeSeatsFirst("model selection");
  /** Trial turns given since the boot, by model and kind. */
  private readonly tried = new Map<string, number>();

  constructor(private readonly deps: ChooserDeps) {}

  /** The replacement for the baseline; undefined when today's choice stands. */
  choose(request: ChoiceRequest): ModelPick | undefined {
    const { baseline } = request;
    const failed = request.failed ?? new Set<string>();
    const baselineKey = seatModelKey(baseline.seat, baseline.model);
    const pins = this.deps.limits.pinnedModels(baseline.seat);
    if (pins.length > 0 && !pins.some((model) => seatModelKey(baseline.seat, model) === baselineKey)) {
      const model = pins.find((pin) => !failed.has(seatModelKey(baseline.seat, pin))
        && request.allows?.({ seat: baseline.seat, model: pin }) !== false);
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
    const bar = barOf(own);
    const score = (candidate: SeatModel): number => judged(candidate)?.score ?? UNPROVEN_SCORE;
    // A current model the account no longer serves cannot be kept: any model inside the limits takes over.
    const lost = this.gone(baseline);

    const candidates = this.candidates();
    let qualified = candidates.filter((candidate) => {
      const key = seatModelKey(candidate.seat, candidate.model);
      const verdicts = judged(candidate);
      if (key === baselineKey || failed.has(key)) return false;
      if (!lost) {
        if (!proven(verdicts)) return false;
        // Another of the owner's own models replaces only a baseline measured weak.
        if (candidate.newcomer ? verdicts.score < bar : own?.label !== "weak") return false;
      }
      return this.fits(candidate, request, lost);
    });
    if (lost) {
      const sound = qualified.filter((candidate) => judged(candidate)?.label !== "weak");
      if (sound.length > 0) qualified = sound;
    }
    if (qualified.length === 0) return undefined;
    const open = this.freeSeatsOnly(baseline, candidates, qualified);
    const weights = this.deps.weights();
    const ceiling = this.deps.limits.ceiling().value;
    const worth = (candidate: Candidate): number => {
      const price = this.deps.price(candidate.seat, candidate.model);
      const share = price === undefined ? 1 : ceiling > 0 ? Math.min(blended(price) / ceiling, 1) : blended(price) > 0 ? 1 : 0;
      if (request.tier === "premium") return score(candidate);
      return weights.capabilityWeight * score(candidate) + weights.costWeight * (1 - share);
    };
    // The sort is stable, so a tie goes to configured order.
    const best = [...open].sort((a, b) => worth(b) - worth(a))[0];
    if (!best) return undefined;
    const verdicts = judged(best);
    const label = verdicts?.label ?? "unproven";
    const why = lost
      ? `the current model is no longer on the seat's list, and this one is ${label}`
      : best.newcomer
        ? `${label} on ${request.role === "worker" ? request.kind : "all work"}, and the current model is not measured better`
        : `${label}, and the current model is weak`;
    return this.pick(best, why, verdicts);
  }

  /**
   * Whether a choice kept from earlier may still run: a conversation holds it
   * for hours, and the owner's limits and the seat's list are read now. No
   * pick keeps the current model, which must still be served. A pick whose seat
   * is cooling down stands: the call falls back, and the seat comes back.
   */
  stands(pick: ModelPick | undefined, baseline: SeatModel): boolean {
    if (!pick) return !this.gone(baseline);
    const key = seatModelKey(pick.seat, pick.model);
    if (this.deps.limits.pinnedModels(pick.seat).some((pin) => seatModelKey(pick.seat, pin) === key)) return true;
    const candidates = this.candidates();
    const current = candidates.find((candidate) => seatModelKey(candidate.seat, candidate.model) === key);
    return current !== undefined && this.freeSeatsOnly(baseline, candidates, [current], pick.seat).length > 0;
  }

  /** What is known of the model that runs a kind of work, chosen or not: for the line each choice writes. */
  standing(request: Pick<ChoiceRequest, "kind" | "role">, model: SeatModel): Standing {
    const record = this.deps.records().find((entry) => seatModelKey(entry.seat, entry.model) === seatModelKey(model.seat, model.model));
    const verdicts = request.role === "worker" ? record?.kinds[request.kind] : record?.pooled;
    const price = this.deps.price(model.seat, model.model);
    return { label: verdicts?.label ?? "unproven", n: verdicts?.n ?? 0, price: price ? blended(price) : "unknown" };
  }

  /** The newcomer whose turn it is to be tried on this kind of work; undefined when none is. */
  trial(request: ChoiceRequest): ModelPick | undefined {
    const { baseline, kind } = request;
    if (this.deps.limits.pinnedModels(baseline.seat).length > 0) return undefined;
    const records = new Map(this.deps.records().map((record) => [seatModelKey(record.seat, record.model), record]));
    const candidates = this.candidates();
    const bar = barOf(records.get(seatModelKey(baseline.seat, baseline.model))?.kinds[kind]);
    const waiting = candidates.flatMap((candidate) => {
      const key = seatModelKey(candidate.seat, candidate.model);
      const verdicts = records.get(key)?.kinds[kind];
      if (!candidate.newcomer || key === seatModelKey(baseline.seat, baseline.model) || request.failed?.has(key)) return [];
      if ((this.tried.get(`${key}\u0000${kind}`) ?? 0) >= TRIAL_MAX_RUNS) return [];
      if (!stillOnTrial(verdicts, bar) || !this.fits(candidate, request)) return [];
      const releaseDate = this.deps.facts(candidate.seat, candidate.model)?.releaseDate;
      return [{ ...candidate, verdicts, n: verdicts?.n ?? 0, releaseDate }];
    });
    const next = this.freeSeatsOnly(baseline, candidates, waiting).sort(byTrialOrder)[0];
    if (!next) return undefined;
    const turn = `${seatModelKey(next.seat, next.model)}\u0000${kind}`;
    this.tried.set(turn, (this.tried.get(turn) ?? 0) + 1);
    return this.pick(next, `trial: ${next.n} verdicts on ${kind}, and this is low-risk work`, next.verdicts);
  }

  /** Live, unbenched, able to do what the current model can, and allowed for this asking place and tier. */
  private fits(candidate: SeatModel, request: ChoiceRequest, lost = false): boolean {
    const { baseline, tier } = request;
    if (request.allows?.(candidate) === false) return false;
    if (tier === "local" && candidate.seat !== "ollama") return false;
    // With the current model gone, a dearer one inside the ceiling beats a run that cannot be served.
    if (tier === "cheap" && !lost) {
      const price = this.deps.price(candidate.seat, candidate.model);
      const own = this.deps.price(baseline.seat, baseline.model);
      if (!price || blended(price) > (own ? blended(own) : 0)) return false;
    }
    if (request.vision && this.deps.facts(candidate.seat, candidate.model)?.supportsVision !== true) return false;
    return this.usable(candidate) && this.capableAs(candidate, baseline);
  }

  /** A paid model never takes over while a free seat is live. */
  private freeSeatsOnly<T extends Candidate>(baseline: SeatModel, candidates: readonly Candidate[], qualified: readonly T[], heldSeat?: string): T[] {
    const current = this.gone(baseline) ? [] : [baseline];
    const everyone: SeatModel[] = [...current, ...candidates.filter((c) => !c.newcomer), ...qualified];
    const { chosen } = this.freeFirst.split(
      everyone,
      everyone.filter((entry) => entry.seat === heldSeat || this.deps.available(entry.seat)),
      (entry) => ({ name: entry.seat, model: entry.model }),
    );
    return qualified.filter((candidate) => chosen.includes(candidate));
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

  /**
   * The seat's list named this model and no longer does. A configured name the
   * list never had (an alias of a dated id, "name" for "name:latest") is served.
   */
  private gone({ seat, model }: SeatModel): boolean {
    return this.deps.roster.get(seat, model)?.goneAt !== undefined && this.listed(seat, model) === undefined;
  }

  /** The owner's own models, then the newcomers that passed the probe and stay inside his limits. */
  private candidates(): Candidate[] {
    const found = new Map<string, Candidate>();
    for (const { seat, model } of this.deps.limits.configuredModels()) {
      const pins = this.deps.limits.pinnedModels(seat);
      const key = seatModelKey(seat, model);
      if (this.deps.limits.excluded(seat, model) || this.gone({ seat, model })) continue;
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
