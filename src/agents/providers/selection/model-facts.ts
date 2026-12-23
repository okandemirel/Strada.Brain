/**
 * What is known about a model, and who wins when two sources disagree
 * (design section 2). The one rule every price here follows: an unknown price
 * is unknown. It is never 0, because 0 reads as free.
 */

import { isFreeModelId } from "../../../common/cost-model.js";

/** Providers that run on the operator's own machine: a call on them costs nothing. */
export const LOCAL_PROVIDERS: ReadonlySet<string> = new Set(["ollama", "llamacpp", "lmstudio", "vllm"]);

/**
 * A price as a feed or a cache states it, read as evidence.
 *
 * Free by rule (a "-free"/":free" id, or a local provider) is 0 whatever the
 * source says. Otherwise a missing price is unknown, and so is a 0: feeds write
 * 0 for models they have no price for.
 */
export function evidencedPrice(value: number | null | undefined, provider: string, model: string): number | undefined {
  if (isFreeModelId(model) || LOCAL_PROVIDERS.has(provider.toLowerCase())) return 0;
  return value === null || value === undefined || value === 0 ? undefined : value;
}
