import type { IAIProvider, ProviderResponse } from "./providers/provider.interface.js";
import type { ProviderServedBy } from "./providers/provider-core.interface.js";
import type { ProviderManager } from "./providers/provider-manager.js";
import type { MetricsCollector } from "../dashboard/metrics.js";
import type { RateLimiter } from "../security/rate-limiter.js";
import type {
  ExecutionTraceSource,
  RoutingDecision,
  TaskClassification,
} from "../agent-core/routing/routing-types.js";
import type { TaskUsageEvent } from "../tasks/types.js";
import { AgentPhase } from "./agent-state.js";
import {
  buildProviderIntelligence,
  type ModelIntelligenceLookup,
} from "./providers/provider-knowledge.js";
import { canonicalizeProviderName, providerRecordKey } from "./providers/provider-identity.js";
import { ProviderHealthRegistry } from "./providers/provider-health.js";
import { createCatalogVersion } from "./supervisor/supervisor-types.js";
import { TaskClassifier } from "../agent-core/routing/task-classifier.js";
import { stripVisibleProviderArtifacts } from "./orchestrator-text-utils.js";
import { seatModelKey } from "./providers/selection/conversation-hold.js";
import { pickedProvider, type Substitution } from "./providers/selection/model-selector.js";
import { substitutedReviewer } from "./providers/selection/reviewer-choice.js";
import { TASK_TYPE_TO_WORKLOAD } from "./providers/selection/model-verdicts.js";

// ─── Types ────────────────────────────────────────────────────────────────────

export type SupervisorRole = "planner" | "executor" | "reviewer" | "synthesizer";

export interface SupervisorAssignment {
  role: SupervisorRole;
  providerName: string;
  modelId?: string;
  provider: IAIProvider;
  reason: string;
  traceSource?: ExecutionTraceSource;
  assignmentVersion?: number;
  catalogVersion?: string;
  /**
   * audited 2026-09-02: the chain member that actually served the turn this
   * assignment was used for (from ProviderResponse.servedBy). `providerName`
   * stays the router's pick; telemetry attributes to this when present.
   */
  servedBy?: ProviderServedBy;
  /** Set when model selection chose this assignment's model in place of another. */
  substitution?: Substitution;
}

export interface SupervisorExecutionStrategy {
  task: TaskClassification;
  planner: SupervisorAssignment;
  executor: SupervisorAssignment;
  reviewer: SupervisorAssignment;
  synthesizer: SupervisorAssignment;
  usesMultipleProviders: boolean;
  /**
   * Every role is bound to ONE provider that must serve the turn alone: the user's hard pin,
   * or a supervisor-assigned node pin. Only this may run on the bare provider. A soft
   * preference that happens to route every role to one provider (`usesMultipleProviders`
   * false) is not a pin, and still fails over to a healthy sibling within the turn.
   */
  providerPinned?: boolean;
}

/**
 * Readonly context interface carrying the Orchestrator fields
 * needed by supervisor-routing standalone functions.
 */
export interface SupervisorRoutingContext {
  readonly providerManager: ProviderManager;
  readonly providerRouter?: {
    resolve(
      task: TaskClassification,
      phase: string | undefined,
      opts: { identityKey: string; taskDescription?: string; projectWorldFingerprint?: string },
    ): { provider: string; reason: string; model?: string; assignmentVersion?: number };
    resolveWithCatalog?(
      task: TaskClassification,
      phase: string | undefined,
      opts: { identityKey: string; taskDescription?: string; projectWorldFingerprint?: string },
    ): { provider: string; reason: string; model?: string; assignmentVersion?: number };
    recordDecision?(decision: RoutingDecision): void;
  };
  readonly modelIntelligence?: ModelIntelligenceLookup;
  readonly metrics?: MetricsCollector;
  readonly rateLimiter?: RateLimiter;
  readonly taskClassifier: TaskClassifier;
}

// ─── Regex ────────────────────────────────────────────────────────────────────

const INTERNAL_DECISION_LINE_RE =
  /^\s*\*{0,2}(DONE_WITH_SUGGESTIONS|DONE|REPLAN|CONTINUE)\*{0,2}\s*$/gim;

// ─── Functions ────────────────────────────────────────────────────────────────

/**
 * Record a selection the router did not score — an explicit hard pin, or a
 * fallback to the current worker — so the routing history (`/routing info`,
 * the dashboard) names the provider that actually runs, not only the ones the
 * router picked.
 */
function recordUnscoredSelection(
  ctx: SupervisorRoutingContext,
  task: TaskClassification,
  identityKey: string,
  provider: string,
  reason: string,
): void {
  ctx.providerRouter?.recordDecision?.({ provider, reason, task, timestamp: Date.now(), identityKey });
}

export function buildStaticSupervisorAssignment(
  role: SupervisorRole,
  providerName: string,
  modelId: string | undefined,
  provider: IAIProvider,
  reason: string,
  traceSource?: ExecutionTraceSource,
  metadata?: {
    assignmentVersion?: number;
    catalogVersion?: string;
  },
): SupervisorAssignment {
  return {
    role,
    providerName,
    modelId,
    provider,
    reason,
    traceSource,
    assignmentVersion: metadata?.assignmentVersion,
    catalogVersion: metadata?.catalogVersion,
  };
}

export function buildCatalogAssignmentMetadata(
  ctx: SupervisorRoutingContext,
  providerName: string,
  modelId: string | undefined,
  identityKey: string,
  assignmentVersion?: number,
): {
  assignmentVersion?: number;
  catalogVersion?: string;
} {
  const canonicalProviderName = canonicalizeProviderName(providerName) ?? providerName.trim().toLowerCase();
  const routingMetadata = ctx.providerManager.getRoutingMetadata?.(
    canonicalProviderName,
    modelId,
    identityKey,
  );

  if (!routingMetadata) {
    return {
      assignmentVersion,
      catalogVersion: createCatalogVersion({
        provider: canonicalProviderName,
        model: modelId,
        updatedAt: undefined,
        stale: false,
        degraded: false,
      }),
    };
  }

  return {
    assignmentVersion: assignmentVersion ?? routingMetadata.assignmentVersion,
    catalogVersion: createCatalogVersion({
      provider: routingMetadata.provider,
      model: routingMetadata.model,
      updatedAt: routingMetadata.catalog.updatedAt,
      stale: routingMetadata.catalog.stale,
      degraded: routingMetadata.catalog.degraded,
    }),
  };
}

export function getProviderByNameOrFallback(
  ctx: SupervisorRoutingContext,
  providerName: string | undefined,
  fallbackProviderName: string,
  fallbackProvider: IAIProvider,
  modelId?: string,
): { providerName: string; provider: IAIProvider; usedFallback: boolean } {
  const normalizedName = canonicalizeProviderName(providerName) ?? providerName?.trim().toLowerCase();
  const normalizedFallbackName =
    canonicalizeProviderName(fallbackProviderName)
    ?? canonicalizeProviderName(fallbackProvider.name)
    ?? fallbackProviderName.trim().toLowerCase();
  // Thread the routed/active model through so the built provider runs THAT model
  // instead of its static default — matching buildTaskAwareProvider, which passes
  // getProviderByName(primaryName, modelId). Without it the synthesis /
  // visibility-review / null-fallback paths silently carry the provider's default.
  const byName = normalizedName ? ctx.providerManager.getProviderByName?.(normalizedName, modelId) : null;
  // ORC-20: when the named provider cannot be built, the FALLBACK runs — so the
  // assignment carries the fallback's name. Keeping the requested name made
  // usage, cost, telemetry and consensus reviewer choice describe a provider
  // that was never called.
  return byName
    ? { providerName: normalizedName!, provider: byName, usedFallback: false }
    : { providerName: normalizedFallbackName, provider: fallbackProvider, usedFallback: true };
}

/**
 * The seat an assignment names when the provider came from `getProvider`: that
 * object is usually a fallback chain, whose own name is no seat.
 */
export function activeSeatName(ctx: SupervisorRoutingContext, identityKey: string, provider: IAIProvider): string {
  const active = ctx.providerManager.getActiveInfo?.(identityKey)?.providerName;
  return canonicalizeProviderName(active) ?? active ?? provider.name;
}

export function resolveProviderModelId(
  ctx: SupervisorRoutingContext,
  providerName: string,
  identityKey: string,
): string | undefined {
  const normalizedProvider = canonicalizeProviderName(providerName) ?? providerName.trim().toLowerCase();
  const activeInfo = ctx.providerManager.getActiveInfo?.(identityKey);
  const activeProviderName = canonicalizeProviderName(activeInfo?.providerName) ?? activeInfo?.providerName;
  if (activeProviderName === normalizedProvider && activeInfo?.model) {
    return activeInfo.model;
  }

  const executionCandidate = ctx.providerManager
    .listExecutionCandidates?.(identityKey)
    .find((candidate) => (canonicalizeProviderName(candidate.name) ?? candidate.name) === normalizedProvider);
  if (executionCandidate?.defaultModel) {
    return executionCandidate.defaultModel;
  }

  const availableCandidate = ctx.providerManager
    .listAvailable?.()
    .find((candidate) => (canonicalizeProviderName(candidate.name) ?? candidate.name) === normalizedProvider);
  return availableCandidate?.defaultModel;
}

export function resolveSupervisorAssignment(
  ctx: SupervisorRoutingContext,
  role: SupervisorRole,
  task: TaskClassification,
  phase: string | undefined,
  identityKey: string,
  fallbackName: string,
  fallbackProvider: IAIProvider,
  taskDescription?: string,
  projectWorldFingerprint?: string,
): SupervisorAssignment {
  const activeInfo = ctx.providerManager.getActiveInfo?.(identityKey);
  const canonicalFallbackName = canonicalizeProviderName(fallbackName) ?? fallbackName.trim().toLowerCase();
  if (activeInfo?.selectionMode === "strada-hard-pin") {
    const pinnedProviderName = canonicalizeProviderName(activeInfo.providerName) ?? activeInfo.providerName;
    // getProvider() throws ProviderError(HARD_PIN_UNAVAILABLE) when the pinned
    // provider can no longer be built (e.g. rotated/removed credentials). That
    // throw must not escape resolveSupervisorAssignment — degrade to the fallback
    // worker with an explanatory reason instead.
    try {
      const pinned = buildStaticSupervisorAssignment(
        role,
        pinnedProviderName,
        activeInfo.model,
        ctx.providerManager.getProvider(identityKey),
        `honored the explicit user hard pin for ${role}`,
        "supervisor-strategy",
        buildCatalogAssignmentMetadata(
          ctx,
          pinnedProviderName,
          activeInfo.model,
          identityKey,
        ),
      );
      recordUnscoredSelection(ctx, task, identityKey, pinned.providerName, pinned.reason);
      return pinned;
    } catch {
      const modelId = resolveProviderModelId(ctx, fallbackName, identityKey);
      recordUnscoredSelection(
        ctx,
        task,
        identityKey,
        canonicalFallbackName,
        "hard-pinned provider unavailable, reusing the current worker",
      );
      return buildStaticSupervisorAssignment(
        role,
        canonicalFallbackName,
        modelId,
        fallbackProvider,
        "hard-pinned provider unavailable, reusing the current worker",
        undefined,
        buildCatalogAssignmentMetadata(ctx, canonicalFallbackName, modelId, identityKey),
      );
    }
  }

  if (!ctx.providerRouter) {
    const modelId = resolveProviderModelId(ctx, fallbackName, identityKey);
    return buildStaticSupervisorAssignment(
      role,
      fallbackName,
      modelId,
      fallbackProvider,
      "routing unavailable, reusing the current worker",
      undefined,
      buildCatalogAssignmentMetadata(ctx, fallbackName, modelId, identityKey),
    );
  }

  try {
    const routed =
      "resolveWithCatalog" in ctx.providerRouter &&
      typeof ctx.providerRouter.resolveWithCatalog === "function"
        ? ctx.providerRouter.resolveWithCatalog(task, phase, {
          identityKey,
          taskDescription,
          projectWorldFingerprint,
        })
        : ctx.providerRouter.resolve(task, phase, {
          identityKey,
          taskDescription,
          projectWorldFingerprint,
        });
    const routedModel = "model" in routed && typeof routed.model === "string"
      ? routed.model
      : undefined;
    const resolved = getProviderByNameOrFallback(
      ctx,
      routed.provider,
      canonicalFallbackName,
      fallbackProvider,
      routedModel,
    );
    // ORC-20: the routed model belongs to the routed provider; a fallback runs its own.
    const modelId = (resolved.usedFallback ? undefined : routedModel)
      ?? resolveProviderModelId(ctx, resolved.providerName, identityKey);
    const reason = resolved.usedFallback && routed.provider
      ? `${routed.reason}; routed provider '${routed.provider}' is unavailable, reusing the current worker`
      : routed.reason;
    // The router recorded its pick; when that pick cannot run, record the worker that will.
    if (resolved.usedFallback) {
      recordUnscoredSelection(ctx, task, identityKey, resolved.providerName, reason);
    }
    return buildStaticSupervisorAssignment(
      role,
      resolved.providerName,
      modelId,
      resolved.provider,
      reason,
      undefined,
      buildCatalogAssignmentMetadata(
        ctx,
        resolved.providerName,
        modelId,
        identityKey,
        "assignmentVersion" in routed && typeof routed.assignmentVersion === "number"
          ? routed.assignmentVersion
          : undefined,
      ),
    );
  } catch {
    // Routing failure is non-fatal — use fallback provider
  }

  const modelId = resolveProviderModelId(ctx, fallbackName, identityKey);
  recordUnscoredSelection(
    ctx,
    task,
    identityKey,
    canonicalFallbackName,
    "routing fallback, reusing the current worker",
  );
  return buildStaticSupervisorAssignment(
    role,
    canonicalFallbackName,
    modelId,
    fallbackProvider,
    "routing fallback, reusing the current worker",
    undefined,
    buildCatalogAssignmentMetadata(ctx, canonicalFallbackName, modelId, identityKey),
  );
}

/**
 * The chooser's substitution for the worker conversation: planner, executor and
 * synthesizer, judged against the executor. A reviewer is a call of its own and
 * stays as routed, unless it is the pick itself.
 */
function withModelSelection(
  ctx: SupervisorRoutingContext,
  strategy: SupervisorExecutionStrategy,
  identityKey: string,
): SupervisorExecutionStrategy {
  const worker = strategy.executor;
  const chosen = pickedProvider(ctx.providerManager, {
    kind: TASK_TYPE_TO_WORKLOAD[strategy.task.type],
    seat: worker.providerName,
    model: worker.modelId,
    identityKey,
    task: strategy.task,
  });
  if (!chosen) return strategy;
  const { pick, baseline, provider } = chosen;
  const picked = (assignment: SupervisorAssignment): SupervisorAssignment => ({
    ...buildStaticSupervisorAssignment(
      assignment.role,
      pick.seat,
      pick.model,
      provider,
      `model selection: ${pick.why}`,
      undefined,
      buildCatalogAssignmentMetadata(ctx, pick.seat, pick.model, identityKey),
    ),
    substitution: { pick, baseline },
  });
  const planner = picked(strategy.planner);
  const executor = picked(strategy.executor);
  const synthesizer = picked(strategy.synthesizer);
  // The pick must not review its own work: review then stays with what it replaced.
  const reviewsItself = seatModelKey(strategy.reviewer.providerName, strategy.reviewer.modelId ?? "")
    === seatModelKey(pick.seat, pick.model);
  const reviewer: SupervisorAssignment = reviewsItself
    ? { ...worker, role: "reviewer", reason: "kept review on the model the worker's substitute replaced" }
    : strategy.reviewer;
  const served = [planner, executor, reviewer, synthesizer]
    .map((assignment) => seatModelKey(assignment.providerName, assignment.modelId ?? ""));
  return { ...strategy, planner, executor, reviewer, synthesizer, usesMultipleProviders: new Set(served).size > 1 };
}

export function buildSupervisorExecutionStrategy(
  ctx: SupervisorRoutingContext,
  prompt: string,
  identityKey: string,
  fallbackProvider: IAIProvider,
  projectWorldFingerprint?: string,
): SupervisorExecutionStrategy {
  const task = ctx.taskClassifier.classify(prompt);
  const activeInfo = ctx.providerManager.getActiveInfo?.(identityKey);
  if (activeInfo?.selectionMode === "strada-hard-pin") {
    const pinnedProviderName = canonicalizeProviderName(activeInfo.providerName) ?? activeInfo.providerName;
    const metadata = buildCatalogAssignmentMetadata(
      ctx,
      pinnedProviderName,
      activeInfo.model,
      identityKey,
    );
    // Every role runs on the pin; one entry per turn says so.
    recordUnscoredSelection(ctx, task, identityKey, pinnedProviderName, "honored the explicit user hard pin");
    const buildPinnedAssignment = (
      role: SupervisorRole,
      reason: string,
    ): SupervisorAssignment =>
      buildStaticSupervisorAssignment(
        role,
        pinnedProviderName,
        activeInfo.model,
        fallbackProvider,
        reason,
        "supervisor-strategy",
        metadata,
      );

    return {
      task,
      planner: buildPinnedAssignment(
        "planner",
        "honored the explicit user hard pin for planning",
      ),
      executor: buildPinnedAssignment(
        "executor",
        "honored the explicit user hard pin for execution",
      ),
      reviewer: buildPinnedAssignment(
        "reviewer",
        "honored the explicit user hard pin for review",
      ),
      synthesizer: buildPinnedAssignment(
        "synthesizer",
        "honored the explicit user hard pin for synthesis",
      ),
      usesMultipleProviders: false,
      providerPinned: true,
    };
  }
  const fallbackProviderName =
    canonicalizeProviderName(activeInfo?.providerName)
    ?? canonicalizeProviderName(fallbackProvider.name)
    ?? fallbackProvider.name.trim().toLowerCase();
  const selected = getProviderByNameOrFallback(
    ctx,
    activeInfo?.providerName,
    fallbackProviderName,
    fallbackProvider,
    activeInfo?.model,
  );
  const selectedProviderName = selected.providerName;
  const selectedProvider = selected.provider;

  const planner = resolveSupervisorAssignment(
    ctx,
    "planner",
    { ...task, type: "planning" },
    "planning",
    identityKey,
    selectedProviderName,
    selectedProvider,
    prompt,
    projectWorldFingerprint,
  );

  const executor = resolveSupervisorAssignment(
    ctx,
    "executor",
    task,
    "executing",
    identityKey,
    selectedProviderName,
    selectedProvider,
    prompt,
    projectWorldFingerprint,
  );

  let reviewer = resolveSupervisorAssignment(
    ctx,
    "reviewer",
    { ...task, type: "code-review" },
    "reflecting",
    identityKey,
    planner.providerName,
    planner.provider,
    prompt,
    projectWorldFingerprint,
  );
  if (
    reviewer.providerName === executor.providerName &&
    planner.providerName !== executor.providerName
  ) {
    reviewer = buildStaticSupervisorAssignment(
      "reviewer",
      planner.providerName,
      planner.modelId,
      planner.provider,
      "reused the planning worker as reviewer to keep execution and review separated",
      undefined,
      {
        assignmentVersion: planner.assignmentVersion,
        catalogVersion: planner.catalogVersion,
      },
    );
  }

  let synthesizer = resolveSupervisorAssignment(
    ctx,
    "synthesizer",
    { ...task, type: "simple-question" },
    undefined,
    identityKey,
    reviewer.providerName,
    reviewer.provider,
    prompt,
    projectWorldFingerprint,
  );
  if (synthesizer.providerName === executor.providerName) {
    if (reviewer.providerName !== executor.providerName) {
      synthesizer = buildStaticSupervisorAssignment(
        "synthesizer",
        reviewer.providerName,
        reviewer.modelId,
        reviewer.provider,
        "reused the reviewer as the user-facing synthesis worker to keep execution separate",
        undefined,
        {
          assignmentVersion: reviewer.assignmentVersion,
          catalogVersion: reviewer.catalogVersion,
        },
      );
    } else if (planner.providerName !== executor.providerName) {
      synthesizer = buildStaticSupervisorAssignment(
        "synthesizer",
        planner.providerName,
        planner.modelId,
        planner.provider,
        "reused the planner as the user-facing synthesis worker to keep execution separate",
        undefined,
        {
          assignmentVersion: planner.assignmentVersion,
          catalogVersion: planner.catalogVersion,
        },
      );
    }
  }

  const uniqueProviders = new Set([
    planner.providerName,
    executor.providerName,
    reviewer.providerName,
    synthesizer.providerName,
  ]);

  return withModelSelection(ctx, {
    task,
    planner,
    executor,
    reviewer,
    synthesizer,
    usesMultipleProviders: uniqueProviders.size > 1,
  }, identityKey);
}

function getSupervisorAssignmentForPhase(
  strategy: SupervisorExecutionStrategy,
  phase: AgentPhase,
): SupervisorAssignment {
  switch (phase) {
    case AgentPhase.PLANNING:
    case AgentPhase.REPLANNING:
      return strategy.planner;
    case AgentPhase.REFLECTING:
      return strategy.reviewer;
    case AgentPhase.EXECUTING:
    case AgentPhase.COMPLETE:
    case AgentPhase.FAILED:
    default:
      return strategy.executor;
  }
}

export function getPinnedToolTurnAssignment(
  strategy: SupervisorExecutionStrategy,
  phase: AgentPhase,
  pinnedProvider: SupervisorAssignment | null,
): SupervisorAssignment {
  if (!pinnedProvider || phase === AgentPhase.COMPLETE || phase === AgentPhase.FAILED) {
    return getSupervisorAssignmentForPhase(strategy, phase);
  }

  const role = getSupervisorAssignmentForPhase(strategy, phase).role;
  const pinned = buildStaticSupervisorAssignment(
    role,
    pinnedProvider.providerName,
    pinnedProvider.modelId,
    pinnedProvider.provider,
    "kept the active tool-turn provider pinned to preserve provider-specific tool context",
    "tool-turn-affinity",
    {
      assignmentVersion: pinnedProvider.assignmentVersion,
      catalogVersion: pinnedProvider.catalogVersion,
    },
  );
  return pinnedProvider.substitution ? { ...pinned, substitution: pinnedProvider.substitution } : pinned;
}

export function buildSupervisorRolePrompt(
  ctx: SupervisorRoutingContext,
  strategy: SupervisorExecutionStrategy,
  assignment: SupervisorAssignment,
): string {
  const providerCapabilities = ctx.providerManager.getProviderCapabilities?.(
    assignment.providerName,
    assignment.modelId,
  );
  const lines = [
    "## Orchestrator Assignment",
    "Strada Brain has already analyzed the user request and owns the overall decision-making.",
    "You are serving as a worker inside that orchestrated execution plan.",
    `Current worker role: ${assignment.role}`,
    "",
    "Execution strategy:",
    `- Planner: ${strategy.planner.providerName} (${strategy.planner.reason})`,
    `- Executor: ${strategy.executor.providerName} (${strategy.executor.reason})`,
    `- Reviewer: ${strategy.reviewer.providerName} (${strategy.reviewer.reason})`,
    `- Synthesizer: ${strategy.synthesizer.providerName} (${strategy.synthesizer.reason})`,
    "",
    "Role contract:",
    "- Do not emit internal tool-run checklists or instructions telling Strada which tools to invoke next. Use tools directly or return only phase-appropriate analysis.",
  ];

  switch (assignment.role) {
    case "planner":
      lines.push(
        "- Produce or revise the plan only.",
        "- Do not take over the full user conversation.",
        "- Give the executor concrete, verifiable steps.",
      );
      break;
    case "executor":
      lines.push(
        "- Execute the current plan and use tools when needed.",
        "- Do not treat your draft as the final user-facing answer.",
        "- Leave final presentation to the synthesizer unless the orchestrator explicitly surfaces a blocker.",
        "- If the task is still locally inspectable, do not hand it back to the user as a clarification request.",
      );
      break;
    case "reviewer":
      lines.push(
        "- Evaluate progress, verification, and failure signals.",
        "- Decide whether execution should continue, replan, or complete.",
        "- Do not rewrite the whole conversation as the final user answer.",
        "- Decide whether ambiguity is internally resolvable or truly requires user clarification.",
      );
      break;
    case "synthesizer":
      lines.push(
        "- Produce the final user-facing response for the orchestrator.",
        "- Preserve verified facts and blockers only.",
        "- Never mention internal control markers or provider identities.",
        "- Only ask the user a clarifying question when clarification review explicitly approved it.",
      );
      break;
  }

  return `\n\n${lines.join("\n")}\n${buildProviderIntelligence(
    assignment.providerName,
    assignment.modelId,
    ctx.modelIntelligence,
    providerCapabilities,
    assignment.providerName,
  )}\n`;
}

export function resolveConsensusReviewAssignment(
  ctx: SupervisorRoutingContext,
  preferredReviewer: SupervisorAssignment,
  currentAssignment: SupervisorAssignment,
  identityKey: string,
): SupervisorAssignment | null {
  const routed = routedConsensusReviewer(ctx, preferredReviewer, currentAssignment, identityKey);
  return routed && substitutedReviewer(ctx, routed, currentAssignment, identityKey, "other-seat");
}

function routedConsensusReviewer(
  ctx: SupervisorRoutingContext,
  preferredReviewer: SupervisorAssignment,
  currentAssignment: SupervisorAssignment,
  identityKey: string,
): SupervisorAssignment | null {
  // Compared by seat: the executor carries the chain's spelling ("anthropic")
  // while listRoutable names the same seat "claude", so the Claude seat was
  // picked to review its own work as the "cross-provider" reviewer.
  const currentSeat = providerRecordKey(currentAssignment.providerName);
  // The reviewer runs BARE, as the node verifier's does. getProviderByName
  // hands out a chain whose tail is the rest of the operator chain, the
  // executor's seat among it: when the head failed at call time the executor
  // answered its own review, still recorded under the head's name. A bare
  // provider has no chain to step past a bench either, so a benched seat is
  // not offered.
  const health = ProviderHealthRegistry.getInstance();
  if (providerRecordKey(preferredReviewer.providerName) !== currentSeat) {
    const provider = health.isAvailable(preferredReviewer.providerName)
      ? ctx.providerManager.getPrimaryProviderByName?.(preferredReviewer.providerName, preferredReviewer.modelId)
      : null;
    if (provider) {
      return { ...preferredReviewer, provider };
    }
  }

  // What may route, not every credential: under a strict chain the first
  // credentialed outsider was picked, refused, and the review dropped while a
  // chain sibling could have given it.
  for (const candidate of ctx.providerManager.listRoutable?.() ?? ctx.providerManager.listAvailable()) {
    if (providerRecordKey(candidate.name) === currentSeat || !health.isAvailable(candidate.name)) {
      continue;
    }
    const fallbackReviewProviderName =
      canonicalizeProviderName(candidate.name) ?? candidate.name.trim().toLowerCase();
    const fallbackReviewModelId = resolveProviderModelId(ctx, candidate.name, identityKey);
    const fallbackReviewProvider =
      ctx.providerManager.getPrimaryProviderByName?.(fallbackReviewProviderName, fallbackReviewModelId);
    // ORC-20: a seat that cannot be built is no reviewer, and the next one is
    // tried; nothing else stands in for it, or "cross-provider" review would
    // be the current provider checking itself under another name.
    if (!fallbackReviewProvider) {
      continue;
    }
    return buildStaticSupervisorAssignment(
      "reviewer",
      fallbackReviewProviderName,
      fallbackReviewModelId,
      fallbackReviewProvider,
      "selected an alternate reviewer to keep consensus verification cross-provider",
      undefined,
      buildCatalogAssignmentMetadata(
        ctx,
        fallbackReviewProviderName,
        fallbackReviewModelId,
        identityKey,
      ),
    );
  }
  return null;
}

export function recordProviderUsage(
  ctx: Pick<SupervisorRoutingContext, "metrics" | "rateLimiter">,
  providerName: string,
  usage: ProviderResponse["usage"] | undefined,
  onUsage?: (usage: TaskUsageEvent) => void,
  modelId?: string,
): void {
  const inputTokens = usage?.inputTokens ?? 0;
  const outputTokens = usage?.outputTokens ?? 0;
  ctx.metrics?.recordTokenUsage(inputTokens, outputTokens, providerName);
  // audited 2026-09-02: modelId was echoed on the usage event but withheld from
  // the rate limiter, which is what prices the run. A "-free" model was billed
  // at the provider's table rate and the budget wall measured money nobody paid.
  ctx.rateLimiter?.recordTokenUsage(inputTokens, outputTokens, providerName, modelId, {
    ...(usage?.cacheCreationInputTokens === undefined ? {} : { cacheCreationInputTokens: usage.cacheCreationInputTokens }),
    ...(usage?.cacheReadInputTokens === undefined ? {} : { cacheReadInputTokens: usage.cacheReadInputTokens }),
  });
  onUsage?.({
    provider: providerName,
    model: modelId,
    inputTokens,
    outputTokens,
    cacheCreationInputTokens: usage?.cacheCreationInputTokens,
    cacheReadInputTokens: usage?.cacheReadInputTokens,
  });
}

export function stripInternalDecisionMarkers(text: string | null | undefined): string {
  if (!text) {
    return "";
  }
  return stripVisibleProviderArtifacts(
    text.replace(INTERNAL_DECISION_LINE_RE, "").trim(),
  );
}
