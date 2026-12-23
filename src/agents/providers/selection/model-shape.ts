/**
 * A model's request shape, laid over its provider class's declaration (design
 * section 3). Facts turn a request field off, never on: a feed that says a
 * model takes `response_format` does not make a seat send it.
 *
 * The overlay is live. Providers are built before the feeds are loaded and are
 * cached for the life of the process, so `capabilities` reads the facts each
 * time. A leaf module: provider-registry and the fallback chain import it.
 */

import type { ProviderCapabilities } from "../provider-core.interface.js";
import type { ModelFacts } from "./model-facts.js";

export type ModelShapeFacts = Pick<ModelFacts, "contextWindow" | "maxOutputTokens" | "supportsVision" | "reasoningEfforts"> & {
  /** Only `false` is read. */
  readonly structuredOutput?: boolean;
};

type ModelShapeLookup = (seat: string, model: string) => ModelShapeFacts | undefined;

let shapeLookup: ModelShapeLookup | undefined;

/** Install the lookup; the returned function removes it unless another has replaced it. */
export function installModelShapeLookup(lookup: ModelShapeLookup): () => void {
  shapeLookup = lookup;
  return () => {
    if (shapeLookup === lookup) shapeLookup = undefined;
  };
}

/**
 * `base` as this model narrows it.
 *
 * `capFromFacts`: the class's output cap is itself a guess about the model
 * (Claude's catalogue, 8,192 for an id it does not list), so the stated cap
 * replaces it. Every other class declares a cap measured or configured for its
 * endpoint, which a fact may lower and never raise.
 */
export function shapeCapabilities(
  base: ProviderCapabilities,
  facts: ModelShapeFacts | undefined,
  capFromFacts: boolean,
): ProviderCapabilities {
  if (!facts) return base;
  const { contextWindow: window, maxOutputTokens: cap, reasoningEfforts: efforts } = facts;
  const effort = base.reasoningEffort;
  return {
    ...base,
    maxTokens: cap === undefined ? base.maxTokens : capFromFacts ? cap : Math.min(base.maxTokens, cap),
    contextWindow: window === undefined ? base.contextWindow : Math.min(base.contextWindow ?? window, window),
    vision: base.vision && facts.supportsVision !== false,
    structuredOutput: base.structuredOutput && facts.structuredOutput !== false,
    reasoningEffort: effort && efforts && !efforts.includes(effort) ? undefined : effort,
  };
}

/** Make `target.capabilities` computed on each read. An assignment replaces what it is computed from. */
function liveCapabilities(
  target: { readonly capabilities: ProviderCapabilities },
  read: (base: ProviderCapabilities) => ProviderCapabilities,
): void {
  let base = target.capabilities;
  Object.defineProperty(target, "capabilities", {
    configurable: true,
    enumerable: true,
    get: () => read(base),
    set: (next: ProviderCapabilities) => {
      base = next;
    },
  });
}

export function overlayModelShape(
  provider: { readonly capabilities: ProviderCapabilities },
  seat: string,
  model: string,
  capFromFacts: boolean,
): void {
  liveCapabilities(provider, (base) => shapeCapabilities(base, shapeLookup?.(seat, model), capFromFacts));
}

/** A chain's limits: the primary's cap, the widest window, and what some or every member can do. */
function aggregate(members: ReadonlyArray<{ readonly capabilities: ProviderCapabilities }>): ProviderCapabilities {
  const all = members.map((member) => member.capabilities);
  return {
    maxTokens: all[0]!.maxTokens,
    streaming: all.some((c) => c.streaming),
    structuredStreaming: all.some((c) => c.structuredStreaming),
    toolCalling: all.every((c) => c.toolCalling),
    vision: all.some((c) => c.vision),
    systemPrompt: all.every((c) => c.systemPrompt),
    contextWindow: Math.max(...all.map((c) => c.contextWindow ?? 0)),
    thinkingSupported: all.some((c) => c.thinkingSupported),
    specialFeatures: [...new Set(all.flatMap((c) => c.specialFeatures ?? []))],
  };
}

export function chainCapabilities(
  chain: { capabilities: ProviderCapabilities },
  members: ReadonlyArray<{ readonly capabilities: ProviderCapabilities }>,
): void {
  chain.capabilities = aggregate(members);
  liveCapabilities(chain, () => aggregate(members));
}
