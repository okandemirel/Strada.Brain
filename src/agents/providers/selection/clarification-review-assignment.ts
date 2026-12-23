/** Who reviews whether a clarification stays internal or is put to the user. */

import {
  activeSeatName,
  buildCatalogAssignmentMetadata,
  buildStaticSupervisorAssignment,
  resolveProviderModelId,
  type SupervisorAssignment,
  type SupervisorExecutionStrategy,
  type SupervisorRoutingContext,
} from "../../orchestrator-supervisor-routing.js";
import { substitutedReviewer } from "./reviewer-choice.js";

const REASON = "reviewed whether clarification should stay internal or be surfaced to the user";

export function clarificationReviewAssignment(
  ctx: SupervisorRoutingContext,
  identityKey: string,
  strategy?: SupervisorExecutionStrategy,
): SupervisorAssignment {
  if (strategy) {
    const reviewer = strategy.reviewer;
    const routed = buildStaticSupervisorAssignment(
      "reviewer",
      reviewer.providerName,
      reviewer.modelId,
      reviewer.provider,
      REASON,
      "clarification-review",
      { assignmentVersion: reviewer.assignmentVersion, catalogVersion: reviewer.catalogVersion },
    );
    return substitutedReviewer(ctx, routed, strategy.executor, identityKey, "other-model");
  }

  const provider = ctx.providerManager.getProvider(identityKey);
  const seat = activeSeatName(ctx, identityKey, provider);
  const model = resolveProviderModelId(ctx, seat, identityKey);
  // With no strategy the chat's own model reviews itself, so it is the worker here too.
  const own = buildStaticSupervisorAssignment(
    "reviewer",
    seat,
    model,
    provider,
    REASON,
    "clarification-review",
    buildCatalogAssignmentMetadata(ctx, seat, model, identityKey),
  );
  return substitutedReviewer(ctx, own, own, identityKey, "other-model");
}
