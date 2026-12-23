/**
 * The consensus and clarification reviewers: today's reviewer is the baseline,
 * a replacement needs a strong record over all work, and it is never the model
 * whose work is reviewed. It runs beside the reviewer it stands in for.
 */

import {
  buildCatalogAssignmentMetadata,
  buildStaticSupervisorAssignment,
  type SupervisorAssignment,
  type SupervisorRoutingContext,
} from "../../orchestrator-supervisor-routing.js";
import { providerRecordKey } from "../provider-identity.js";
import { seatModelKey } from "./conversation-hold.js";
import type { SeatModel } from "./model-chooser.js";
import { pickedProvider } from "./model-selector.js";

export function substitutedReviewer(
  ctx: SupervisorRoutingContext,
  reviewer: SupervisorAssignment,
  worker: SupervisorAssignment,
  identityKey: string,
  /** `other-seat` for a cross-provider review; `other-model` may stay on the worker's seat. */
  apart: "other-seat" | "other-model",
): SupervisorAssignment {
  const workerSeat = providerRecordKey(worker.providerName);
  const workerModel = worker.modelId === undefined ? undefined : seatModelKey(workerSeat, worker.modelId);
  const chosen = pickedProvider(
    ctx.providerManager,
    {
      kind: "review",
      role: "unmeasured",
      seat: providerRecordKey(reviewer.providerName),
      model: reviewer.modelId,
      identityKey,
      held: false,
      allows: (candidate: SeatModel) => apart === "other-seat"
        ? candidate.seat !== workerSeat
        : seatModelKey(candidate.seat, candidate.model) !== workerModel,
    },
    [],
  );
  if (!chosen) return reviewer;
  const { seat, model } = chosen.pick;
  return buildStaticSupervisorAssignment(
    "reviewer",
    seat,
    model,
    chosen.provider,
    reviewer.reason,
    reviewer.traceSource,
    buildCatalogAssignmentMetadata(ctx, seat, model, identityKey),
  );
}
