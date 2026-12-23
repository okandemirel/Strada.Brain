/**
 * The provider a worker turn is sent to: the assignment's seat and model first,
 * then the router's other seats by task fitness. Beside orchestrator.ts, which
 * may not grow.
 */

import type { ExecutionPhase, TaskClassification } from "../../../agent-core/routing/routing-types.js";
import type { IAIProvider } from "../provider.interface.js";
import { failedInConversation, type PickedProviders, type Substitution } from "./model-selector.js";

export interface TaskAwareSeats {
  getProviderByName?(name: string, model?: string): IAIProvider | null;
  getPrimaryProviderByName?(name: string, model?: string): IAIProvider | null;
  buildResilientProviderWithOrder?(order: string[], primaryModel?: string): IAIProvider | null;
  buildPickedProvider?: PickedProviders["buildPickedProvider"];
}

export interface TaskAwareRouter {
  resolveRanked(
    task: TaskClassification,
    phase?: ExecutionPhase,
    options?: { identityKey?: string },
  ): string[];
}

export interface TaskAwareOptions {
  readonly modelId?: string;
  readonly identityKey?: string;
  readonly pinned?: boolean;
  /** The assignment's model was substituted: it is sent with what it stands in for behind it. */
  readonly substitution?: Substitution;
}

export function taskAwareProvider(
  seats: TaskAwareSeats,
  router: TaskAwareRouter | undefined,
  primaryName: string,
  task?: TaskClassification,
  phase?: string,
  options?: TaskAwareOptions,
): IAIProvider | null {
  let modelId = options?.modelId;
  // An assigned run is pinned to its pick, and still falls back to what it stood in for.
  const substitution = options?.pinned === true && !options.substitution?.assigned ? undefined : options?.substitution;
  if (substitution && substitution.pick.seat === primaryName && substitution.pick.model === modelId) {
    const { pick, baseline } = substitution;
    const rest = substitution.assigned ? [] : rankedSeats(router, task, phase, options?.identityKey);
    // It failed this conversation: the turn goes to what it stood in for, as a
    // chain still, so the reply says which model did the work.
    const runs = failedInConversation(pick.seat, pick.model) ? { ...baseline, newcomer: false, accountListedModel: false, why: "" } : pick;
    return seats.buildPickedProvider?.(runs, baseline, rest) ?? null;
  }

  // Honor a PINNED strategy (user hard pin, supervisor node pin) exactly: materialize the
  // BARE pinned provider AND model (getPrimaryProviderByName → buildPrimaryProvider, the same
  // strict materialization ProviderManager.getProvider uses for hard pins). getProviderByName
  // would build a resilient FALLBACK CHAIN over the pin — which both ignores the pin and,
  // worse, can silently re-send a PRIVATE/local-pinned conversation to a cloud sibling when
  // the pinned model stalls (trio-review HIGH). `?? null` (NOT the chain) on a missing
  // method: the caller's `?? currentProvider` then uses the assignment provider, which for a
  // hard pin IS the strictly-materialized pin.
  // Keyed on the pin, not on `usesMultipleProviders === false`: a soft `/model` preference
  // routes every role to one provider too, and taking this branch for it left the turn on the
  // bare preferred provider — a 503 blocked the task while a healthy sibling sat idle.
  if (options?.pinned === true) {
    return seats.getPrimaryProviderByName?.(primaryName, modelId) ?? null;
  }
  // No router / no task classification → keep v1's resilient single-name materialization.
  if (!router || !task) {
    return seats.getProviderByName?.(primaryName, modelId) ?? null;
  }

  try {
    const rankedOrder = router.resolveRanked(
      task,
      phase as ExecutionPhase | undefined,
      options?.identityKey ? { identityKey: options.identityKey } : undefined,
    );
    if (rankedOrder.length <= 1) {
      return seats.getProviderByName?.(primaryName, modelId) ?? null;
    }

    // Ensure primary is first, then fill with router-ranked order
    const order = [primaryName];
    for (const name of rankedOrder) {
      if (!order.includes(name)) {
        order.push(name);
      }
    }

    return seats.buildResilientProviderWithOrder?.(order, modelId)
      ?? seats.getProviderByName?.(primaryName, modelId)
      ?? null;
  } catch {
    // Fallback to the selected provider + model on any router error
    return seats.getProviderByName?.(primaryName, modelId) ?? null;
  }
}

function rankedSeats(
  router: TaskAwareRouter | undefined,
  task: TaskClassification | undefined,
  phase: string | undefined,
  identityKey: string | undefined,
): string[] | undefined {
  if (!router || !task) return undefined;
  try {
    const ranked = router.resolveRanked(task, phase as ExecutionPhase | undefined, identityKey ? { identityKey } : undefined);
    return ranked.length > 0 ? ranked : undefined;
  } catch {
    return undefined;
  }
}
