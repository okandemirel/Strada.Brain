import type { IAIProvider } from "./provider.interface.js";
import { pinFor } from "./selection/model-pins.js";
import { ClaudeProvider, DEFAULT_CLAUDE_MODEL } from "./claude.js";
import { OpenAIProvider } from "./openai.js";
import type { AnthropicAuthMode, OpenAIAuthMode } from "../../config/config.js";
import { OllamaProvider } from "./ollama.js";
import { FallbackChainProvider, type ChainAttemptMeta } from "./fallback-chain.js";
import { GeminiProvider } from "./gemini.js";
import { DeepSeekProvider } from "./deepseek.js";
import { QwenProvider } from "./qwen.js";
import { KimiProvider } from "./kimi.js";
import { MiniMaxProvider } from "./minimax.js";
import { GroqProvider } from "./groq.js";
import { MistralProvider } from "./mistral.js";
import { TogetherProvider } from "./together.js";
import { FireworksProvider } from "./fireworks.js";
import { OpencodeProvider } from "./opencode.js";
import { OpenRouterProvider } from "./openrouter.js";
import { createHash } from "node:crypto";
import { getLogger } from "../../utils/logger.js";
import { hasAnthropicSubscriptionCredential, hasOpenAISubscriptionCredential } from "./subscription-credential.js";
import { recordSeatEndpoint } from "./selection/seat-price.js";
import { overlayModelShape } from "./selection/model-shape.js";
import { isListedClaudeModel } from "./claude-model-catalog.js";

/**
 * Maps provider names to their dedicated class constructors.
 * Each class extends OpenAIProvider with provider-specific defaults.
 */
type OpenAICompatibleProviderConstructor = new (
  apiKey: string,
  model?: string,
  baseUrl?: string,
  /** Instance label = registry name; keeps sibling accounts distinct in health/routing. */
  label?: string,
) => OpenAIProvider;

const PROVIDER_CLASS_MAP: Record<string, OpenAICompatibleProviderConstructor> = {
  gemini: GeminiProvider,
  deepseek: DeepSeekProvider,
  qwen: QwenProvider,
  kimi: KimiProvider,
  minimax: MiniMaxProvider,
  groq: GroqProvider,
  mistral: MistralProvider,
  together: TogetherProvider,
  fireworks: FireworksProvider,
  opencode: OpencodeProvider,
  opencode2: OpencodeProvider,
  opencode3: OpencodeProvider,
  openrouter: OpenRouterProvider,
};

/**
 * Known provider presets with their default base URLs and models.
 * All non-Claude/Ollama providers use the OpenAI-compatible API format.
 */
export const PROVIDER_PRESETS: Record<
  string,
  { baseUrl: string; defaultModel: string; label: string }
> = {
  openai: {
    baseUrl: "https://api.openai.com/v1",
    defaultModel: "gpt-5.2",
    label: "OpenAI",
  },
  deepseek: {
    baseUrl: "https://api.deepseek.com/v1",
    defaultModel: "deepseek-chat",
    label: "DeepSeek",
  },
  qwen: {
    baseUrl: "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
    defaultModel: "qwen-max",
    label: "Qwen (Alibaba)",
  },
  kimi: {
    baseUrl: "https://api.kimi.com/coding/v1",
    defaultModel: "kimi-for-coding",
    label: "Kimi (Moonshot)",
  },
  minimax: {
    baseUrl: "https://api.minimax.io/v1",
    defaultModel: "MiniMax-M2.7",
    label: "MiniMax",
  },
  groq: {
    baseUrl: "https://api.groq.com/openai/v1",
    defaultModel: "openai/gpt-oss-120b",
    label: "Groq",
  },
  mistral: {
    baseUrl: "https://api.mistral.ai/v1",
    defaultModel: "mistral-large-latest",
    label: "Mistral",
  },
  together: {
    baseUrl: "https://api.together.xyz/v1",
    defaultModel: "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
    label: "Together AI",
  },
  fireworks: {
    baseUrl: "https://api.fireworks.ai/inference/v1",
    defaultModel: "accounts/fireworks/models/llama4-maverick-instruct-basic",
    label: "Fireworks AI",
  },
  gemini: {
    baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
    defaultModel: "gemini-3-flash-preview",
    label: "Google Gemini",
  },
  opencode: {
    baseUrl: "https://opencode.ai/zen/v1",
    // BARE id (no "opencode/" namespace — the API rejects the prefix) and a model that
    // still exists per live GET /models. OpencodeProvider also strips any stray prefix.
    defaultModel: "qwen3.6-plus",
    label: "OpenCode (Zen/Go)",
  },
  opencode2: {
    baseUrl: "https://opencode.ai/zen/v1",
    defaultModel: "qwen3.6-plus",
    label: "OpenCode #2 (Zen)",
  },
  opencode3: {
    baseUrl: "https://opencode.ai/zen/v1",
    defaultModel: "qwen3.6-plus",
    label: "OpenCode #3 (Zen)",
  },
  openrouter: {
    baseUrl: "https://openrouter.ai/api/v1",
    defaultModel: "openai/gpt-5.2",
    label: "OpenRouter",
  },
};

/**
 * Provider configuration for the registry.
 */
export interface ProviderConfig {
  /** Provider name (must match a preset key or "claude"/"ollama") */
  name: string;
  /** API key (not needed for Ollama) */
  apiKey?: string;
  /** Anthropic auth mode */
  anthropicAuthMode?: AnthropicAuthMode;
  /** Optional long-lived Claude auth token for bearer auth */
  anthropicAuthToken?: string;
  /** OpenAI auth mode */
  openaiAuthMode?: OpenAIAuthMode;
  /** Optional local Codex auth.json path for ChatGPT/Codex subscription access */
  openaiChatgptAuthFile?: string;
  /** Optional manual ChatGPT/Codex access token override */
  openaiSubscriptionAccessToken?: string;
  /** Optional ChatGPT workspace/account id override */
  openaiSubscriptionAccountId?: string;
  /** Override model */
  model?: string;
  /** Override base URL */
  baseUrl?: string;
  /**
   * The chooser picked `model` from this account's own served list. Only a
   * ChatGPT subscription reads it: without it the subscription sends its pinned
   * model whatever it is built with.
   */
  accountListedModel?: boolean;
}

export interface ProviderCredential {
  apiKey?: string;
  anthropicAuthMode?: AnthropicAuthMode;
  anthropicAuthToken?: string;
  openaiAuthMode?: OpenAIAuthMode;
  openaiChatgptAuthFile?: string;
  openaiSubscriptionAccessToken?: string;
  openaiSubscriptionAccountId?: string;
}

export type ProviderCredentialMap = Record<string, ProviderCredential | undefined>;

/**
 * Build a provider from configuration, its request shape narrowed by what is
 * known about the model it will ask for.
 */
export function createProvider(requested: ProviderConfig): IAIProvider {
  // A pinned seat's model is sent as written, also by a ChatGPT subscription.
  const pin = pinFor(requested.name, requested.model);
  const config = pin === undefined ? requested : { ...requested, model: pin, accountListedModel: true };
  const provider = buildProvider(config);
  const { name } = config;
  // A ChatGPT subscription sends its own pinned model, not the one configured
  // here, so there is nothing known to lay over it.
  if (name === "openai" && hasOpenAISubscriptionCredential(config) && pin === undefined) return provider;
  const claude = name === "claude" || name === "anthropic";
  const model = config.model ?? defaultModelFor(name) ?? "gpt-4o";
  // A Claude id the catalogue does not list runs on a guessed cap; there the stated one replaces it.
  overlayModelShape(provider, name, model, claude && !isListedClaudeModel(model));
  return provider;
}

/** The model a provider runs when none is configured for it. */
function defaultModelFor(name: string): string | undefined {
  if (name === "claude" || name === "anthropic") return DEFAULT_CLAUDE_MODEL;
  return name === "ollama" ? "llama3.3" : PROVIDER_PRESETS[name]?.defaultModel;
}

function buildProvider(config: ProviderConfig): IAIProvider {
  const { name } = config;

  if (name === "claude" || name === "anthropic") {
    if (config.anthropicAuthMode === "claude-subscription" && !config.anthropicAuthToken) {
      throw new Error("Claude subscription auth requires ANTHROPIC_AUTH_TOKEN");
    }
    if (!config.apiKey && !hasAnthropicSubscriptionCredential(config)) {
      throw new Error("Claude provider requires an API key or Claude subscription auth token");
    }
    if (hasAnthropicSubscriptionCredential(config)) {
      return new ClaudeProvider(
        {
          mode: "claude-subscription",
          authToken: config.anthropicAuthToken!,
        },
        config.model,
      );
    }
    return new ClaudeProvider(config.apiKey!, config.model);
  }

  if (name === "ollama") {
    return new OllamaProvider(
      config.model ?? "llama3.3",
      config.baseUrl ?? "http://localhost:11434",
    );
  }

  if (name === "openai") {
    if (!config.apiKey && !hasOpenAISubscriptionCredential(config)) {
      throw new Error("OpenAI provider requires an API key or ChatGPT/Codex subscription auth");
    }
    const auth = hasOpenAISubscriptionCredential(config)
      ? {
          mode: "chatgpt-subscription" as const,
          accessToken: config.openaiSubscriptionAccessToken,
          accountId: config.openaiSubscriptionAccountId,
          authFile: config.openaiChatgptAuthFile,
          accountListedModel: config.accountListedModel,
        }
      : {
          mode: "api-key" as const,
          apiKey: config.apiKey!,
        };
    return new OpenAIProvider(
      auth,
      config.model ?? PROVIDER_PRESETS["openai"]!.defaultModel,
      config.baseUrl ?? PROVIDER_PRESETS["openai"]!.baseUrl,
      PROVIDER_PRESETS["openai"]!.label,
    );
  }

  // OpenAI-compatible provider (use preset or class map)
  const preset = PROVIDER_PRESETS[name];
  const baseUrl = config.baseUrl ?? preset?.baseUrl;
  const model = config.model ?? preset?.defaultModel ?? "gpt-4o";

  if (!baseUrl) {
    throw new Error(
      `Unknown provider "${name}". Available: claude, ollama, ${Object.keys(PROVIDER_PRESETS).join(", ")}`,
    );
  }

  if (!config.apiKey) {
    throw new Error(`${preset?.label ?? name} provider requires an API key`);
  }

  // Which feed provider prices this seat depends on where it points. Only a
  // configured URL is recorded: a caller that passes none says nothing about it.
  if (config.baseUrl) recordSeatEndpoint(name, config.baseUrl);

  // Use dedicated class if available, otherwise fall back to generic OpenAIProvider
  const ProviderClass = PROVIDER_CLASS_MAP[name];
  if (ProviderClass) {
    // Pass the REGISTRY name as the instance label: health/cooldown/routing
    // key on provider.name, so sibling accounts of the same vendor
    // (opencode/opencode2/…) must not collapse into one identity.
    return new ProviderClass(config.apiKey, model, baseUrl, preset?.label ?? name);
  }

  return new OpenAIProvider(config.apiKey, model, baseUrl, preset?.label ?? name);
}

/**
 * Build a provider chain from a comma-separated provider string.
 *
 * Format: "claude,deepseek,ollama"
 * Each provider uses its own env var for the API key:
 *   CLAUDE_API_KEY, DEEPSEEK_API_KEY, OLLAMA_BASE_URL, etc.
 *
 * Returns a single provider or a FallbackChainProvider if multiple.
 */
/** One position of an ordered chain: a seat and the model it is asked for. */
export interface ChainMember {
  readonly seat: string;
  /** Absent: the model the seat is configured to run. */
  readonly model?: string;
  /** As ChainAttemptMeta.newcomer. */
  readonly newcomer?: boolean;
  /** As ProviderConfig.accountListedModel. */
  readonly accountListedModel?: boolean;
}

export function buildProviderChain(
  providerNames: string[],
  credentials: ProviderCredentialMap,
  overrides?: {
    models?: Record<string, string>;
    baseUrls?: Record<string, string>;
    /** Per-attempt first-response timeout (ms) for the chain; see FallbackChainProvider. */
    attemptTimeoutMs?: number;
    /** Notified (canonical provider, model) when an attempt times out with no response. */
    onModelUnresponsive?: (provider: string, model: string) => void;
    /** Notified (canonical provider, model) when an attempt succeeds. */
    onModelResponsive?: (provider: string, model: string) => void;
    /** Notified (canonical provider, model) when a member fails. */
    onMemberFailure?: (provider: string, model: string) => void;
    /**
     * The chain position by position, in place of `providerNames`: a seat may
     * appear twice, with two models.
     */
    members?: readonly ChainMember[];
  },
): IAIProvider {
  const logger = getLogger();
  const providers: IAIProvider[] = [];
  // Canonical provider+model per successfully-created provider, index-aligned with
  // `providers`, so the chain can attribute a first-response timeout to the right model.
  const attemptMeta: ChainAttemptMeta[] = [];

  for (const member of overrides?.members ?? providerNames.map((seat): ChainMember => ({ seat }))) {
    const trimmed = member.seat.trim().toLowerCase();
    const wanted = member.model ?? overrides?.models?.[trimmed];
    const asked = pinFor(trimmed, wanted) ?? wanted;
    try {
      const credential = credentials[trimmed] ?? {};
      const provider = createProvider({
        name: trimmed,
        apiKey: credential.apiKey,
        anthropicAuthMode: credential.anthropicAuthMode,
        anthropicAuthToken: credential.anthropicAuthToken,
        openaiAuthMode: credential.openaiAuthMode,
        openaiChatgptAuthFile: credential.openaiChatgptAuthFile,
        openaiSubscriptionAccessToken: credential.openaiSubscriptionAccessToken,
        openaiSubscriptionAccountId: credential.openaiSubscriptionAccountId,
        model: asked,
        baseUrl: overrides?.baseUrls?.[trimmed],
        accountListedModel: member.accountListedModel,
      });
      providers.push(provider);
      attemptMeta.push({
        provider: trimmed,
        model: asked ?? defaultModelFor(trimmed) ?? "",
        newcomer: member.newcomer,
      });

      const preset = PROVIDER_PRESETS[trimmed];
      // A fingerprint, never characters of the key: keys without a vendor
      // prefix (hex/alphanumeric) leaked real secret material into every boot
      // log. Same hash family seatIdentity uses, so the two can be matched.
      const keyFingerprint = (credential.apiKey
        ? `sha256:${createHash("sha256").update(credential.apiKey).digest("hex").slice(0, 8)}`
        : undefined)
        ?? (hasAnthropicSubscriptionCredential({
          anthropicAuthMode: credential.anthropicAuthMode,
          anthropicAuthToken: credential.anthropicAuthToken,
        })
          ? "(subscription)"
          : undefined)
        ?? (hasOpenAISubscriptionCredential({
          openaiAuthMode: credential.openaiAuthMode,
          openaiChatgptAuthFile: credential.openaiChatgptAuthFile,
          openaiSubscriptionAccessToken: credential.openaiSubscriptionAccessToken,
          openaiSubscriptionAccountId: credential.openaiSubscriptionAccountId,
        })
          ? "(subscription)"
          : undefined);
      logger.info(`Provider ready: ${provider.name}`, {
        model: asked ?? preset?.defaultModel ?? "default",
        key: keyFingerprint ?? "(none)",
      });
    } catch (error) {
      logger.warn(
        `Skipping provider "${trimmed}": ${error instanceof Error ? error.message : error}`,
      );
    }
  }

  if (providers.length === 0) {
    throw new Error("No valid providers configured");
  }

  return new FallbackChainProvider(providers, {
    attemptTimeoutMs: overrides?.attemptTimeoutMs,
    attemptMeta,
    onModelUnresponsive: overrides?.onModelUnresponsive,
    onModelResponsive: overrides?.onModelResponsive,
    onMemberFailure: overrides?.onMemberFailure,
  });
}
