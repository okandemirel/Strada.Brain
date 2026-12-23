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

const REASON = "reviewed whether clarification should stay internal or be surfaced to the user";

export function clarificationReviewAssignment(
  ctx: SupervisorRoutingContext,
  identityKey: string,
  strategy?: SupervisorExecutionStrategy,
): SupervisorAssignment {
  if (strategy) {
    const reviewer = strategy.reviewer;
    return buildStaticSupervisorAssignment(
      "reviewer",
      reviewer.providerName,
      reviewer.modelId,
      reviewer.provider,
      REASON,
      "clarification-review",
      { assignmentVersion: reviewer.assignmentVersion, catalogVersion: reviewer.catalogVersion },
    );
  }

  const provider = ctx.providerManager.getProvider(identityKey);
  const seat = activeSeatName(ctx, identityKey, provider);
  const model = resolveProviderModelId(ctx, seat, identityKey);
  return buildStaticSupervisorAssignment(
    "reviewer",
    seat,
    model,
    provider,
    REASON,
    "clarification-review",
    buildCatalogAssignmentMetadata(ctx, seat, model, identityKey),
  );
}
