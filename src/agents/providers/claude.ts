import Anthropic, { type Middleware } from "@anthropic-ai/sdk";
import { createHash } from "node:crypto";
import { retryHttpAttempts } from "../../common/fetch-with-retry.js";
import type {
  IAIProvider,
  IStreamingProvider,
  ConversationMessage,
  ToolDefinition,
  ProviderResponse,
  ToolCall,
  StreamCallback,
  ProviderCapabilities,
  ProviderCallOptions,
  ResponseSchema,
} from "./provider.interface.js";
import type { MessageContent, ServedModel, TokenUsage } from "./provider-core.interface.js";
import { claudeServedModel } from "./selection/served-list.js";
import { getLogger, getLoggerSafe } from "../../utils/logger.js";
import { repairConversationToolPairing } from "./tool-pairing.js";
import { CLAUDE_NONSTREAMING_MAX_TOKENS, claudeMaxOutputTokens } from "./claude-model-catalog.js";

/**
 * The Claude model used when nothing configures one. The single source for
 * every hardcoded Claude default, so no call site can drift to an id that does
 * not resolve (a date-suffixed alias 404'd on every call). It must stay in
 * {@link ClaudeProvider}'s offline model list.
 */
export const DEFAULT_CLAUDE_MODEL = "claude-sonnet-5";

/**
 * An Anthropic-legal tool id (`^[a-zA-Z0-9_-]+$`). Other providers' ids can
 * break it — Kimi emits `functions.read_file:0` — and a failover to Claude
 * then 400'd on the whole history. Legal ids pass through; others are
 * sanitised with a hash suffix (so two foreign ids cannot collide), applied to
 * the tool_use and its tool_result alike so the pair stays matched.
 */
export function toClaudeToolId(id: string): string {
  if (/^[a-zA-Z0-9_-]+$/u.test(id)) return id;
  const hash = createHash("sha256").update(id).digest("hex").slice(0, 8);
  return `${id.replace(/[^a-zA-Z0-9_-]/gu, "_")}_${hash}`;
}

/** `anthropic-beta` value for OAuth-bearer requests (SDK: OAUTH_API_BETA_HEADER). */
const CLAUDE_OAUTH_BETA = "oauth-2025-04-20";

/** The SDK's own default retry count, kept for message calls now that they retry through ours. */
const CLAUDE_MAX_RETRIES = 2;

/** The SDK's retry rule (its client.shouldRetry), so a Claude call retries the same statuses as before. */
function isClaudeRetryableStatus(status: number, headers: Headers): boolean {
  const hint = headers.get("x-should-retry");
  if (hint === "true") return true;
  if (hint === "false") return false;
  return status === 408 || status === 409 || status === 429 || status >= 500;
}

/**
 * Claude AI provider using the Anthropic SDK.
 * Primary provider for Strada Brain.
 */
export class ClaudeProvider implements IAIProvider, IStreamingProvider {
  readonly name = "claude";
  readonly capabilities: ProviderCapabilities;
  private static readonly BASE_CAPABILITIES: Omit<ProviderCapabilities, "maxTokens"> = {
    streaming: true,
    structuredStreaming: false,
    toolCalling: true,
    vision: true,
    systemPrompt: true,
    contextWindow: 1_000_000,
    thinkingSupported: true,
    structuredOutput: true,
    specialFeatures: ["prompt_caching", "adaptive_thinking", "vision", "pdf_input", "structured_output"],
  };
  private readonly client: Anthropic;
  private readonly model: string;

  constructor(
    auth:
      | string
      | { mode: "api-key"; apiKey: string }
      | { mode: "claude-subscription"; authToken: string },
    model = DEFAULT_CLAUDE_MODEL,
  ) {
    // Exactly one credential per mode, with the other set to null: left
    // undefined, the SDK falls back to ANTHROPIC_API_KEY / ANTHROPIC_AUTH_TOKEN
    // from the environment and sends a second credential beside ours.
    let clientOptions: ConstructorParameters<typeof Anthropic>[0];
    if (typeof auth !== "string" && auth.mode === "claude-subscription") {
      clientOptions = {
        apiKey: null,
        authToken: auth.authToken,
        // A subscription token is an OAuth bearer token, and the SDK documents
        // this beta as required on requests that use one — but only adds it on
        // its own token-cache path, never for a plain authToken.
        defaultHeaders: { "anthropic-beta": CLAUDE_OAUTH_BETA },
      };
    } else {
      clientOptions = { apiKey: typeof auth === "string" ? auth : auth.apiKey, authToken: null };
    }
    this.client = new Anthropic(clientOptions);
    this.model = model;
    // Per model: `max_tokens` covers thinking and answer together, and these
    // models think unasked, so one low number cut large tool calls off.
    this.capabilities = { ...ClaudeProvider.BASE_CAPABILITIES, maxTokens: claudeMaxOutputTokens(model) };
  }

  async chat(
    systemPrompt: string,
    messages: ConversationMessage[],
    tools: ToolDefinition[],
    options?: ProviderCallOptions,
  ): Promise<ProviderResponse> {
    const logger = getLogger();

    const request = this.buildRequest(systemPrompt, messages, tools, options?.responseSchema, options?.maxTokens);
    request.max_tokens = Math.min(request.max_tokens, CLAUDE_NONSTREAMING_MAX_TOKENS);

    logger.debug("Claude API call", {
      model: this.model,
      messageCount: request.messages.length,
      toolCount: request.tools?.length ?? 0,
    });

    const response = await this.client.messages.create(request, this.messageRequestOptions(options));

    return this.parseResponse(response);
  }

  async chatStream(
    systemPrompt: string,
    messages: ConversationMessage[],
    tools: ToolDefinition[],
    onChunk: StreamCallback,
    options?: ProviderCallOptions,
  ): Promise<ProviderResponse> {
    const logger = getLogger();

    const request = this.buildRequest(systemPrompt, messages, tools, options?.responseSchema, options?.maxTokens);

    logger.debug("Claude streaming API call", {
      model: this.model,
      messageCount: request.messages.length,
    });

    const stream = this.client.messages.stream(request, this.messageRequestOptions(options));

    stream.on("text", (text) => {
      onChunk(text);
    });
    // Thinking and tool-call arguments stream no text. Their events are reported as
    // an empty chunk, which the chain and the watchdogs read as "still alive".
    // Block starts too, not only deltas: thinking whose text is withheld sends one
    // and then nothing until its signature (the SDK drops pings). Not the opening
    // `message_start`: it carries no output, and the chain's first-response timer
    // does not come back once a chunk has cleared it.
    stream.on("streamEvent", (event) => {
      if (event.type !== "message_start") onChunk("");
    });

    const response = await stream.finalMessage();
    return this.parseResponse(response);
  }

  /**
   * Per-request options for a message call. The SDK retried 429s and 5xx on its own and gave
   * no hook, so a Claude backoff was silence to the FallbackChain: its first-response timer
   * fired and the model was filed as unresponsive (PRV-12). The SDK's retries are off for
   * these calls and a request middleware retries each attempt through the project's policy,
   * which reports every backoff via `onBackoff`. Each `next()` is one SDK attempt — signed
   * and under its own timeout — and the final failed response goes back to the SDK, so its
   * typed errors (status, headers) are unchanged.
   */
  private messageRequestOptions(options?: ProviderCallOptions): {
    signal?: AbortSignal;
    maxRetries: number;
    middleware: Middleware[];
  } {
    const retry: Middleware = (request, next) =>
      retryHttpAttempts(request.url, request, () => next(request), {
        callerName: this.name,
        maxRetries: CLAUDE_MAX_RETRIES,
        networkMaxRetries: CLAUDE_MAX_RETRIES,
        isRetryableStatus: isClaudeRetryableStatus,
        returnFinalResponse: true,
        onBackoff: options?.onBackoff,
      });
    return {
      ...(options?.signal ? { signal: options.signal } : {}),
      maxRetries: 0,
      middleware: [retry],
    };
  }

  async healthCheck(): Promise<boolean> {
    const logger = getLoggerSafe();
    try {
      // List models to verify API key — no tokens consumed
      await this.client.models.list({ limit: 1 });
      return true;
    } catch (err) {
      logger.warn("Claude health check failed", {
        error: err instanceof Error ? err.message : String(err),
      });
      return false;
    }
  }

  /** Every page: a model missing from the list counts as gone. */
  async listServedModels(): Promise<ServedModel[]> {
    let page = await this.client.models.list({ limit: 1000 }, { signal: AbortSignal.timeout(10_000) });
    const rows: unknown[] = [...page.data];
    while (page.hasNextPage?.()) {
      page = await page.getNextPage();
      rows.push(...page.data);
    }
    return rows.map(claudeServedModel);
  }

  /** For display: the served list, else the offline ids. */
  async listModels(): Promise<string[]> {
    try {
      const models = (await this.listServedModels()).map((m) => m.id).sort();
      return models.length > 0 ? models : this.fallbackModels();
    } catch {
      return this.fallbackModels();
    }
  }

  private fallbackModels(): string[] {
    // Offline fallback when models.list() is unreachable. Anthropic ids are
    // complete as published — appending a date suffix to an alias produces an
    // id that does not resolve, which is how the previous entries here 404'd.
    return [
      "claude-opus-5",
      DEFAULT_CLAUDE_MODEL,
      "claude-haiku-4-5",
    ];
  }

  /**
   * Builds the request shared by chat() and chatStream(), including the prompt
   * cache breakpoints.
   *
   * `prompt_caching` was already advertised in `capabilities.specialFeatures`,
   * but `cache_control` appeared nowhere in the codebase — every request re-paid
   * full input price for a prefix that barely changes between turns.
   *
   * Anthropic matches the cache against the request prefix in a fixed render
   * order: tools, then system, then messages. Two breakpoints are placed:
   *
   *   1. the last tool  — covers the whole tool block
   *   2. the system     — covers tools + system
   *
   * The longest matching prefix at or below a breakpoint wins, so breakpoint 1
   * still yields a hit on turns where the system prompt changed but the tools
   * did not. Two of the four allowed breakpoints are left unused, for caching
   * the conversation prefix later.
   *
   * Below the model's minimum cacheable length (1024 tokens, 2048 on Haiku) the
   * API ignores cache_control rather than erroring, so no size check is needed.
   */
  private buildRequest(
    systemPrompt: string,
    messages: ConversationMessage[],
    tools: ToolDefinition[],
    responseSchema?: ResponseSchema,
    maxTokens?: number,
  ): Anthropic.MessageCreateParamsNonStreaming {
    const anthropicTools: Anthropic.ToolUnion[] = tools.map((t, i) => ({
      name: t.name,
      description: t.description,
      input_schema: t.input_schema as Anthropic.Tool.InputSchema,
      // Only the final tool carries the breakpoint: it marks the end of the
      // tool block, and one breakpoint per tool would burn the budget of four.
      ...(i === tools.length - 1 ? { cache_control: { type: "ephemeral" as const } } : {}),
    }));

    // An empty text block is rejected by the API, so a blank system prompt has
    // to stay omitted rather than become a cached empty block.
    const system: Anthropic.TextBlockParam[] | undefined = systemPrompt
      ? [{ type: "text", text: systemPrompt, cache_control: { type: "ephemeral" } }]
      : undefined;

    return {
      model: this.model,
      // A caller may ask for less (a retry after a mid-stream drop does), never
      // more than the model's cap.
      max_tokens: maxTokens !== undefined && maxTokens > 0
        ? Math.min(Math.floor(maxTokens), this.capabilities.maxTokens)
        : this.capabilities.maxTokens,
      system,
      messages: this.buildMessages(messages),
      tools: anthropicTools.length > 0 ? anthropicTools : undefined,
      // Constrained decoding. `output_config.format` is the current shape; the
      // older top-level `output_format` is deprecated. Omitted entirely when no
      // schema was asked for, so ordinary calls are byte-identical to before.
      ...(responseSchema && this.capabilities.structuredOutput
        ? {
            output_config: {
              format: {
                type: "json_schema" as const,
                schema: responseSchema.schema,
              },
            },
          }
        : {}),
    } as Anthropic.MessageCreateParamsNonStreaming;
  }

  private buildMessages(messages: ConversationMessage[]): Anthropic.MessageParam[] {
    const result: Anthropic.MessageParam[] = [];

    // Paired history only: Anthropic rejects a tool_use without its tool_result.
    for (const msg of repairConversationToolPairing(messages)) {
      if (msg.role === "user") {
        // Handle both simple string content and MessageContent[] format
        if (typeof msg.content === "string") {
          result.push({ role: "user", content: msg.content });
        } else if (Array.isArray(msg.content)) {
          // Convert MessageContent[] to Anthropic format
          const content: Anthropic.ContentBlockParam[] = [];
          for (const block of msg.content as MessageContent[]) {
            if (block.type === "text") {
              content.push({ type: "text", text: block.text });
            } else if (block.type === "image") {
              let source: Anthropic.Base64ImageSource | Anthropic.URLImageSource;
              switch (block.source.type) {
                case "base64":
                  source = {
                    type: "base64",
                    media_type: block.source.media_type as "image/jpeg" | "image/png" | "image/gif" | "image/webp",
                    data: block.source.data,
                  };
                  break;
                default:
                  source = {
                    type: "url",
                    url: block.source.url,
                  };
                  break;
              }
              content.push({ type: "image", source });
            } else if (block.type === "tool_result") {
              content.push({
                type: "tool_result",
                tool_use_id: toClaudeToolId(block.tool_use_id),
                content: block.content,
                is_error: block.is_error,
              });
            }
          }
          if (content.length > 0) {
            result.push({ role: "user", content });
          }
        }
      } else if (msg.role === "assistant") {
        if (msg.tool_calls && msg.tool_calls.length > 0) {
          const content: Anthropic.ContentBlockParam[] = [];

          if (msg.content) {
            content.push({ type: "text", text: msg.content });
          }

          for (const tc of msg.tool_calls) {
            content.push({
              type: "tool_use",
              id: toClaudeToolId(tc.id),
              name: tc.name,
              input: tc.input,
            });
          }

          result.push({ role: "assistant", content });
        } else {
          result.push({ role: "assistant", content: msg.content });
        }
      }
    }

    return result;
  }

  /** Maps Anthropic stop_reason values to internal stop reasons */
  private static readonly STOP_REASON_MAP: Record<string, ProviderResponse["stopReason"]> = {
    tool_use: "tool_use",
    max_tokens: "max_tokens",
  };

  private parseResponse(response: Anthropic.Message): ProviderResponse {
    let text = "";
    const toolCalls: ToolCall[] = [];

    for (const block of response.content) {
      if (block.type === "text") {
        text += block.text;
      } else if (block.type === "tool_use") {
        toolCalls.push({
          id: block.id,
          name: block.name,
          input: block.input as import("../../types/index.js").JsonObject,
        });
      }
    }

    const stopReason =
      (response.stop_reason ? ClaudeProvider.STOP_REASON_MAP[response.stop_reason] : undefined) ?? "end_turn";

    return {
      text,
      toolCalls,
      stopReason,
      usage: buildUsage(response.usage),
    };
  }
}

/**
 * Anthropic usage → TokenUsage.
 *
 * Anthropic reports `input_tokens` as the UNCACHED remainder only, with the
 * cached portion in separate counters. TokenUsage uses the opposite (and more
 * common) convention — see its docs — where `inputTokens` is the whole prompt
 * and the cache fields are subsets of it. So the parts are summed here, at the
 * provider boundary, and the normalisation happens exactly once.
 *
 * Reporting the raw `input_tokens` instead would under-report the prompt by
 * whatever the cache served, which is most of it on every turn after the
 * first — silently shrinking every cost estimate and budget check downstream.
 *
 * The cache counters are also the only way to tell whether caching works at
 * all: a cache_read that stays zero across repeated requests means a silent
 * invalidator sits in the prefix, and without exporting the number there is
 * nothing to notice.
 */
function buildUsage(usage: {
  input_tokens: number;
  output_tokens: number;
  cache_creation_input_tokens?: number | null;
  cache_read_input_tokens?: number | null;
}): TokenUsage {
  const cacheCreation = usage.cache_creation_input_tokens ?? 0;
  const cacheRead = usage.cache_read_input_tokens ?? 0;
  const inputTokens = usage.input_tokens + cacheCreation + cacheRead;
  return {
    inputTokens,
    outputTokens: usage.output_tokens,
    totalTokens: inputTokens + usage.output_tokens,
    ...(cacheCreation > 0 ? { cacheCreationInputTokens: cacheCreation } : {}),
    // A read that came as 0 is kept: a miss Anthropic reports is not a
    // provider that reports nothing, and the hit-rate report rates it 0%.
    ...(typeof usage.cache_read_input_tokens === "number" ? { cacheReadInputTokens: cacheRead } : {}),
  };
}
