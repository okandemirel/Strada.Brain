/**
 * The model of one delegated sub-agent (design sections 5 and 7). The tier spec
 * is the baseline. A tier the owner set, in the environment or on the dashboard,
 * stays as set. A cheap-tier delegation that reviews nothing is low-risk work,
 * so it is where a newcomer may be tried.
 */

import { TaskClassifier } from "../../../agent-core/routing/task-classifier.js";
import type { ModelTier } from "../../multi/delegation/delegation-types.js";
import type { TierRouter } from "../../multi/delegation/tier-router.js";
import { providerRecordKey } from "../provider-identity.js";
import type { PickedProviders } from "./model-selector.js";
import { chooseForRun } from "./run-choice.js";
import { TASK_TYPE_TO_WORKLOAD } from "./model-verdicts.js";

const classifier = new TaskClassifier();

/** DELEGATION_TIER_<TIER> in the environment, or a dashboard override of the tier or the type. */
export function tierPinned(
  tier: ModelTier,
  router: Partial<Pick<TierRouter, "getOverride">> | undefined,
  type?: string,
): boolean {
  if (process.env[`DELEGATION_TIER_${String(tier).toUpperCase()}`]?.trim()) return true;
  return router?.getOverride?.(tier) !== undefined || (type !== undefined && router?.getOverride?.(type) !== undefined);
}

export interface DelegationChoiceRequest {
  /** The sub-agent's run id. */
  readonly run: string;
  readonly tier: ModelTier;
  readonly type: string;
  readonly task: string;
  /** Set on a retry at a higher tier, which is never a trial. */
  readonly escalatedFrom?: ModelTier;
  /** What the tier resolved to today. */
  readonly baseline: { readonly name: string; readonly model: string };
}

/** What the sub-agent runs instead of its tier's model; undefined when the tier's stands. */
export function delegationModelChoice(
  providers: PickedProviders,
  router: Partial<Pick<TierRouter, "getOverride">> | undefined,
  request: DelegationChoiceRequest,
): { readonly name: string; readonly model: string } | undefined {
  const { run, tier, type, escalatedFrom, baseline } = request;
  if (tierPinned(tier, router, type)) return undefined;
  const task = classifier.classify(request.task);
  const review = /review/iu.test(type);
  const kind = review ? "review" : TASK_TYPE_TO_WORKLOAD[task.type];
  const substitution = chooseForRun(providers, run, {
    kind,
    // Reviewing is not measured, so only a strong record over all work may take it.
    role: kind === "review" ? "unmeasured" : "worker",
    seat: providerRecordKey(baseline.name),
    model: baseline.model,
    identityKey: `delegation-${run}`,
    tier,
    trial: tier === "cheap" && !escalatedFrom && kind !== "review",
    task,
  });
  return substitution && { name: substitution.pick.seat, model: substitution.pick.model };
}
