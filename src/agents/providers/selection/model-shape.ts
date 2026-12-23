/**
 * A model's request shape, laid over its provider class's declaration (design
 * section 3). Facts turn a request field off, never on: a feed that says a
 * model takes `response_format` does not make a seat send it. Only a probe that
 * sent the field to that (seat, model) does, or a rejection of it that turns it
 * off.
 *
 * The overlay is live. Providers are built before the feeds are loaded and are
 * cached for the life of the process, so `capabilities` reads the facts each
 * time. A leaf module: provider-registry and the fallback chain import it.
 */

import type { ProviderCapabilities } from "../provider-core.interface.js";
import { httpStatusOf } from "../provider-error-status.js";
import type { ModelFacts } from "./model-facts.js";

export type ModelShapeFacts = Pick<ModelFacts, "contextWindow" | "maxOutputTokens" | "supportsVision" | "reasoningEfforts" | "releaseDate"> & {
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

/** What a probe (or a rejection) established about `response_format` on a (seat, model). */
let probedFormat: ((seat: string, model: string) => boolean | undefined) | undefined;
let formatRefused: ((seat: string, model: string) => void) | undefined;

/** Install the roster's side; the returned function removes it unless another has replaced it. */
export function installProbedShape(
  responseFormat: (seat: string, model: string) => boolean | undefined,
  onRefused: (seat: string, model: string) => void,
): () => void {
  probedFormat = responseFormat;
  formatRefused = onRefused;
  return () => {
    if (probedFormat === responseFormat) probedFormat = formatRefused = undefined;
  };
}

/** The limits the seat's own list states for a model (design section 2: above the feeds). */
export type ServedLimits = (seat: string, model: string) => Pick<ModelShapeFacts, "contextWindow" | "maxOutputTokens"> | undefined;
let servedLimits: ServedLimits | undefined;

export function installServedLimits(lookup: ServedLimits): () => void {
  servedLimits = lookup;
  return () => {
    if (servedLimits === lookup) servedLimits = undefined;
  };
}

/** What is stated about a (seat, model): its list's limits over the feed row. */
export function statedFacts(seat: string, model: string): ModelShapeFacts | undefined {
  const feed = shapeLookup?.(seat, model);
  const listed = servedLimits?.(seat, model);
  const contextWindow = listed?.contextWindow ?? feed?.contextWindow;
  const maxOutputTokens = listed?.maxOutputTokens ?? feed?.maxOutputTokens;
  if (contextWindow === undefined && maxOutputTokens === undefined) return feed;
  return { ...feed, contextWindow, maxOutputTokens };
}

const identities = new WeakMap<object, { seat: string; model: string }>();
const refusers = new WeakSet<object>();

const FORMAT_FIELD = /response[_ ]format|json_schema|output_config|structured[ _-]?outputs?/iu;
/** Words that say the endpoint does not take the field, or its type. */
const NOT_TAKEN =
  /not (?:currently )?(?:supported|available|permitted|allowed)|unsupported|does(?: not|n't) support|is unavailable|unrecogni[sz]ed|unknown (?:parameter|field|name|argument)|must be one of/iu;
/** A complaint about one caller's schema, which the next caller's may not earn. */
const ABOUT_THE_SCHEMA = /invalid (?:json[ _])?schema|format\.schema|json_schema\.schema|additionalProperties|In context=/iu;

/** A 400 that names the structured-output field. For the probe, whose schema is known to be good. */
export function namesResponseFormat(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return httpStatusOf(error, message) === 400 && FORMAT_FIELD.test(message);
}

/** A 400 saying the endpoint does not take the field: what turns it off for good. */
export function isResponseFormatRejection(error: unknown): boolean {
  const message = error instanceof Error ? error.message : String(error);
  return namesResponseFormat(error) && NOT_TAKEN.test(message) && !ABOUT_THE_SCHEMA.test(message);
}

/** The endpoint refused the field: this instance stops sending it, and the roster learns it. */
export function noteResponseFormatRefused(provider: object): void {
  refusers.add(provider);
  const identity = identities.get(provider);
  if (identity) formatRefused?.(identity.seat, identity.model);
}

export function wasResponseFormatRefused(provider: object): boolean {
  return refusers.has(provider);
}

/** For the probe's own instance only: send the field whatever is known, to find out. */
export function forceResponseFormat(provider: { readonly capabilities: ProviderCapabilities }): void {
  Object.defineProperty(provider, "capabilities", {
    configurable: true,
    enumerable: true,
    writable: true,
    value: { ...provider.capabilities, structuredOutput: true },
  });
}

/**
 * `base` as this model narrows it.
 *
 * `capFromFacts`: the class's output cap is only a guess (8,192 for a Claude id
 * the catalogue does not list), so the stated cap replaces it. Every other cap
 * was measured, configured or catalogued, and a fact may lower it and never
 * raise it: too high is a 400 on every call.
 */
export function shapeCapabilities(
  base: ProviderCapabilities,
  facts: ModelShapeFacts | undefined,
  capFromFacts: boolean,
  probed?: boolean,
): ProviderCapabilities {
  if (!facts && probed === undefined) return base;
  const stated: ModelShapeFacts = facts ?? {};
  const { contextWindow: window, maxOutputTokens: cap, reasoningEfforts: efforts } = stated;
  const effort = base.reasoningEffort;
  return {
    ...base,
    maxTokens: cap === undefined ? base.maxTokens : capFromFacts ? cap : Math.min(base.maxTokens, cap),
    contextWindow: window === undefined ? base.contextWindow : Math.min(base.contextWindow ?? window, window),
    vision: base.vision && stated.supportsVision !== false,
    structuredOutput: probed ?? (base.structuredOutput && stated.structuredOutput !== false),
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
  identities.set(provider, { seat, model });
  liveCapabilities(provider, (base) =>
    shapeCapabilities(base, statedFacts(seat, model), capFromFacts, probedFormat?.(seat, model)));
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
