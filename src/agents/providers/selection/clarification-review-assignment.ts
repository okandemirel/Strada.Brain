/** Who reviews whether a clarification stays internal or is put to the user. */

import {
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

  const fallbackProvider = ctx.providerManager.getProvider(identityKey);
  const model = resolveProviderModelId(ctx, fallbackProvider.name, identityKey);
  return buildStaticSupervisorAssignment(
    "reviewer",
    fallbackProvider.name,
    model,
    fallbackProvider,
    REASON,
    "clarification-review",
    buildCatalogAssignmentMetadata(ctx, fallbackProvider.name, model, identityKey),
  );
}
