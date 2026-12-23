import { randomUUID } from "node:crypto";
import type {
  IAIProvider,
  ConversationMessage,
  ToolDefinition,
  ProviderResponse,
  ToolCall,
  ProviderCapabilities,
  ProviderCallOptions,
} from "./provider.interface.js";
import type { MessageContent, ServedModel } from "./provider-core.interface.js";
import { getLogger, getLoggerSafe } from "../../utils/logger.js";
import { convertToolDefinitions } from "./openai-compat.js";
import { repairConversationToolPairing } from "./tool-pairing.js";

/**
 * Ollama provider for local LLM inference.
 * Talks to the Ollama REST API (OpenAI-compatible endpoint).
 */
export class OllamaProvider implements IAIProvider {
  readonly name = "ollama";
  readonly capabilities: ProviderCapabilities = {
    maxTokens: 4096,
    streaming: false,
    structuredStreaming: false,
    toolCalling: true,
    vision: false,
    systemPrompt: true,
    contextWindow: 8_000,
    thinkingSupported: false,
    // chat() does not stream, so nothing marks the call alive before the whole
    // answer is back: the chain's first-response budget (90s by default) caps
    // the entire local generation, and a CPU run or a long prompt was aborted
    // as "unresponsive" and eventually auto-demoted. A local server that is
    // down refuses the connection at once, so the longer budget mostly waits
    // on one that is working. Matches the orchestrator's first-token window.
    firstResponseTimeoutMs: 10 * 60 * 1000,
    specialFeatures: ["local_inference", "custom_models"],
  };
  private readonly baseUrl: string;
  private readonly model: string;

  constructor(model = "llama3.3", baseUrl = "http://localhost:11434") {
    this.model = model;
    this.baseUrl = baseUrl;
  }

  async chat(
    systemPrompt: string,
    messages: ConversationMessage[],
    tools: ToolDefinition[],
    options?: ProviderCallOptions,
  ): Promise<ProviderResponse> {
    const logger = getLogger();

    const ollamaMessages = this.buildMessages(systemPrompt, messages);
    const ollamaTools = convertToolDefinitions(tools);

    logger.debug("Ollama API call", {
      model: this.model,
      messageCount: ollamaMessages.length,
      toolCount: tools.length,
    });

    const body: Record<string, unknown> = {
      model: this.model,
      messages: ollamaMessages,
      stream: false,
      // The per-call cap (a retry after a mid-stream drop asks for less) is
      // honoured under Ollama's name for it, never above the configured cap.
      options: {
        num_predict: options?.maxTokens !== undefined && options.maxTokens > 0
          ? Math.min(Math.floor(options.maxTokens), this.capabilities.maxTokens)
          : this.capabilities.maxTokens,
      },
    };
    if (ollamaTools) {
      body["tools"] = ollamaTools;
    }

    const response = await fetch(`${this.baseUrl}/api/chat`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
      signal: options?.signal,
    });

    if (!response.ok) {
      const errorText = (await response.text()).slice(0, 200);
      throw new Error(`Ollama API error ${response.status}: ${errorText}`);
    }

    const data = (await response.json()) as OllamaResponse;
    return this.parseResponse(data);
  }

  async healthCheck(): Promise<boolean> {
    const logger = getLoggerSafe();
    try {
      const response = await fetch(`${this.baseUrl}/api/tags`, {
        method: "GET",
        signal: AbortSignal.timeout(5_000),
      });
      if (!response.ok) {
        logger.warn(`Ollama health check failed: HTTP ${response.status}`);
        return false;
      }
      return true;
    } catch (err) {
      logger.warn("Ollama health check failed", {
        error: err instanceof Error ? err.message : String(err),
      });
      return false;
    }
  }

  async listServedModels(): Promise<ServedModel[]> {
    const response = await fetch(`${this.baseUrl}/api/tags`, {
      method: "GET",
      signal: AbortSignal.timeout(5_000),
    });
    if (!response.ok) throw new Error(`${this.name} API error ${response.status}: model list refused`);
    const data = (await response.json()) as { models?: Array<{ name: string }> };
    if (!Array.isArray(data.models)) throw new Error("the model list has no `models` array");
    return data.models.map((m) => ({ id: m.name }));
  }

  /** For display: the served list, else the configured model. */
  async listModels(): Promise<string[]> {
    try {
      return (await this.listServedModels()).map((m) => m.id).sort();
    } catch {
      return [this.model];
    }
  }

  private buildMessages(systemPrompt: string, messages: ConversationMessage[]): OllamaMessage[] {
    const result: OllamaMessage[] = [{ role: "system", content: systemPrompt }];

    for (const msg of repairConversationToolPairing(messages)) {
      if (msg.role === "user") {
        // Handle both simple string content and MessageContent[] format
        if (typeof msg.content === "string") {
          result.push({ role: "user", content: msg.content });
        } else if (Array.isArray(msg.content)) {
          // Convert MessageContent[] to Ollama format
          for (const block of msg.content as MessageContent[]) {
            if (block.type === "text") {
              result.push({ role: "user", content: block.text });
            } else if (block.type === "tool_result") {
              result.push({ role: "tool", content: block.content });
            }
          }
        }
      } else if (msg.role === "assistant") {
        if (msg.tool_calls && msg.tool_calls.length > 0) {
          result.push({
            role: "assistant",
            content: msg.content || "",
            tool_calls: msg.tool_calls.map((tc) => ({
              function: {
                name: tc.name,
                arguments: tc.input,
              },
            })),
          });
        } else {
          result.push({ role: "assistant", content: msg.content });
        }
      }
    }

    return result;
  }

  private parseResponse(data: OllamaResponse): ProviderResponse {
    const message = data.message;
    const text = message.content ?? "";
    const toolCalls: ToolCall[] = (message.tool_calls ?? []).map((tc) => ({
      // Unique across the conversation, not per turn: "ollama-tc-0" recurred
      // every turn, which Anthropic rejects on failover ("tool_use ids must be
      // unique") and which mapped results onto the wrong call by id.
      id: `ollama-${randomUUID()}`,
      name: tc.function.name,
      input: tc.function.arguments as import("../../types/index.js").JsonObject,
    }));

    // "length" is Ollama's word for hitting num_predict. Reported as end_turn,
    // a cut-off answer was delivered as finished and never continued.
    const stopReason = toolCalls.length > 0
      ? "tool_use"
      : data.done_reason === "length" ? "max_tokens" : "end_turn";

    return {
      text,
      toolCalls,
      stopReason,
      usage: {
        inputTokens: data.prompt_eval_count ?? 0,
        outputTokens: data.eval_count ?? 0,
        totalTokens: (data.prompt_eval_count ?? 0) + (data.eval_count ?? 0),
      },
    };
  }
}

// --- Ollama API types ---

interface OllamaMessage {
  role: "system" | "user" | "assistant" | "tool";
  content: string;
  tool_calls?: Array<{
    function: { name: string; arguments: Record<string, unknown> };
  }>;
}

interface OllamaResponse {
  message: {
    content: string;
    tool_calls?: Array<{
      function: { name: string; arguments: Record<string, unknown> };
    }>;
  };
  /** Why generation stopped: "stop", "length" (num_predict reached), "load", "unload". */
  done_reason?: string;
  prompt_eval_count?: number;
  eval_count?: number;
}
