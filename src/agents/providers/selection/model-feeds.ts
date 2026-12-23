/**
 * The two public model feeds (LiteLLM, models.dev): fetching them under a size
 * limit, validating each row, and merging them. A feed is data: nothing here
 * ever uses a feed's endpoint or package field to reach a provider.
 */

import { z } from "zod";
import { getLogger } from "../../../utils/logger.js";
import { releaseStreamReader } from "../../../common/stream-reader.js";
import { providerRecordKey } from "../provider-identity.js";
import type { ModelInfo } from "../model-intelligence.js";
import { evidencedPrice, type ModelFactRow } from "./model-facts.js";

// ---------------------------------------------------------------------------
// Provider name inference
// ---------------------------------------------------------------------------

/** Best-effort mapping from a model id to a canonical provider name. */
function inferProvider(modelId: string, originalKey?: string): string {
  const id = modelId.toLowerCase();
  if (id.includes("claude")) return "claude";
  if (id.includes("gpt") || id.includes("o1") || id.includes("o3") || id.includes("o4")) return "openai";
  if (id.includes("gemini")) return "gemini";
  if (id.includes("deepseek")) return "deepseek";
  if (id.includes("qwen")) return "qwen";
  if (id.includes("kimi") || id.includes("moonshot")) return "kimi";
  if (id.includes("mistral") || id.includes("codestral") || id.includes("pixtral")) return "mistral";
  // If the original key starts with "ollama/", preserve "ollama" as provider
  if (originalKey && originalKey.toLowerCase().startsWith("ollama/")) return "ollama";
  if (id.includes("llama")) return "meta";
  if (id.includes("minimax")) return "minimax";
  if (id.includes("groq")) return "groq";
  return "unknown";
}

// ---------------------------------------------------------------------------
// Fetch limits
// ---------------------------------------------------------------------------

export const FETCH_TIMEOUT_MS = 10_000;
/** Maximum response body size (10 MB) to prevent OOM from malicious/corrupted upstream responses. */
const MAX_RESPONSE_BYTES = 10 * 1024 * 1024;

/**
 * Safely parse a fetch Response as JSON with a size limit.
 * Uses streaming body reader when available, falls back to response.json() for
 * environments where .body is not a ReadableStream (e.g., test mocks).
 * Throws if the response exceeds MAX_RESPONSE_BYTES.
 */
async function safeJsonParse<T>(response: Response, label: string): Promise<T> {
  // Check Content-Length header first (fast-reject)
  const contentLength = response.headers?.get?.("content-length");
  if (contentLength && Number(contentLength) > MAX_RESPONSE_BYTES) {
    throw new Error(`${label} response too large: ${contentLength} bytes (limit: ${MAX_RESPONSE_BYTES})`);
  }

  // Stream-read with size tracking for chunked/unknown-length responses
  if (response.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let totalBytes = 0;

    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        totalBytes += value.length;
        if (totalBytes > MAX_RESPONSE_BYTES) {
          reader.cancel();
          throw new Error(`${label} response too large: >${MAX_RESPONSE_BYTES} bytes`);
        }
        chunks.push(value);
      }
    } finally {
      releaseStreamReader(reader);
    }

    const decoder = new TextDecoder();
    const text = chunks.map(c => decoder.decode(c, { stream: true })).join("") + decoder.decode();
    return JSON.parse(text) as T;
  }

  // Fallback for environments without ReadableStream body (e.g., test mocks)
  return response.json() as Promise<T>;
}

export async function safeTextParse(response: Response, label: string): Promise<string> {
  const contentLength = response.headers?.get?.("content-length");
  if (contentLength && Number(contentLength) > MAX_RESPONSE_BYTES) {
    throw new Error(`${label} response too large: ${contentLength} bytes (limit: ${MAX_RESPONSE_BYTES})`);
  }

  if (response.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    const chunks: Uint8Array[] = [];
    let totalBytes = 0;

    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        totalBytes += value.length;
        if (totalBytes > MAX_RESPONSE_BYTES) {
          reader.cancel();
          throw new Error(`${label} response too large: >${MAX_RESPONSE_BYTES} bytes`);
        }
        chunks.push(value);
      }
    } finally {
      releaseStreamReader(reader);
    }

    const decoder = new TextDecoder();
    return chunks.map((chunk) => decoder.decode(chunk, { stream: true })).join("") + decoder.decode();
  }

  return response.text();
}

// ---------------------------------------------------------------------------
// Feed provider names
// ---------------------------------------------------------------------------

/**
 * Feed spellings of providers Strada knows under another name. LiteLLM and
 * models.dev each name providers their own way, and a row filed under
 * "together_ai" or "anthropic" was invisible to a lookup for "together" or
 * "claude", so those providers looked catalog-less.
 */
const FEED_PROVIDER_ALIASES: Readonly<Record<string, string>> = {
  anthropic: "claude",
  together_ai: "together",
  togetherai: "together",
  fireworks_ai: "fireworks",
  "fireworks-ai": "fireworks",
  moonshot: "kimi",
  moonshotai: "kimi",
  "moonshotai-cn": "kimi",
  dashscope: "qwen",
  alibaba: "qwen",
  google: "gemini",
  ollama_chat: "ollama",
};

/** A feed's provider name as the key Strada stores and looks provider rows up by. */
export function feedProviderKey(raw: string): string {
  const lower = raw.trim().toLowerCase();
  return providerRecordKey(FEED_PROVIDER_ALIASES[lower] ?? lower);
}

/**
 * Whether `candidate` should take an id slot `existing` already holds.
 *
 * Feeds list one model id under several providers (a bare "gemini-2.5-pro" is
 * Vertex's row in LiteLLM; "gemini/gemini-2.5-pro" is Google's), and the
 * registry keeps one row per id. The row from the model's own maker wins;
 * otherwise the first row seen keeps the slot.
 */
function preferFeedRow(existing: { provider?: string } | undefined, candidate: { provider?: string }, id: string): boolean {
  if (!existing) return true;
  const maker = inferProvider(id);
  return existing.provider !== maker && candidate.provider === maker;
}

/** The price fields a row states or implies; an unknown one is left out. */
function priceFields(
  input: number | null | undefined,
  output: number | null | undefined,
  provider: string,
  id: string,
): { inputPricePerMillion?: number; outputPricePerMillion?: number } {
  const inputPrice = evidencedPrice(input, provider, id);
  const outputPrice = evidencedPrice(output, provider, id);
  return {
    ...(inputPrice === undefined ? {} : { inputPricePerMillion: inputPrice }),
    ...(outputPrice === undefined ? {} : { outputPricePerMillion: outputPrice }),
  };
}

/** LiteLLM prices are per token. Six decimals: a cent rounding turned $0.004/M into 0. */
function perMillion(perToken: number | null | undefined): number | undefined {
  return perToken === null || perToken === undefined ? undefined : Math.round(perToken * 1_000_000 * 1_000_000) / 1_000_000;
}

/** Finite and not negative: a feed's limit or price, or nothing. */
const feedNumber = z.number().nonnegative().nullish();

// ---------------------------------------------------------------------------
// LiteLLM fetcher
// ---------------------------------------------------------------------------

const LITELLM_URL =
  "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

/**
 * One LiteLLM row. Validated per row, so a malformed row (or the feed's own
 * "sample_spec", whose values are prose) is skipped instead of cast into the
 * registry.
 */
const LiteLLMEntrySchema = z.object({
  max_tokens: feedNumber,
  max_input_tokens: feedNumber,
  max_output_tokens: feedNumber,
  input_cost_per_token: feedNumber,
  output_cost_per_token: feedNumber,
  supports_vision: z.boolean().nullish(),
  supports_function_calling: z.boolean().nullish(),
  supports_tool_choice: z.boolean().nullish(),
  mode: z.string().nullish(),
  litellm_provider: z.string().min(1).nullish(),
});

/**
 * LiteLLM modes a chat request can use. The feed also lists embedding, speech,
 * image and rerank models, and those flooded the model picker for "openai".
 */
const LITELLM_CHAT_MODES = new Set(["chat", "responses"]);

/** One fetched feed: a row per model id for the registry, and a fact row per (provider, model). */
export interface Feed<Row> {
  readonly models: Map<string, Row>;
  readonly facts: ModelFactRow[];
}

function parseLiteLLMFeed(data: unknown, now: number): Feed<ModelInfo> {
  const map = new Map<string, ModelInfo>();
  const facts: ModelFactRow[] = [];
  if (!data || typeof data !== "object" || Array.isArray(data)) return { models: map, facts };

  for (const [key, raw] of Object.entries(data)) {
    const parsed = LiteLLMEntrySchema.safeParse(raw);
    if (!parsed.success) continue;
    const entry = parsed.data;
    if (!entry.max_tokens && !entry.max_input_tokens && !entry.max_output_tokens) continue;
    if (entry.mode && !LITELLM_CHAT_MODES.has(entry.mode)) continue;

    const maxOutputTokens = entry.max_output_tokens ?? entry.max_tokens ?? 0;
    // Some catalog entries (often provider aliases) omit context-window
    // metadata but are still valid, selectable models. Dropping them here
    // starved the model picker (e.g. only the default OpenAI model showed up
    // even though the catalog had 2000+ models). Keep them with a
    // conservative fallback context window instead of discarding them.
    const contextWindow =
      (entry.max_input_tokens ?? entry.max_tokens)
      ?? (maxOutputTokens > 0 ? maxOutputTokens : 8000);

    // Strip the route prefix: "groq/llama-3.3-70b-versatile" is Groq's
    // "llama-3.3-70b-versatile", "openrouter/anthropic/x" is OpenRouter's "anthropic/x".
    const slashIdx = key.indexOf("/");
    const id = slashIdx >= 0 ? key.slice(slashIdx + 1) : key;
    if (!id) continue;

    const provider = entry.litellm_provider
      ? feedProviderKey(entry.litellm_provider)
      : inferProvider(id, key);

    if (entry.litellm_provider) {
      facts.push({
        feedProvider: provider,
        model: id,
        contextWindow: entry.max_input_tokens || undefined,
        maxOutputTokens: entry.max_output_tokens || undefined,
        ...priceFields(perMillion(entry.input_cost_per_token), perMillion(entry.output_cost_per_token), provider, id),
        supportsVision: entry.supports_vision ?? undefined,
        supportsToolCalling: entry.supports_function_calling ?? entry.supports_tool_choice ?? undefined,
      });
    }

    if (!preferFeedRow(map.get(id), { provider }, id)) continue;

    map.set(id, {
      id,
      provider,
      contextWindow,
      maxOutputTokens,
      ...priceFields(perMillion(entry.input_cost_per_token), perMillion(entry.output_cost_per_token), provider, id),
      supportsVision: entry.supports_vision ?? false,
      supportsThinking: /claude-(opus|sonnet)|deepseek|kimi-k2|o[34]-|qwen.*thinking/i.test(id),
      supportsToolCalling:
        entry.supports_function_calling ?? entry.supports_tool_choice ?? false,
      supportsStreaming: true, // Assume true for API-based models
      lastUpdated: now,
    });
  }
  return { models: map, facts };
}

export async function fetchLiteLLM(): Promise<Feed<ModelInfo>> {
  const logger = getLogger();
  let feed: Feed<ModelInfo> = { models: new Map(), facts: [] };

  try {
    const response = await fetch(LITELLM_URL, {
      signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
    });

    if (!response.ok) {
      logger.warn("LiteLLM fetch failed", { status: response.status });
      return feed;
    }

    const data = await safeJsonParse<unknown>(response, "LiteLLM");
    feed = parseLiteLLMFeed(data, Date.now());

    logger.info("LiteLLM fetch complete", { modelCount: feed.models.size });
  } catch (error) {
    logger.warn("LiteLLM fetch error", {
      error: error instanceof Error ? error.message : String(error),
    });
  }

  return feed;
}

// ---------------------------------------------------------------------------
// models.dev fetcher
// ---------------------------------------------------------------------------

const MODELS_DEV_URL = "https://models.dev/api.json";

/**
 * models.dev is keyed by provider, and each provider holds its models:
 * `{ [providerId]: { name, models: { [modelId]: { limit, cost, tool_call, … } } } }`.
 * Reading the top level as models turned every provider into a bogus model
 * with no limits and enriched nothing.
 */
const ModelsDevProviderSchema = z.object({
  models: z.record(z.string(), z.unknown()),
});

const ModelsDevModelSchema = z.object({
  id: z.string().min(1).nullish(),
  reasoning: z.boolean().nullish(),
  tool_call: z.boolean().nullish(),
  attachment: z.boolean().nullish(),
  modalities: z.object({ input: z.array(z.string()).nullish() }).nullish(),
  // Already per million tokens, unlike LiteLLM's per-token prices.
  cost: z.object({ input: feedNumber, output: feedNumber }).nullish(),
  limit: z.object({ context: feedNumber, output: feedNumber }).nullish(),
  // `[{type: "effort", values: [...]}, {type: "toggle"}, …]` (models.dev core schema).
  reasoning_options: z.array(z.object({ type: z.string(), values: z.array(z.unknown()).nullish() })).nullish(),
  release_date: z.string().nullish(),
  status: z.string().nullish(),
});

type ModelsDevModel = z.infer<typeof ModelsDevModelSchema>;

/**
 * The values of the "effort" option. A listing without one (a toggle, a token
 * budget) does not say which `reasoning_effort` the endpoint takes, so it is
 * unknown and what a seat already sends stands.
 */
function reasoningEfforts(model: ModelsDevModel): string[] | undefined {
  const values = model.reasoning_options?.find((option) => option.type === "effort")?.values;
  return values?.filter((value): value is string => typeof value === "string");
}

function modelsDevFacts(model: ModelsDevModel, feedProvider: string, id: string): ModelFactRow {
  const inputs = model.modalities?.input;
  return {
    feedProvider,
    model: id,
    contextWindow: model.limit?.context || undefined,
    maxOutputTokens: model.limit?.output || undefined,
    ...priceFields(model.cost?.input, model.cost?.output, feedProvider, id),
    supportsVision: inputs ? inputs.includes("image") : undefined,
    supportsToolCalling: model.tool_call ?? undefined,
    supportsThinking: model.reasoning ?? undefined,
    reasoningEfforts: reasoningEfforts(model),
    releaseDate: model.release_date ?? undefined,
    status: model.status ?? undefined,
  };
}

function parseModelsDevFeed(data: unknown, now: number): Feed<Partial<ModelInfo>> {
  const map = new Map<string, Partial<ModelInfo>>();
  const facts: ModelFactRow[] = [];
  if (!data || typeof data !== "object" || Array.isArray(data)) return { models: map, facts };

  // A vendor's "-cn" twin shares its key here ("moonshotai-cn"): read it last, so it only fills gaps.
  const providers = Object.entries(data).sort(([a], [b]) => Number(a.endsWith("-cn")) - Number(b.endsWith("-cn")));
  for (const [providerId, rawProvider] of providers) {
    const providerEntry = ModelsDevProviderSchema.safeParse(rawProvider);
    if (!providerEntry.success) continue;
    const provider = feedProviderKey(providerId);

    for (const [modelKey, rawModel] of Object.entries(providerEntry.data.models)) {
      const parsed = ModelsDevModelSchema.safeParse(rawModel);
      if (!parsed.success) continue;
      const model = parsed.data;
      const id = model.id ?? modelKey;
      if (!id) continue;
      facts.push(modelsDevFacts(model, provider, id));
      if (!preferFeedRow(map.get(id), { provider }, id)) continue;

      const inputs = model.modalities?.input;
      map.set(id, {
        id,
        provider,
        lastUpdated: now,
        ...(model.limit?.context ? { contextWindow: model.limit.context } : {}),
        ...(model.limit?.output ? { maxOutputTokens: model.limit.output } : {}),
        ...priceFields(model.cost?.input, model.cost?.output, provider, id),
        ...(inputs ? { supportsVision: inputs.includes("image") } : {}),
        ...(model.tool_call != null ? { supportsToolCalling: model.tool_call } : {}),
        ...(model.reasoning != null ? { supportsThinking: model.reasoning } : {}),
      });
    }
  }
  return { models: map, facts };
}

export async function fetchModelsDev(): Promise<Feed<Partial<ModelInfo>>> {
  const logger = getLogger();
  let feed: Feed<Partial<ModelInfo>> = { models: new Map(), facts: [] };

  try {
    const response = await fetch(MODELS_DEV_URL, {
      signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
    });

    if (!response.ok) {
      logger.warn("models.dev fetch failed", { status: response.status });
      return feed;
    }

    const data = await safeJsonParse<unknown>(response, "models.dev");
    feed = parseModelsDevFeed(data, Date.now());

    logger.info("models.dev fetch complete", { modelCount: feed.models.size });
  } catch (error) {
    logger.warn("models.dev fetch error", {
      error: error instanceof Error ? error.message : String(error),
    });
  }

  return feed;
}

// ---------------------------------------------------------------------------
// Merge helpers
// ---------------------------------------------------------------------------

/**
 * Merge models.dev partial data into a full ModelInfo map. models.dev enriches
 * boolean capabilities; its price wins for a row of the same provider, and the
 * limits stay LiteLLM's.
 */
export function mergeEnrichment(
  primary: Map<string, ModelInfo>,
  enrichment: Map<string, Partial<ModelInfo>>,
): void {
  for (const [id, partial] of enrichment) {
    const existing = primary.get(id);
    if (existing) {
      const sameProvider = partial.provider === existing.provider;
      primary.set(id, {
        ...existing,
        ...(sameProvider && partial.inputPricePerMillion !== undefined ? { inputPricePerMillion: partial.inputPricePerMillion } : {}),
        ...(sameProvider && partial.outputPricePerMillion !== undefined ? { outputPricePerMillion: partial.outputPricePerMillion } : {}),
        supportsVision: existing.supportsVision || (partial.supportsVision ?? false),
        supportsToolCalling: existing.supportsToolCalling || (partial.supportsToolCalling ?? false),
      });
    } else if (partial.contextWindow) {
      // New model from enrichment — only with a real context window: a row
      // without one would enter the registry claiming a window of 0.
      primary.set(id, {
        id: partial.id ?? id,
        provider: partial.provider ?? inferProvider(id),
        contextWindow: partial.contextWindow,
        maxOutputTokens: partial.maxOutputTokens ?? 0,
        inputPricePerMillion: partial.inputPricePerMillion,
        outputPricePerMillion: partial.outputPricePerMillion,
        supportsVision: partial.supportsVision ?? false,
        supportsThinking: partial.supportsThinking ?? false,
        supportsToolCalling: partial.supportsToolCalling ?? false,
        supportsStreaming: true,
        lastUpdated: partial.lastUpdated ?? Date.now(),
      });
    }
  }
}
