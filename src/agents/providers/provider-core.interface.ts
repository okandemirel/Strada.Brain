/**
 * Core Provider Types - Type-safe definitions
 * 
 * Base types for AI provider communication with:
 * - Discriminated unions for message types
 * - Branded types for IDs
 * - Strict typing for tool calls
 */

import type {
  ImageSource,
  JsonObject,
} from "../../types/index.js";

// =============================================================================
// BASE MESSAGE TYPES
// =============================================================================

/** Message content types */
export type MessageContent = 
  | { type: "text"; text: string }
  | { type: "image"; source: ImageSource }
  | { type: "tool_use"; id: string; name: string; input: JsonObject }
  | { type: "tool_result"; tool_use_id: string; content: string; is_error?: boolean };

/** Base conversation message */
interface BaseConversationMessage {
  readonly role: "user" | "assistant";
}

/** User message */
export interface UserMessage extends BaseConversationMessage {
  readonly role: "user";
  readonly content: string | MessageContent[];
}

/** Assistant message */
export interface AssistantMessage extends BaseConversationMessage {
  readonly role: "assistant";
  readonly content: string;
  readonly tool_calls?: ToolCall[];
  readonly stop_reason?: StopReason;
}

/** Conversation message union */
export type ConversationMessage = UserMessage | AssistantMessage;

// =============================================================================
// TOOL TYPES
// =============================================================================

/** Tool definition for function calling */
export interface ToolDefinition {
  readonly name: string;
  readonly description: string;
  readonly input_schema: JsonObject; // JSON Schema
}

/** Tool call from assistant */
export interface ToolCall {
  readonly id: string;
  readonly name: string;
  readonly input: JsonObject;
  readonly providerMetadata?: Record<string, unknown>;
}

/** Tool execution result */
export interface ToolResult {
  readonly toolCallId: string;
  readonly content: string;
  readonly isError?: boolean;
  readonly metadata?: Record<string, unknown>;
}

// =============================================================================
// PROVIDER RESPONSE TYPES
// =============================================================================

/** Stop/finish reasons */
export type StopReason = 
  | "end_turn" 
  | "max_tokens" 
  | "stop_sequence" 
  | "tool_use";

/**
 * Token usage statistics.
 *
 * The cache fields are **subsets of `inputTokens`, never additions to it**.
 * Every provider must normalise to this, because the upstream APIs disagree:
 * OpenAI's `prompt_tokens_details.cached_tokens` and DeepSeek's
 * `prompt_cache_hit_tokens` are already included in their prompt count, while
 * Anthropic reports `input_tokens` as the *uncached remainder* with the cached
 * portion carried in separate fields. Mixing the two conventions makes
 * `inputTokens` mean different things per provider and lets any consumer that
 * sums the parts double-count.
 *
 * So the invariants are:
 *   inputTokens  = the full prompt, cached portion included
 *   totalTokens  = inputTokens + outputTokens
 *   cacheCreationInputTokens + cacheReadInputTokens <= inputTokens
 *
 * The cache fields are informational — they exist to show what the prompt
 * cache is actually doing, and to price the cached share differently
 * (Anthropic bills reads at ~0.1x and writes at ~1.25x of input).
 */
export interface TokenUsage {
  readonly inputTokens: number;
  readonly outputTokens: number;
  readonly totalTokens: number;
  readonly cacheCreationInputTokens?: number;
  readonly cacheReadInputTokens?: number;
  /**
   * The provider's own name for the usage field(s) `cacheReadInputTokens` was
   * read from ("prompt_cache_hit_tokens"), "+"-joined when several came. Set
   * only by the parsers that read more than one field name, so a run's log
   * says which one its provider sends. Not a count: nothing sums it.
   */
  readonly cacheReadField?: string;
}

/**
 * audited 2026-09-02: who actually answered. A FallbackChainProvider silently
 * skips cooled members and answers from a sibling, while the router's
 * assignment names only its pick; phase outcomes, behavioral profiles and cost
 * were all keyed on the pick. `provider` is the canonical member name; `model`
 * is that member's model when the chain knows it (undefined otherwise — never
 * the assigned model paired with a different provider).
 */
export interface ProviderServedBy {
  readonly provider: string;
  readonly model?: string;
}

/** One model an account serves, as its own list states it. An absent field was not stated. */
export interface ServedModel {
  readonly id: string;
  /** The list's own kind of model (OpenCode marks "image", "video", "speech"). */
  readonly type?: string;
  /** When the list says the model was released, in epoch ms. */
  readonly createdAt?: number;
  readonly contextWindow?: number;
  readonly maxOutput?: number;
  /** The list's lifecycle word ("deprecated", "retired"). */
  readonly status?: string;
}

/** Provider response */
export interface ProviderResponse {
  readonly text: string;
  readonly toolCalls: ToolCall[];
  readonly stopReason: StopReason;
  readonly usage: TokenUsage;
  /** The chain member that served this response (set by FallbackChainProvider). */
  readonly servedBy?: ProviderServedBy;
  /**
   * Optional resilience metadata. `empty` is an explicit, typed signal that the
   * response produced no usable output (no text, no tool calls) — set by the
   * orchestrator when synthesizing a provider-failure placeholder. The circuit
   * breaker prefers this over inferring emptiness from a fragile token-count
   * fingerprint (audit #18).
   */
  readonly meta?: { readonly empty?: boolean; readonly reason?: string };
  /**
   * Usage of attempts this response SUPERSEDED inside the chain — an empty
   * first answer that was retried — so the caller can bill them: only the
   * final response reached accounting and the discarded attempt's tokens
   * were never charged (audit 03.4 / D22, 2026-09-13).
   */
  readonly auxiliaryUsage?: TokenUsage;
}

// =============================================================================
// STREAMING TYPES
// =============================================================================

/** Stream chunk types */
export type StreamChunkType = 
  | "text"
  | "tool_use"
  | "tool_input"
  | "stop"
  | "error";

/** Base stream chunk */
interface BaseStreamChunk {
  readonly type: StreamChunkType;
}

/** Text chunk */
export interface TextStreamChunk extends BaseStreamChunk {
  readonly type: "text";
  readonly text: string;
}

/** Tool use start chunk */
export interface ToolUseStartChunk extends BaseStreamChunk {
  readonly type: "tool_use";
  readonly id: string;
  readonly name: string;
}

/** Tool input chunk */
export interface ToolInputChunk extends BaseStreamChunk {
  readonly type: "tool_input";
  readonly id: string;
  readonly partialInput: string;
}

/** Stop chunk */
export interface StopStreamChunk extends BaseStreamChunk {
  readonly type: "stop";
  readonly stopReason: StopReason;
}

/** Error chunk */
export interface ErrorStreamChunk extends BaseStreamChunk {
  readonly type: "error";
  readonly error: Error;
  readonly recoverable: boolean;
}

/** Stream chunk union */
export type StreamChunk =
  | TextStreamChunk
  | ToolUseStartChunk
  | ToolInputChunk
  | StopStreamChunk
  | ErrorStreamChunk;

/** Simple stream callback (legacy) */
export type StreamCallback = (chunk: string) => void;

/** Structured stream callback */
export type StructuredStreamCallback = (chunk: StreamChunk) => void;

// =============================================================================
// CAPABILITIES & CONFIG
// =============================================================================

/** Provider capabilities */
export interface ProviderCapabilities {
  readonly maxTokens: number;
  readonly streaming: boolean;
  readonly structuredStreaming: boolean;
  readonly toolCalling: boolean;
  readonly vision: boolean;
  readonly systemPrompt: boolean;
  readonly contextWindow?: number;
  readonly thinkingSupported?: boolean;
  /**
   * Whether the provider can constrain a reply to a JSON Schema at decode time
   * (ProviderCallOptions.responseSchema). Absent or false means a passed schema
   * is ignored, so callers must keep their text-parsing fallback.
   */
  readonly structuredOutput?: boolean;
  /**
   * How hard a reasoning model should think, sent as `reasoning_effort`.
   *
   * Absent means the field is not sent at all — several OpenAI-compatible
   * providers reject an unknown key with a 400, so this is opt-in per provider
   * rather than a default.
   *
   * Measured 2026-08-21 on deepseek-v4-flash with a goal-decomposition prompt:
   * default effort produced 1595 reasoning chunks before answering, "low" 876,
   * "minimal" 497 — and minimal returned MORE answer (1623 characters) than
   * low (1285). More thinking is not more output here; it is mostly more
   * latency, and latency is what a streaming stall timeout measures.
   */
  readonly reasoningEffort?: "minimal" | "low" | "medium" | "high";
  /**
   * How long this provider may stay silent before its first token, in ms,
   * overriding the chain-wide budget.
   *
   * The chain's budget exists to catch an endpoint that has stopped answering,
   * and 90s is right for one that normally replies in seconds. It is wrong for a
   * queued free tier, where the wait is the queue and not a fault: measured
   * 2026-08-23 on opencode.ai/zen/go with ox-alpha-free, five identical
   * three-word requests returned their first byte at 4.1s, 11.9s, 26.3s, 64s and
   * 70s. A real request carries far more prefill, and the run died at 90s.
   *
   * Declared by the provider because only the provider knows which endpoint it
   * is talking to. Undefined means "use the chain's budget", which is what every
   * provider that answers promptly should do — a longer budget is not free, it
   * is how long a genuinely dead endpoint stalls the run before failover.
   */
  readonly firstResponseTimeoutMs?: number;
  readonly specialFeatures?: string[];
}

/** Provider configuration */
export interface ProviderConfig {
  readonly apiKey: string;
  readonly model?: string;
  readonly baseUrl?: string;
  readonly maxRetries?: number;
  readonly timeoutMs?: number;
  readonly temperature?: number;
  readonly maxTokens?: number;
}

// =============================================================================
// TYPE GUARDS
// =============================================================================

/** Check if message is from user */
export function isUserMessage(msg: ConversationMessage): msg is UserMessage {
  return msg.role === "user";
}

/** Check if message is from assistant */
export function isAssistantMessage(msg: ConversationMessage): msg is AssistantMessage {
  return msg.role === "assistant";
}

/** Check if assistant message has tool calls */
export function hasToolCalls(msg: AssistantMessage): boolean {
  return msg.tool_calls !== undefined && msg.tool_calls.length > 0;
}

/** Check if stream chunk is text */
export function isTextChunk(chunk: StreamChunk): chunk is TextStreamChunk {
  return chunk.type === "text";
}

/** Check if stream chunk is tool use */
export function isToolUseChunk(chunk: StreamChunk): chunk is ToolUseStartChunk {
  return chunk.type === "tool_use";
}

/** Check if response has tool calls */
export function responseHasTools(response: ProviderResponse): boolean {
  return response.toolCalls.length > 0;
}

/** Check if stop reason indicates tool use */
export function stoppedForTools(reason: StopReason): boolean {
  return reason === "tool_use";
}

// =============================================================================
// HELPER FUNCTIONS
// =============================================================================

/**
 * Create a text-only user message
 */
export function createTextMessage(content: string): UserMessage {
  return { role: "user", content };
}

/**
 * Create an assistant response message
 */
export function createAssistantMessage(
  content: string,
  options?: { tool_calls?: ToolCall[]; stop_reason?: StopReason }
): AssistantMessage {
  return {
    role: "assistant",
    content,
    tool_calls: options?.tool_calls,
    stop_reason: options?.stop_reason,
  };
}

/**
 * Create a tool definition
 */
export function createToolDefinition(
  name: string,
  description: string,
  inputSchema: JsonObject
): ToolDefinition {
  return { name, description, input_schema: inputSchema };
}

/**
 * Create a tool call
 */
export function createToolCall(
  id: string,
  name: string,
  input: JsonObject,
  providerMetadata?: Record<string, unknown>,
): ToolCall {
  return providerMetadata ? { id, name, input, providerMetadata } : { id, name, input };
}

/**
 * Create a provider response
 */
export function createProviderResponse(
  text: string,
  options?: {
    toolCalls?: ToolCall[];
    stopReason?: StopReason;
    usage?: Partial<TokenUsage>;
  }
): ProviderResponse {
  const toolCalls = options?.toolCalls ?? [];
  const usage = options?.usage ?? {};
  
  return {
    text,
    toolCalls,
    stopReason: options?.stopReason ?? (toolCalls.length > 0 ? "tool_use" : "end_turn"),
    usage: {
      inputTokens: usage.inputTokens ?? 0,
      outputTokens: usage.outputTokens ?? 0,
      totalTokens: usage.totalTokens ?? 0,
    },
  };
}

/**
 * Calculate cost estimate (approximate)
 */
export function estimateCost(
  usage: TokenUsage,
  inputPricePer1M: number,
  outputPricePer1M: number
): number {
  return (
    (usage.inputTokens / 1_000_000) * inputPricePer1M +
    (usage.outputTokens / 1_000_000) * outputPricePer1M
  );
}
