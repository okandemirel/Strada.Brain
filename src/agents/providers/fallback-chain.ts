import type {
  IAIProvider,
  ConversationMessage,
  ToolDefinition,
  ProviderResponse,
  StreamCallback,
  ProviderCapabilities,
  IStreamingProvider,
  ProviderCallOptions,
} from "./provider.interface.js";
import type { MessageContent, TokenUsage } from "./provider-core.interface.js";
import { LostUsage, forgetBilledUsage } from "./lost-usage.js";
import { supportsStreaming } from "./provider.interface.js";
import { billedChat } from "./billed-call.js";
import { getLogger } from "../../utils/logger.js";
import { usageFields } from "./provider-call-log.js";
import { ProviderHealthRegistry } from "./provider-health.js";
import { sanitizeSecrets } from "../../security/secret-sanitizer.js";
import { QUOTA_LIMIT_RE, holdsNoAnswer } from "../orchestrator-runtime-utils.js";
import { QuotaExhaustedError, QUOTA_EXHAUSTED_PHRASE, sleep, parseResetDurationMs } from "../../common/fetch-with-retry.js";
import type { BackoffInfo } from "../../common/fetch-with-retry.js";
import { CODEX_MODEL_UNSUPPORTED_RE } from "./codex-model-rejection.js";
import { MODEL_UNSUPPORTED_RE, httpStatusOf, reportsHttpStatus } from "./provider-error-status.js";
import { isFreeSeat } from "../../common/cost-model.js";

/**
 * Check whether a provider error is likely caused by the request itself
 * (e.g., malformed tool_calls, invalid schema) rather than a transient
 * provider issue. Non-retryable errors should NOT fall through to the
 * next provider because they would fail identically.
 */
/**
 * Slack added to the bounded all-cooled recovery wait: the sleep runs on the monotonic clock
 * while cooldownUntil is compared against wall-clock Date.now(), so ms-scale timer truncation /
 * clock slew can resolve the sleep a hair before the wall-clock expiry (observed as a CI flake:
 * the loop still saw the provider cooled → attempted=0 abort). Noise-scale vs the 60s wait bound.
 */
const RECOVERY_WAIT_SLACK_MS = 10;

/** Image blocks the user turns of a conversation carry. */
function countImages(messages: readonly ConversationMessage[]): number {
  let images = 0;
  for (const msg of messages) {
    if (msg.role !== "user" || typeof msg.content === "string") continue;
    for (const block of msg.content as MessageContent[]) if (block.type === "image") images++;
  }
  return images;
}

/** Regex for provider-specific reasoning protocol errors that should fall through */
const REASONING_CONTENT_RE = /reasoning_content/i;
/**
 * A 400 that names a request shape EVERY provider would reject identically: a
 * body that is not valid JSON, or a conversation with no messages. Only these
 * (and an invalid tool schema, below) end the chain. Matching "invalid" was
 * far too broad — nearly every vendor 400 carries `invalid_request_error`, so
 * a credit wall, a context overflow or a provider-specific id rule ended the
 * whole chain while a healthy sibling received zero calls.
 */
const UNIVERSAL_BAD_REQUEST_RE = /malformed|could not parse[\s\S]{0,40}json|invalid json|json[\s\S]{0,20}parse error|messages?:?[\s\S]{0,20}(?:is|are) required|at least one message/i;
/**
 * The provider's ACCOUNT cannot pay for this request (Anthropic "credit balance
 * is too low", OpenAI `insufficient_quota`, DeepSeek/OpenRouter 402s). Often a
 * 400: about this seat, not the request — bench it like a quota and fail over.
 */
const BILLING_RE = /credit balance|insufficient[_ ](?:quota|balance|credits?|funds)|payment required|API error 402\b|^402\b|billing details/i;
/**
 * Tool-call id format and call/result pairing rules differ per vendor (length,
 * charset, uniqueness). A sibling with its own rules may accept the same history.
 */
const TOOL_CALL_ID_RULE_RE = /tool[_ ]?(?:call|use)[_ ]?ids?\b|tool_call_id|tool_result|tool_use_id|no tool output found/i;
/**
 * A ChatGPT/Codex SUBSCRIPTION rejecting the configured model with HTTP 400/404
 * ("The 'X' model is not supported when using Codex with a ChatGPT account." — or
 * Strada's own "... is not accepted by the ChatGPT/Codex subscription endpoint").
 * Unlike the generic MODEL_UNSUPPORTED_RE (an OpenCode/Zen gateway mismatch
 * that SHOULD fail over to a healthy sibling), this is a STATIC per-provider config
 * mismatch: the subscription only serves a fixed set of Codex models, so retrying or
 * failing over the SAME pinned model just re-fails identically while churning this
 * otherwise-healthy provider's health. It is therefore classified NON-retryable AND
 * excluded from health recording, so the chain surfaces the clear actionable message
 * (set a Codex-supported model / use API-key mode) instead of collapsing to a false
 * "no available provider" when the only sibling is on cooldown.
 *
 * The recogniser regex itself lives in codex-model-rejection.ts so it stays in sync
 * with the message openai.ts/preflight build (a shared cross-module contract).
 */
/** Regex for invalid tool/schema errors (about OUR tool list, which every provider receives) */
const INVALID_TOOL_RE = /invalid.*tool|tool.*invalid|invalid.*schema/i;
/** Regex patterns for reasoning model timeout detection */
const ABORT_RE = /abort/i;
const CANCEL_RE = /cancel/i;
const TASK_INTERRUPTED_RE = /task\.interrupted/i;
/** Server overload statuses (HTTP 529, 503) — trigger extended cooldown */
const OVERLOAD_STATUSES = [503, 529] as const;
/**
 * The "rate-limited" phrasing fetch-with-retry.ts emits. With a 429 status it
 * classifies a failure as rate-limited, NOT as an "unresponsive endpoint". The
 * status is read by reportsHttpStatus: a bare 429 anywhere in a 400 body is
 * not one.
 */
const RATE_LIMIT_RE = /rate.?limit/i;
/** Seat + model pairs already warned about; per process, since a chain is re-created on a cache miss. */
const warnedModelMismatches = new Set<string>();
/**
 * Cross-boundary fallback recogniser for a HARD QUOTA STOP (a 429 whose Retry-After
 * exceeds our entire retry budget). The primary signal is `instanceof QuotaExhaustedError`
 * (preserved across the provider call), but if a wrapper ever flattens it to a plain
 * Error the message still carries this distinct phrase — so the chain reliably classifies
 * it as a quota stop (long cooldown + fail over) rather than a transient rate-limit.
 * Derived from the shared QUOTA_EXHAUSTED_PHRASE constant (the exact literal QuotaExhaustedError
 * builds its message from) so the two stay coupled — if the wording is edited in
 * fetch-with-retry.ts, this recogniser tracks it instead of silently going stale.
 */
const QUOTA_HARD_STOP_RE = new RegExp(QUOTA_EXHAUSTED_PHRASE, "i");

/**
 * Internal-only wrapper marking a STREAMING attempt that failed AFTER it already
 * delivered output chunks to the consumer. The wrapper never escapes this module:
 * tryWithFallback unwraps it and rethrows {@link MidStreamFailureError.underlying}
 * so downstream error taxonomy (rate-limit / quota / abort classification) keeps
 * working unchanged.
 */
class MidStreamFailureError extends Error {
  constructor(
    readonly providerName: string,
    readonly underlying: unknown,
  ) {
    super(`stream failed after partial output was delivered by "${providerName}"`);
    this.name = "MidStreamFailureError";
  }
}

/**
 * THIS provider cannot serve THIS request — but a sibling might.
 *
 * A ChatGPT/Codex subscription rejecting its pinned model is a static config
 * mismatch for that provider, and a context-length refusal is about the model
 * that was asked, not about the request in general. Both were treated as
 * "no provider can do this": the chain threw the first provider's error and a
 * healthy sibling received ZERO calls (Codex 2026-09-12 AE#6).
 */
function providerCannotServe(error: unknown): boolean {
  const msg = error instanceof Error ? error.message : String(error);
  if (CODEX_MODEL_UNSUPPORTED_RE.test(msg)) return true;
  // A context window is a property of the model, and siblings have their own.
  // Wording differs per vendor: OpenAI "maximum context length" /
  // `context_length_exceeded`, Anthropic "prompt is too long", Gemini "exceeds
  // the maximum number of tokens allowed".
  return /context length|context window|too many tokens|maximum context|context_length_exceeded|prompt is too long|exceeds the maximum number of tokens/i.test(msg);
}

/**
 * Whether the error is an HTTP 400. SDK errors (Anthropic's APIError) carry the
 * status as a number; fetch-with-retry and the adapters put it in the message.
 */
function isBadRequestStatus(error: unknown, msg: string): boolean {
  const status = error !== null && typeof error === "object" ? (error as { status?: unknown }).status : undefined;
  if (typeof status === "number") return status === 400;
  return /\b400\b/.test(msg);
}

/** The provider's account cannot pay for the request: bench like a quota, fail over. */
function isBillingRejection(msg: string): boolean {
  return BILLING_RE.test(msg);
}

function isNonRetryableRequestError(error: unknown): boolean {
  const msg = error instanceof Error ? error.message : String(error);
  if (REASONING_CONTENT_RE.test(msg)) return false;
  // A provider that cannot serve this request is skipped, not fatal (AE#6).
  if (providerCannotServe(error)) return false;
  // Model-not-supported / ModelError is a per-provider config mismatch, not a fatal
  // auth/request error — retryable so the chain fails over to a healthy sibling.
  if (MODEL_UNSUPPORTED_RE.test(msg)) return false;
  // About this seat's account or this vendor's id rules, not the request.
  if (isBillingRejection(msg) || TOOL_CALL_ID_RULE_RE.test(msg)) return false;
  // 401/403 used to end the chain here. They are handled on their own path now:
  // a rejected credential is about THIS provider's key, and says nothing about
  // the sibling that might answer perfectly well. A 400 ends the chain only when
  // it names a shape the next provider would reject identically; any other 400
  // is about what THIS provider accepts, and a sibling gets its turn.
  if (isBadRequestStatus(error, msg) && UNIVERSAL_BAD_REQUEST_RE.test(msg)) return true;
  if (INVALID_TOOL_RE.test(msg)) return true;
  return false;
}

/**
 * A credential the provider refused: HTTP 401, or a 403 that is not about quota.
 *
 * Measured 2026-08-23: a provider whose key had been revoked failed
 * preflight, was reported as failed — and was tried again and again during the
 * run, each 401 ending the whole chain call rather than that provider's turn in
 * it. One of them blocked the task.
 */
function isCredentialRejection(error: unknown): boolean {
  const msg = error instanceof Error ? error.message : String(error);
  // OpenCode/Zen answers a model it does not serve with a 401 `ModelError`. The
  // key is fine: benching it took the seat from every chat and every model for
  // 8h, persisted across restarts, and the log said to rotate a working key.
  if (MODEL_UNSUPPORTED_RE.test(msg) || CODEX_MODEL_UNSUPPORTED_RE.test(msg)) return false;
  // The response's own status decides when the error names one; a 400 whose
  // body cites `messages[401]` is not a refused key.
  const status = httpStatusOf(error, msg);
  if (status !== undefined) return status === 401 || (status === 403 && !QUOTA_LIMIT_RE.test(msg));
  if (/\b403\b/.test(msg) && QUOTA_LIMIT_RE.test(msg)) return false;
  return /\b40[13]\b/.test(msg);
}

/**
 * A provider response that produced no usable output: no visible text AND no tool
 * calls. Detection is by CONTENT only — the token count is intentionally ignored so
 * a dropped/absent usage frame is never mistaken for an empty answer (audit #18).
 */
/** Long enough for a transient blip to pass, short enough not to stall a task. */
const EMPTY_RESPONSE_RETRY_DELAY_MS = 1_500;

/**
 * Pause before asking a stalled provider again.
 *
 * Short on purpose: a first-response stall has already cost the whole budget,
 * and the measured recovery was immediate — the endpoint that stayed silent past
 * 300s answered a fresh request seconds later.
 */
const FIRST_RESPONSE_STALL_RETRY_DELAY_MS = 2_000;

/** For a provider that never said how long it needs; the historical value. */
const DEFAULT_PROBE_TIMEOUT_MS = 15_000;
/** A provider saying the FREE tier's own cap is spent — a quota, not congestion. */
const FREE_TIER_LIMIT_RE = /FreeUsageLimit|free[- ]?tier[^.]{0,20}(limit|quota)|free usage limit/i;

/**
 * Thrown by the per-attempt first-response timeout. Distinct type so the catch
 * path can both treat it as a retryable failure (fail over) AND notify
 * onModelUnresponsive, which lets the manager auto-demote a model that keeps
 * failing to respond.
 */
class FirstResponseTimeoutError extends Error {}

/**
 * Thrown when an attempt fails specifically because the provider rate-limited us
 * (HTTP 429) — either the provider's retry wrapper exhausted its 429 retries, or a
 * 429 backoff was still in flight when the budget elapsed. Distinct type so the
 * catch path reports it honestly as rate-limiting instead of "unresponsive endpoint",
 * and so it is NOT counted as an unresponsive-streak auto-demote signal (a
 * rate-limited model is alive, just throttled).
 */
class RateLimitedError extends Error {}

/** Canonical provider name + model id for one chain position (for auto-demote). */
export interface ChainAttemptMeta {
  readonly provider: string;
  readonly model: string;
}

/**
 * Control surface handed to a single provider attempt. `markActivity` proves the
 * endpoint is alive (stream chunk or deliberate retry backoff) and resets the
 * first-response timer; `onBackoff` is forwarded to the provider's HTTP retry wrapper
 * so a deliberate 429 backoff resets the timer AND is classified as rate-limiting;
 * `timeoutSignal` cancels the underlying call when the first-response budget elapses.
 */
interface AttemptControl {
  markActivity: () => void;
  onBackoff: (info: { status: number; delayMs: number }) => void;
  timeoutSignal?: AbortSignal;
}

/**
 * Provider that chains multiple AI providers with automatic fallback.
 *
 * Tries providers in order. If one fails, falls through to the next.
 * Non-retryable errors (400 bad request, auth failures) are re-thrown
 * immediately without trying subsequent providers.
 * Logs each attempt and failure for observability.
 */
export class FallbackChainProvider implements IAIProvider, IStreamingProvider {
  readonly name: string;
  readonly capabilities: ProviderCapabilities;
  private readonly providers: IAIProvider[];
  /**
   * Per-attempt first-response hard timeout (ms); 0 disables it. A provider that
   * accepts the connection but sends no response / first stream chunk within this
   * window is aborted and turned into a RETRYABLE error so the chain counts a
   * failure and fails over — instead of hanging indefinitely on a dead model/endpoint.
   * Streaming attempts clear the timer on their first chunk, so long healthy streams
   * are never cut short (the orchestrator's stall timeout governs mid-stream).
   */
  private readonly attemptTimeoutMs: number;
  /** Canonical provider+model per chain position, for auto-demote notifications. */
  private readonly attemptMeta: readonly ChainAttemptMeta[];
  /** Called when an attempt times out with no first response (→ auto-demote candidate). */
  private readonly onModelUnresponsive?: (provider: string, model: string) => void;
  /** Called when an attempt succeeds (clears a model's unresponsive streak). */
  private readonly onModelResponsive?: (provider: string, model: string) => void;
  /** Number of providers in this chain (used for single-provider detection). */
  get providerCount(): number { return this.providers.length; }
  /** Guards against thundering-herd concurrent probes to the same recovering provider. */
  /**
   * Recovery probes in flight, by provider, so a second caller WAITS for the
   * probe instead of failing on the spot. Measured 2026-09-08 15:17-15:19: a
   * degraded OpenCode needed one probe (114 s to first byte); every call
   * that arrived meanwhile got "A recovery probe was already in flight …
   * this call measured nothing", the goal decomposer burned its four rounds
   * in 90 s, the sprint settled blocked, and the campaign charged an attempt
   * — for a provider that answered the probe 24 s later.
   */
  private readonly probing = new Map<string, Promise<void>>();
  /** Throttle flag so the single-point-of-failure warning fires once per collapse. */
  private spofWarned = false;
  // Thinking disable state now lives in ProviderHealthRegistry singleton
  // to survive FallbackChainProvider re-creation on cache misses.

  constructor(providers: IAIProvider[], options: {
    attemptTimeoutMs?: number;
    attemptMeta?: readonly ChainAttemptMeta[];
    onModelUnresponsive?: (provider: string, model: string) => void;
    onModelResponsive?: (provider: string, model: string) => void;
  } = {}) {
    if (providers.length === 0) {
      throw new Error("FallbackChainProvider requires at least one provider");
    }
    this.providers = providers;
    this.attemptTimeoutMs = Math.max(0, options.attemptTimeoutMs ?? 0);
    this.attemptMeta = options.attemptMeta ?? [];
    this.onModelUnresponsive = options.onModelUnresponsive;
    this.onModelResponsive = options.onModelResponsive;
    this.name = `chain(${providers.map((p) => p.name).join("→")})`;
    // Aggregate capabilities - use primary provider's limits where sensible
    this.capabilities = {
      maxTokens: providers[0]!.capabilities.maxTokens,
      streaming: providers.some((p) => p.capabilities.streaming),
      structuredStreaming: providers.some((p) => p.capabilities.structuredStreaming),
      toolCalling: providers.every((p) => p.capabilities.toolCalling),
      vision: providers.some((p) => p.capabilities.vision),
      systemPrompt: providers.every((p) => p.capabilities.systemPrompt),
      contextWindow: Math.max(...providers.map(p => p.capabilities.contextWindow ?? 0)),
      thinkingSupported: providers.some(p => p.capabilities.thinkingSupported),
      specialFeatures: [...new Set(providers.flatMap(p => p.capabilities.specialFeatures ?? []))],
    };
  }

  /**
   * The order members are asked in. A request that carries an image goes to the
   * members that can see it first, in chain order, and the blind ones stay
   * behind them as the last resort. Without this a free text-only head answered
   * every image request with the image stripped, and a vision seat further down
   * (paid, say) was never asked (owner's decision on task #125: open it only
   * when the request really carries an image). One line says so whenever the
   * reorder puts a live seeing member ahead of a blind one; a seeing member in
   * cooldown is not named, since the loop will not ask it.
   */
  private attemptOrder(messages: ConversationMessage[], label: string): number[] {
    const inChainOrder = this.providers.map((_, i) => i);
    if (countImages(messages) === 0) return inChainOrder;
    const seeing = inChainOrder.filter((i) => this.providers[i]!.capabilities.vision);
    const blind = inChainOrder.filter((i) => !this.providers[i]!.capabilities.vision);
    if (seeing.length === 0 || blind.length === 0 || seeing[0]! < blind[0]!) return inChainOrder;
    const health = ProviderHealthRegistry.getInstance();
    const live = seeing.filter((i) => health.isAvailable(this.providers[i]!.name));
    if (live.length > 0 && blind[0]! < live[0]!) {
      getLogger().info(`Request carries an image; vision-capable seats go ahead of the blind ones (${label})`, {
        seeing: live.map((i) => this.seatOf(i)),
        skipped: blind.filter((i) => i < live[0]!).map((i) => this.seatOf(i).provider),
      });
    }
    return [...seeing, ...blind];
  }

  /** Seat, model and whether a call on it is free (cost-model's isFreeSeat), for the log. */
  private seatOf(i: number): { provider: string; model?: string; paid: boolean } {
    const provider = this.attemptMeta[i]?.provider ?? this.providers[i]!.name;
    const model = this.attemptMeta[i]?.model || undefined;
    return { provider, model, paid: !isFreeSeat(provider, model) };
  }

  /**
   * Strip image content blocks from messages when the target provider
   * doesn't support vision. Text-only content is preserved as-is. The caller
   * logs a warning when this removes anything: the member answers blind.
   */
  private stripImages(
    messages: ConversationMessage[],
    provider: IAIProvider
  ): ConversationMessage[] {
    if (provider.capabilities.vision) return messages;

    return messages.map((msg) => {
      if (msg.role !== "user" || typeof msg.content === "string") return msg;
      const filtered = (msg.content as MessageContent[]).filter(
        (block) => block.type !== "image"
      );
      // If all blocks were images, replace with a placeholder so the message isn't empty
      if (filtered.length === 0) {
        return { ...msg, content: "[image removed — provider does not support vision]" };
      }
      // If only text remains, collapse to plain string for simplicity
      if (filtered.length === 1 && filtered[0]!.type === "text") {
        return { ...msg, content: filtered[0]!.text };
      }
      return { ...msg, content: filtered };
    }) as ConversationMessage[];
  }

  /**
   * Merge the per-attempt timeout signal into the caller's options so aborting the
   * attempt (on first-response timeout) actually cancels the underlying fetch.
   */
  private withTimeoutSignal(
    options: { signal?: AbortSignal; externalSignal?: AbortSignal } | undefined,
    timeoutSignal?: AbortSignal,
  ): { signal?: AbortSignal; externalSignal?: AbortSignal } | undefined {
    if (!timeoutSignal) return options;
    const composed = options?.signal
      ? AbortSignal.any([options.signal, timeoutSignal])
      : timeoutSignal;
    return { ...options, signal: composed };
  }

  async chat(
    systemPrompt: string,
    messages: ConversationMessage[],
    tools: ToolDefinition[],
    options?: ProviderCallOptions,
  ): Promise<ProviderResponse> {
    return this.tryWithFallback("chat", (provider, safeMessages, ctl) =>
      provider.chat(systemPrompt, safeMessages, tools, {
        ...this.withTimeoutSignal(options, ctl.timeoutSignal),
        onBackoff: withCallerBackoff(ctl.onBackoff, options?.onBackoff),
      }),
      messages,
      options?.externalSignal,
      options?.signal,
    );
  }

  async chatStream(
    systemPrompt: string,
    messages: ConversationMessage[],
    tools: ToolDefinition[],
    onChunk: StreamCallback,
    options?: ProviderCallOptions,
  ): Promise<ProviderResponse> {
    return this.tryWithFallback("streaming", (provider, safeMessages, ctl) => {
      // Whether THIS attempt already put a byte in the consumer's hands. Once
      // true, its failure must NOT fail over to the next provider: the consumer
      // is holding half a response and appending a second provider's full text
      // to it is corruption, not fallback (measured 2026-08-23: a mid-stream 500
      // on the primary concatenated a truncated answer with the fallback's
      // complete one). The chain instead rethrows the ORIGINAL error; the
      // run-level retry then re-executes the whole turn cleanly.
      //
      // Per attempt, not per call: an earlier member discarded as empty streamed
      // no answer (only reasoning or whitespace), and the flag it set used to
      // turn the next member's pre-output error into a "mid-stream" failure, so
      // a healthy third member was never asked.
      let emittedAny = false;
      const opts = {
        ...this.withTimeoutSignal(options, ctl.timeoutSignal),
        onBackoff: withCallerBackoff(ctl.onBackoff, options?.onBackoff),
      };
      const attempt = supportsStreaming(provider)
        ? provider.chatStream(
            systemPrompt,
            safeMessages,
            tools,
            // An empty chunk is a liveness heartbeat (reasoning, keepalive): it
            // proves activity but hands the consumer nothing, so it must not
            // forfeit failover.
            (chunk) => { ctl.markActivity(); if (chunk.length > 0) emittedAny = true; return onChunk(chunk); },
            opts,
          )
        : provider.chat(systemPrompt, safeMessages, tools, opts);
      return attempt.catch((err) => (
        emittedAny ? Promise.reject(new MidStreamFailureError(provider.name, err)) : Promise.reject(err)
      ));
    }, messages, options?.externalSignal, options?.signal);
  }

  async healthCheck(): Promise<boolean> {
    for (const provider of this.providers) {
      if (!provider.healthCheck) {
        return true;
      }
      try {
        if (await provider.healthCheck()) {
          return true;
        }
      } catch {
        // Try the next provider in the chain.
      }
    }
    return false;
  }

  async listModels(): Promise<string[]> {
    for (const provider of this.providers) {
      if (!provider.listModels) {
        continue;
      }
      try {
        const models = await provider.listModels();
        if (models.length > 0) {
          return models;
        }
      } catch {
        // Try the next provider in the chain.
      }
    }
    return [];
  }

  /**
   * Run a single provider attempt under a first-response hard timeout. Streaming
   * attempts clear the timer on their first chunk (so long, healthy streams are
   * never killed — the orchestrator's stall timeout governs mid-stream); a
   * non-streaming attempt is bounded as a whole. On timeout the underlying call is
   * aborted AND the race rejects, so it settles even if the provider ignores the
   * abort — surfacing a RETRYABLE error the caller's catch counts as a failure → fail
   * over. With attemptTimeoutMs <= 0 the attempt runs unbounded (back-compat).
   */
  /**
   * Route a failed attempt to the health method that matches its CAUSE, so the
   * provider lands on the cooldown class it earned (quota → hours, dead key →
   * session bench, overload/429 → minutes, anything else → the generic ladder).
   *
   * Shared by the real attempt AND the recovery probe. audited 2026-09-02: the
   * probe catch called the generic recordFailure() for every error, so an 8h
   * quota / credential bench that had just expired was overwritten by a
   * 30s-degraded → ≤10min escalating cooldown, and the quota-dead provider was
   * re-probed every cooldown expiry for the rest of the block (measured ladder:
   * 30s, 30s, 30s, 120s, 240s, 480s, 600s…), while allProvidersCoolingDownMs()
   * read every gap as "a member is available" and fired campaign retries into it.
   */
  private recordClassifiedFailure(
    health: ProviderHealthRegistry,
    provider: IAIProvider,
    error: unknown,
    errorMsg: string,
  ): void {
    // HARD QUOTA STOP: a 429 whose Retry-After exceeds our entire retry budget — the
    // provider cannot recover within our window (e.g. a weekly usage-limit reset days
    // out). fetch-with-retry already failed FAST (non-retryable QuotaExhaustedError),
    // so we did NOT burn the retry budget. Put THIS provider into a long cooldown
    // sized ≈ the Retry-After (capped) so it is skipped for the rest of the session.
    // This is distinct from a transient 429 (medium overload cooldown below): a quota
    // stop will not heal in minutes, so a medium cooldown would just re-pick the dead
    // provider next call.
    const quotaHardStop = error instanceof QuotaExhaustedError ? error : undefined;
    const isQuotaHardStop = quotaHardStop !== undefined || QUOTA_HARD_STOP_RE.test(errorMsg);

    // Is this failure caused by rate-limiting (HTTP 429)? Either the timeout fired
    // mid-429-backoff (RateLimitedError), or the provider's retry wrapper exhausted
    // its 429 retries and threw a "rate-limited (HTTP 429)" message. A hard quota stop
    // is handled on its own (long cooldown) branch, NOT as a transient rate-limit.
    const isRateLimited = !isQuotaHardStop
      && (error instanceof RateLimitedError || reportsHttpStatus(error, errorMsg, [429]) || RATE_LIMIT_RE.test(errorMsg));

    // Quota/billing (403) errors get a long cooldown so the provider is skipped for
    // hours. Overload (529/503) AND rate-limit (429) errors get a medium cooldown to
    // let the server recover — a 429 is transient throttling, not a billing block, so
    // it must NOT inherit the multi-hour quota cooldown. Single-provider setups use
    // shorter cooldowns since there is no fallback.
    const isSingleProvider = this.providers.length === 1;
    // A ChatGPT/Codex subscription rejecting its pinned model is a static CONFIG
    // mismatch, NOT a provider-health problem — recording a failure (or cooldown)
    // would churn an otherwise-healthy provider for hours. Skip health recording
    // entirely; the caller's non-retryable classification surfaces the clear,
    // actionable message and stops the chain from collapsing.
    if (CODEX_MODEL_UNSUPPORTED_RE.test(errorMsg)) {
      // intentionally record nothing — provider stays healthy for a corrected model
    } else if (isQuotaHardStop) {
      // Size the cooldown from the provider's Retry-After (capped). A single-provider
      // setup still gets the hard-stop cooldown — there is no sibling to fall over to,
      // and futilely retrying a days-out quota block helps no one; isAvailable()
      // auto-recovers once the cooldown expires.
      health.recordQuotaHardStop(
        provider.name,
        // The structured error first; when it has been flattened to a string
        // on the way here, read the reset back out of the sentence it wrote.
        // Measured live 2026-09-04 17:48: OpenAI said "(resets in ~1h)" and
        // was benched for the 8h default, parking the campaign seven hours
        // longer than the provider had asked for.
        quotaHardStop?.retryAfterMs ?? parseResetDurationMs(errorMsg) ?? Number.NaN,
        errorMsg,
      );
    } else if ((reportsHttpStatus(error, errorMsg, [403]) && QUOTA_LIMIT_RE.test(errorMsg)) || isBillingRejection(errorMsg)) {
      // A spent credit balance arrives as a 400/402 rather than a 403, but it is
      // the same wall: it waits for a person or a billing cycle, not a minute.
      const method = isSingleProvider ? "recordQuotaExhaustedShort" : "recordQuotaExhausted";
      health[method](provider.name, errorMsg);
    } else if (FREE_TIER_LIMIT_RE.test(errorMsg)) {
      // A free-tier usage cap arrives as a 429, but it is a QUOTA, not
      // congestion: it does not clear in the five minutes an overload gets.
      // Measured live 2026-09-03: three OpenCode accounts held
      // FreeUsageLimitError, each 5-minute cooldown expired into a probe that
      // drew another 429, and the campaign sat in a 195-refusal loop for
      // hours. Treat it as the quota it says it is.
      health.recordFreeTierExhausted(provider.name, errorMsg);
    } else if (reportsHttpStatus(error, errorMsg, OVERLOAD_STATUSES) || isRateLimited) {
      const method = isSingleProvider ? "recordOverloadedShort" : "recordOverloaded";
      health[method](provider.name, errorMsg);
    } else if (MODEL_UNSUPPORTED_RE.test(errorMsg)) {
      // A model this gateway does not serve says nothing about the seat. Health
      // is keyed by seat, so one chat's model pick would otherwise walk the seat
      // down the ladder for every chat on its default model.
      this.warnModelMismatchOnce(provider, errorMsg);
    } else {
      health.recordFailure(provider.name, errorMsg);
    }
  }

  /**
   * Recording nothing for a model mismatch also leaves no trace of it: a seat
   * whose configured model was retired pays one fast refusal per call and
   * fails over, never looks unhealthy, and the single-point-of-failure warning
   * never fires. One warning per seat and model says so without walking the
   * seat down.
   */
  private warnModelMismatchOnce(provider: IAIProvider, errorMsg: string): void {
    const model = this.attemptMeta[this.providers.indexOf(provider)]?.model;
    const key = `${provider.name}\u0000${model ?? ""}`;
    if (warnedModelMismatches.has(key)) return;
    warnedModelMismatches.add(key);
    getLogger().warn("Provider rejected the model, not the key; its health is left as it was", {
      provider: provider.name,
      model,
      error: sanitizeSecrets(errorMsg).slice(0, 300),
      hint: "Every call to this seat with this model fails over. Pick a model the gateway serves.",
    });
  }

  /**
   * How long to wait for a recovery probe to answer.
   *
   * This was a flat 15s, and it is the ONLY way out of cooldown — a provider
   * that cannot answer the probe is skipped forever. So the number has to be one
   * the provider could actually meet.
   *
   * Measured 2026-08-23: OpenCode's queue returns first bytes anywhere from a
   * few seconds to over a minute, it declares a 300s first-response budget for exactly
   * that reason, and the probe timed out at 15s. Every provider went to
   * cooldown, the probe could never clear it, and the task died with "All
   * providers are in cooldown. Try again later." — a state it could not leave.
   *
   * A provider that has told us how long it needs is believed here too. Capping
   * it lower would just reintroduce the same bug at a different number: a probe
   * stricter than the call it gates says a provider is dead while it is merely
   * slow.
   */
  private probeBudgetFor(provider: IAIProvider): number {
    const declared = provider.capabilities?.firstResponseTimeoutMs;
    return typeof declared === "number" && Number.isFinite(declared) && declared > 0
      ? declared
      : DEFAULT_PROBE_TIMEOUT_MS;
  }

  /**
   * The first-response budget for one provider: its own declaration, or the
   * chain's.
   *
   * A declared value wins outright rather than being clamped to the chain's,
   * because the point of declaring one is to say the chain's is wrong for this
   * endpoint — in either direction. Nonsense (zero, negative, NaN) falls back to
   * the chain rather than disabling the protection.
   */
  private firstResponseBudgetFor(provider: IAIProvider): number {
    const declared = provider.capabilities?.firstResponseTimeoutMs;
    return typeof declared === "number" && Number.isFinite(declared) && declared > 0
      ? declared
      : this.attemptTimeoutMs;
  }

  private async runAttemptWithTimeout(
    provider: IAIProvider & Partial<IStreamingProvider>,
    attempt: (
      provider: IAIProvider & Partial<IStreamingProvider>,
      messages: ConversationMessage[],
      ctl: AttemptControl,
    ) => Promise<ProviderResponse>,
    messages: ConversationMessage[],
  ): Promise<ProviderResponse> {
    if (this.attemptTimeoutMs <= 0) {
      return attempt(provider, messages, { markActivity: () => {}, onBackoff: () => {} });
    }
    // Per provider, because only the provider knows which endpoint it is talking
    // to. A queued free tier is silent for reasons that are not a fault, and one
    // chain-wide number cannot be right for it and for an endpoint that answers
    // in two seconds at the same time. Only consulted when the chain has a
    // budget at all: a chain with timeouts disabled stays disabled.
    const budgetMs = this.firstResponseBudgetFor(provider);
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let settled = false;
    let disarmed = false;
    // Tracks whether the provider's own retry wrapper hit a 429 and waited on a
    // deliberate backoff. If so, a budget-exhaustion is reported as rate-limiting,
    // not as an unresponsive endpoint (the endpoint DID respond — with a 429).
    let rateLimited = false;
    const fire = (): void => {
      if (settled) return;
      controller.abort();
      // Honest classification: if the silence was actually a deliberate 429 backoff,
      // surface it as rate-limiting; otherwise it is a genuinely unresponsive endpoint.
      reject(rateLimited
        ? new RateLimitedError(
            `Provider "${provider.name}" rate-limited (HTTP 429) — retry backoff exceeded the ${budgetMs}ms first-response budget`,
          )
        : new FirstResponseTimeoutError(
            `Provider "${provider.name}" sent no response within ${budgetMs}ms (unresponsive endpoint or model)`,
          ));
    };
    // markActivity proves the endpoint is genuinely streaming → PERMANENTLY clear the
    // first-response timer so a long, healthy stream is never cut short (the
    // orchestrator's stall watchdog governs mid-stream from here). Used by streaming
    // attempts on their first chunk.
    const markActivity = (): void => {
      disarmed = true;
      if (timer) { clearTimeout(timer); timer = undefined; }
    };
    // A deliberate retry backoff is us waiting ON PURPOSE, not the endpoint being silent.
    // EXTEND the deadline by the backoff duration (rather than permanently disarm) so a
    // transient 429 retry can complete in-budget WHILE the unresponsive-endpoint
    // protection stays intact for any silence AFTER the backoff. A 429 also flags the
    // attempt so a budget overrun is reported as rate-limiting, not "unresponsive".
    const onBackoff = (info: { status: number; delayMs: number }): void => {
      if (settled || disarmed) return;
      if (info.status === 429) rateLimited = true;
      if (timer) clearTimeout(timer);
      const extend = Number.isFinite(info.delayMs) && info.delayMs > 0 ? info.delayMs : 0;
      timer = setTimeout(fire, budgetMs + extend);
    };
    let reject!: (reason: unknown) => void;
    try {
      return await new Promise<ProviderResponse>((res, rej) => {
        reject = rej;
        timer = setTimeout(fire, budgetMs);
        attempt(provider, messages, { markActivity, onBackoff, timeoutSignal: controller.signal })
          .then((r) => { settled = true; res(r); })
          .catch((e: unknown) => { settled = true; rej(e instanceof Error ? e : new Error(String(e))); });
      });
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  /**
   * One attempt, and a second one if the provider went silent and there is
   * nowhere else to go.
   *
   * Falling over is the right answer to a stall when something can be fallen
   * over to. When the chain is one provider deep it is not an answer at all: the
   * call simply dies, and "All providers failed" describes a chain of one that
   * blinked. Measured 2026-08-23: the only live provider stayed silent past its
   * 300s budget once, and direct requests to the same endpoint before and after
   * returned first bytes within seconds. The condition was a
   * queue spike that had already passed by the time the task was told it was
   * fatal.
   *
   * Deliberately narrow. Only a silence — a 429, a quota stop, an auth failure
   * and an aborted call all mean something the endpoint actually told us, and
   * asking again would either be rude or pointless. And only once: a provider
   * silent through two full budgets is not blinking.
   */
  private async attemptSurvivingOneStall(
    provider: IAIProvider & Partial<IStreamingProvider>,
    attempt: (
      provider: IAIProvider & Partial<IStreamingProvider>,
      messages: ConversationMessage[],
      ctl: AttemptControl,
    ) => Promise<ProviderResponse>,
    messages: ConversationMessage[],
    later: readonly IAIProvider[],
    label: string,
    externalSignal?: AbortSignal,
  ): Promise<ProviderResponse> {
    try {
      return await this.runAttemptWithTimeout(provider, attempt, messages);
    } catch (error) {
      if (!(error instanceof FirstResponseTimeoutError) || externalSignal?.aborted) {
        throw error;
      }
      const health = ProviderHealthRegistry.getInstance();
      const somewhereToFallTo = later.some((p) => health.isAvailable(p.name));
      if (somewhereToFallTo) {
        throw error;
      }

      getLogger().warn(`The only live provider went silent; asking once more (${label})`, {
        provider: provider.name,
      });
      await sleep(FIRST_RESPONSE_STALL_RETRY_DELAY_MS, externalSignal);
      return this.runAttemptWithTimeout(provider, attempt, messages);
    }
  }

  /**
   * Try each provider in order, falling back on transient errors.
   * Non-retryable errors (400, auth) are re-thrown immediately.
   */
  private async tryWithFallback(
    label: string,
    attempt: (
      provider: IAIProvider & Partial<IStreamingProvider>,
      messages: ConversationMessage[],
      ctl: AttemptControl,
    ) => Promise<ProviderResponse>,
    messages: ConversationMessage[],
    externalSignal?: AbortSignal,
    callerSignal?: AbortSignal,
  ): Promise<ProviderResponse> {
    const logger = getLogger();
    const health = ProviderHealthRegistry.getInstance();
    let lastError: Error | null = null;
    // Tokens consumed by attempts that did not become the answer — an empty
    // response that fell over, a retry that failed. They ride on the
    // response that finally answers, or on the error when nothing does
    // (Codex 2026-09-17 #5).
    const lost = new LostUsage(
      // The registry key the cost model prices (servedBy's rule), not the display label.
      (idx) => ({ provider: this.attemptMeta[idx]?.provider ?? this.providers[idx]!.name, model: this.attemptMeta[idx]?.model || undefined }),
    );
    const addLost = (idx: number, usage: TokenUsage): void => lost.add(idx, usage);
    const withLost = (r: ProviderResponse): ProviderResponse => lost.onResponse(r);
    const attachLost = <E>(err: E): E => lost.onError(err);
    let attempted = 0;
    // What was measured when nothing was attempted (audited 2026-09-02): a provider
    // skipped by a FAILED recovery probe or by a probe another call already had in
    // flight used to be reported as "in cooldown" — the measured 401s were dropped
    // and the caller was told to wait out a cooldown that was not the cause.
    let probeFailed = 0;

    // Transient all-cooled guard: when EVERY provider is currently on cooldown but the
    // soonest is about to recover (within the bounded recovery window), wait once rather
    // than failing the whole task on a brief cooldown overlap. suggestRecoveryWaitMs()
    // returns null the moment any provider is usable (→ no wait, use it) or when the
    // soonest recovery is beyond the window (genuinely-down/quota-blocked → fall through
    // to the loop, which surfaces the accurate "all in cooldown" terminal error). After
    // the sleep the recovered provider becomes isAvailable and the loop probes it.
    if (!externalSignal?.aborted) {
      // Scope the decision to THIS chain's providers — a chain holding a subset of the
      // globally-tracked providers must not wait for (or be blocked by) one it cannot use.
      const waitMs = health.suggestRecoveryWaitMs(Date.now(), this.providers.map((p) => p.name));
      if (waitMs !== null && waitMs > 0) {
        logger.info(`All providers transiently cooled; waiting ${waitMs}ms for soonest recovery before aborting (${label})`, {
          waitMs,
          totalProviders: this.providers.length,
        });
        // RECOVERY_WAIT_SLACK_MS: setTimeout runs on the MONOTONIC clock while cooldownUntil is
        // compared against wall-clock Date.now(); ms-scale timer truncation / clock slew can make
        // the sleep resolve a hair BEFORE the wall-clock expiry, so the loop below would still see
        // the provider cooled and abort with attempted=0 (caught as a real CI flake). The slack is
        // noise-scale against a wait bounded at PROVIDER_HEALTH_RECOVERY_WAIT_MS (default 60s).
        await sleep(waitMs + RECOVERY_WAIT_SLACK_MS, externalSignal);
      }
    }

    const order = this.attemptOrder(messages, label);
    for (let pos = 0; pos < order.length; pos++) {
      const i = order[pos]!;
      const provider = this.providers[i]!;
      // The members still to ask, in the order they will be asked.
      const later = order.slice(pos + 1).map((j) => this.providers[j]!);

      // The caller's own signal is dead — the orchestrator's stall watchdog
      // aborts the signal it composes over the external one and leaves the
      // external one live. Every member handed it would fail before a request
      // left the machine and be charged a failure it never made, ending in a
      // false "All providers failed". The member that was running keeps the
      // failure it earned. An external cancel keeps its own path below.
      if (callerSignal?.aborted && !externalSignal?.aborted) {
        throw attachLost(lastError ?? abortReasonOf(callerSignal));
      }

      // Skip providers that are currently unhealthy (cooldown not expired)
      if (!health.isAvailable(provider.name)) {
        logger.debug(`Skipping unhealthy provider (${label})`, {
          provider: provider.name,
          status: health.getStatus(provider.name),
        });
        continue;
      }

      // Lightweight probe for providers that just exited cooldown but haven't proven healthy yet.
      // The probing guard prevents thundering-herd concurrent probes to the same provider.
      if (health.isRecovering(provider.name) && !this.probing.has(provider.name)) {
        // The probe is shared with every call that arrives while it runs, so it
        // records its own verdict and keeps its own budget. Cancelling THIS call
        // stops it waiting, as it does a waiter; aborting the probe itself would
        // hand the waiters a failure the provider never made.
        const probe = (async () => {
          try {
            await billedChat(provider, { purpose: "provider-health-probe", ownerless: "daemon" }, "Reply with OK",
              [{ role: "user", content: "health check" }] as ConversationMessage[],
              [], // no tools
              { signal: AbortSignal.timeout(this.probeBudgetFor(provider)) },
            );
          } catch (probeErr) {
            const probeMsg = probeErr instanceof Error ? probeErr.message : String(probeErr);
            // audited 2026-09-02: this used to be the generic recordFailure() for every
            // probe error, which replaced an expired 8h quota/credential bench with a
            // 30s → ≤10min ladder and re-probed the dead provider every expiry. A probe
            // failure earns the same cooldown class a real attempt would.
            if (isCredentialRejection(probeErr)) {
              health.recordCredentialRejected(provider.name, probeMsg, health.liveSuccessor(this.providers.map((p) => p.name), provider.name));
            } else {
              this.recordClassifiedFailure(health, provider, probeErr, probeMsg);
            }
            logger.warn("Provider health probe failed, skipping", { provider: provider.name, error: sanitizeSecrets(probeMsg) });
            throw forgetBilledUsage(probeErr); // billedChat billed it; the chain may rethrow it as lastError
          }
          health.recordSuccess(provider.name, "probe");
          logger.info("Provider health probe succeeded (probe-only recovery)", { provider: provider.name });
        })();
        this.probing.set(provider.name, probe);
        const clearProbe = (): void => {
          if (this.probing.get(provider.name) === probe) this.probing.delete(provider.name);
        };
        probe.then(clearProbe, clearProbe);
        try {
          await (externalSignal ? Promise.race([probe, abortedPromise(externalSignal)]) : probe);
        } catch (probeErr) {
          if (externalSignal?.aborted) {
            throw new Error(`Aborted during the recovery probe of "${provider.name}" (${label})`);
          }
          probeFailed++;
          lastError = probeErr instanceof Error ? probeErr : new Error(String(probeErr));
          continue;
        }
      } else if (health.isRecovering(provider.name) && this.probing.has(provider.name)) {
        // Another concurrent call is already probing this provider: wait for
        // its verdict rather than failing on the spot (see `probing`).
        logger.info("Waiting for the recovery probe already in flight", { provider: provider.name });
        let probeOk = false;
        try {
          await Promise.race([
            this.probing.get(provider.name),
            externalSignal ? abortedPromise(externalSignal) : new Promise<never>(() => undefined),
          ]);
          probeOk = true;
        } catch {
          // The probe's own failure is in the registry; an external abort surfaces below.
        }
        if (externalSignal?.aborted) {
          throw new Error(`Aborted while waiting for the recovery probe of "${provider.name}" (${label})`);
        }
        if (!probeOk) {
          probeFailed++;
          lastError = new Error(`${provider.name}: the recovery probe run by another call did not clear it`);
          continue;
        }
        // The probe answered while we waited: the prober is sending real
        // traffic on that verdict, and so do we.
      }

      attempted++;
      const callStartedAt = Date.now();
      try {
        // Apply thinking suppression based on reasoning timeout history (singleton state).
        if (health.isThinkingDisabled(provider.name) && "disableThinking" in provider) {
          (provider as { disableThinking: boolean }).disableThinking = true;
        }

        const safeMessages = this.stripImages(messages, provider);
        const imagesRemoved = provider.capabilities.vision ? 0 : countImages(messages);
        if (imagesRemoved > 0) {
          logger.warn(`Image removed: the member answering cannot see it and runs without it (${label})`, {
            provider: provider.name,
            model: this.attemptMeta[i]?.model || undefined,
            imagesRemoved,
          });
        }
        let response = await this.attemptSurvivingOneStall(
          provider, attempt, safeMessages, later, label, externalSignal,
        );
        // A resolved-but-empty response (no text AND no tool calls) is NOT a
        // success: a silently-empty provider must not short-circuit the chain and
        // heal its own health while the loop's circuit breaker simultaneously
        // counts it as a failure (audit #1/#2). Treat it as a retryable failure so
        // the next healthy provider is tried. Detection is by content only — the
        // token count is deliberately ignored (a dropped usage frame must not be
        // mistaken for an empty answer; audit #18).
        if (holdsNoAnswer(response)) {
          // Falling through is the better answer when there is somewhere to fall
          // to. When there is not, "retryable" has to mean something: measured
          // 2026-08-22, a run died on a burst of empty answers within seconds from
          // the only live provider, and a direct probe minutes later got a
          // normal reply. The condition was transient and had already passed.
          const somewhereToFallTo = later.some((p) => health.isAvailable(p.name));
          if (somewhereToFallTo) {
            if (response.usage) addLost(i, response.usage);
            throw new Error(`Provider "${provider.name}" returned an empty response (no text or tool calls)`);
          }

          logger.warn(`Empty response from the only live provider; asking once more (${label})`, {
            provider: provider.name,
          });
          await sleep(EMPTY_RESPONSE_RETRY_DELAY_MS, externalSignal);
          // The empty attempt's tokens are still spend (audit 03.4 / D22) —
          // counted BEFORE the retry, so a retry that throws does not lose
          // them (Codex 2026-09-17 #1 on 6b0d8d6f).
          const discarded = response.usage;
          if (discarded) addLost(i, discarded);
          response = await this.runAttemptWithTimeout(provider, attempt, safeMessages);
          if (holdsNoAnswer(response)) {
            // Twice running is not a blip; a provider with nothing to say twice
            // really has nothing to say.
            if (response.usage) addLost(i, response.usage);
            throw new Error(`Provider "${provider.name}" returned an empty response (no text or tool calls)`);
          }
        }
        health.recordSuccess(provider.name);
        const okMeta = this.attemptMeta[i];
        if (okMeta) this.onModelResponsive?.(okMeta.provider, okMeta.model);
        // The cost of a turn, measured: in a live campaign most of a sprint's
        // elapsed time was model waits after cheap tool calls — the model and not
        // the engine — and nothing recorded how long any model call took.
        logger.info("Provider call", {
          label,
          provider: provider.name,
          model: okMeta?.model,
          ms: Date.now() - callStartedAt,
          ...usageFields(response.usage),
          stopReason: response.stopReason,
          toolCalls: response.toolCalls?.length ?? 0,
        });

        // Require 3 consecutive successes before re-enabling thinking to
        // prevent timeout→success→re-enable→timeout cycles.
        if (health.isThinkingDisabled(provider.name)) {
          if (health.recordThinkingSuccess(provider.name)) {
            health.enableThinking(provider.name);
            if ("disableThinking" in provider) {
              (provider as { disableThinking: boolean }).disableThinking = false;
            }
            logger.info("Re-enabled thinking after 3 consecutive successes", {
              provider: provider.name,
            });
          }
        }

        if (attempted > 1) {
          logger.info("Fallback provider succeeded", {
            provider: provider.name,
            attempt: attempted,
          });
        }
        // audited 2026-09-02: the chain knew who answered (it just recorded that
        // member's health) but returned a response naming nobody, so every
        // consumer keyed outcomes and cost on the router's assigned name. A
        // nested chain's own stamp wins — it names the real member, not the
        // inner chain.
        if (response.servedBy) return withLost(response);
        return withLost({
          ...response,
          servedBy: { provider: okMeta?.provider ?? provider.name, model: okMeta?.model || undefined },
        });
      } catch (error) {
        // Unwrap the internal mid-stream marker FIRST so every downstream branch
        // (messages, health/cooldowns, taxonomy) keys on the REAL provider error.
        const midStream = error instanceof MidStreamFailureError ? error : null;
        if (midStream) error = midStream.underlying;
        const errorMsg = error instanceof Error ? error.message : String(error);
        lastError = error instanceof Error ? error : new Error(String(error));
        // Every attempt leaves a line, not only the successful one: measured in
        // a live run, a first call took more than four minutes and no line said
        // where the time went.
        logger.info("Provider call failed", {
          label,
          provider: provider.name,
          model: this.attemptMeta[i]?.model,
          ms: Date.now() - callStartedAt,
          error: errorMsg.slice(0, 1200),
          midStream: midStream !== null,
        });

        // Control-plane cancellation: the EXTERNAL (un-composed) signal aborted this
        // call — a benign cancel (user cancel / task wind-down), NOT a provider outage.
        // Do NOT poison provider health and do NOT fall over to the next provider (it
        // would fail identically on the same aborted signal → a false "All providers
        // failed"). Propagate the cancel so the caller's cancellation path engages.
        // A watchdog stall (externalSignal NOT aborted) falls through to the normal
        // failure handling below, so stall recovery is unchanged and the decision keys
        // on the signal, never the error-message text (audit #6).
        if (externalSignal?.aborted) {
          throw attachLost(lastError);
        }

        // A first-response timeout (provider stayed silent) is a strong "this model
        // is unresponsive" signal — notify so the manager can auto-demote it from the
        // global default after a couple of strikes. A RATE-LIMITED failure is NOT an
        // unresponsive signal (the endpoint answered — with a 429), so it must NOT
        // trigger auto-demote. Both still fall through to the normal failure handling
        // below (retryable → fail over).
        if (error instanceof FirstResponseTimeoutError) {
          const meta = this.attemptMeta[i];
          if (meta) this.onModelUnresponsive?.(meta.provider, meta.model);
        }

        // HARD QUOTA STOP: a 429 whose Retry-After exceeds our entire retry budget — the
        // provider cannot recover within our window (e.g. a weekly usage-limit reset days
        // out). fetch-with-retry already failed FAST (non-retryable QuotaExhaustedError),
        // so we did NOT burn the retry budget. Put THIS provider into a long cooldown
        // sized ≈ the Retry-After (capped) so it is skipped for the rest of the session,
        // then fall through to the normal failover so the NEXT provider is tried
        // IMMEDIATELY. This is distinct from a transient 429 (medium overload cooldown
        // below): a quota stop will not heal in minutes, so a medium cooldown would just
        // re-pick the dead provider next call.
        const isQuotaHardStop = error instanceof QuotaExhaustedError || QUOTA_HARD_STOP_RE.test(errorMsg);
        const isSingleProvider = this.providers.length === 1;
        // A refused key is benched before the redundancy check below reads the
        // chain: classified generically first, it counted twice and never warned.
        if (isCredentialRejection(error)) health.recordCredentialRejected(provider.name, errorMsg, health.liveSuccessor(this.providers.map((p) => p.name), provider.name));
        else this.recordClassifiedFailure(health, provider, error, errorMsg);

        // Reset thinking success counter on any failure
        health.resetThinkingSuccessCounter(provider.name);

        // SPOF guard: warn (once per collapse) when this failure leaves the chain
        // with at most one working provider, so a dead fallback (expired key,
        // unsupported model) is surfaced instead of silently leaving a single point
        // of failure — health membership != real availability (audit #19).
        if (this.providers.length > 1) {
          const availableCount = this.providers.filter((p) => health.isAvailable(p.name)).length;
          if (availableCount <= 1 && !this.spofWarned) {
            this.spofWarned = true;
            const live = this.providers.find((p) => health.isAvailable(p.name));
            logger.warn("Provider chain collapsed to a single working provider — no real fallback remains", {
              configured: this.providers.length,
              available: availableCount,
              liveProvider: live?.name ?? "none",
              hint: "A configured fallback is failing health (e.g. expired key or unsupported model). Fix it via PROVIDER_CHAIN / credentials so the chain keeps redundancy.",
            });
          } else if (availableCount > 1 && this.spofWarned) {
            this.spofWarned = false; // chain recovered redundancy
          }
        }

        // Detect reasoning model timeout pattern: the provider's CDN/proxy
        // may abort long-running reasoning requests before the model responds.
        // Guard: only warn if the error looks like an external abort, not a
        // deliberate cancellation from the Brain's own control plane (task cancel,
        // stall-abort, user abort).
        const isReasoningTimeout = ABORT_RE.test(errorMsg)
          && provider.capabilities.thinkingSupported
          && !CANCEL_RE.test(errorMsg)
          && !TASK_INTERRUPTED_RE.test(errorMsg);

        if (isReasoningTimeout) {
          logger.warn(`Possible reasoning model timeout (${label})`, {
            provider: provider.name,
            hint: "Reasoning models may need more time than the API proxy allows. Consider adding a faster fallback provider or reducing prompt complexity.",
          });

          // In single-provider mode, disable thinking for future calls so the
          // provider can respond without hitting the CDN/proxy timeout again.
          // State stored in singleton so it survives provider re-creation.
          if (isSingleProvider && !health.isThinkingDisabled(provider.name)) {
            health.disableThinking(provider.name);
            logger.warn("Auto-disabled thinking for single provider after reasoning timeout", {
              provider: provider.name,
            });
          }
        }

        // A streaming attempt that already delivered output must not fail over: the
        // consumer holds half a response, and a second provider's full text appended
        // to it is corruption. The provider's health/cooldown handling above already
        // ran on the unwrapped error; rethrow the ORIGINAL error so classification and
        // the run-level retry keep their usual taxonomy.
        if (midStream) {
          logger.error(`Mid-stream failure after partial output (${label}), not trying fallbacks`, {
            provider: provider.name,
            error: sanitizeSecrets(errorMsg),
          });
          throw lastError;
        }

        // Before the non-retryable check, which used to sweep it in: benched
        // above, it is an ordinary failure and the loop moves on to a sibling.
        if (isCredentialRejection(error)) {
          logger.error(`Provider credential rejected; benched for this session (${label})`, {
            provider: provider.name,
            error: sanitizeSecrets(errorMsg),
          });
          continue;
        }

        if (isNonRetryableRequestError(error)) {
          logger.error(`Non-retryable provider error (${label}), not trying fallbacks`, {
            provider: provider.name,
            error: sanitizeSecrets(errorMsg),
          });
          throw attachLost(error);
        }

        const remaining = later.filter((p) => health.isAvailable(p.name));

        // Same dead signal as the check at the top of the loop. Stopping here
        // keeps the logs below from announcing a sibling that will not be asked.
        if (callerSignal?.aborted && remaining.length > 0) throw attachLost(lastError);

        // A hard quota stop is surfaced with a DISTINCT, accurate reason (not "rate-limited"
        // and not "unresponsive"): the provider's usage quota is exhausted and it has been
        // cooled down — we either fail over to the next provider, or terminate with the
        // quota reason when none remain.
        if (isQuotaHardStop) {
          if (remaining.length === 0) {
            logger.error(`Provider usage quota exhausted, no available provider (${label})`, {
              provider: provider.name,
              error: sanitizeSecrets(errorMsg),
              totalProviders: this.providers.length,
            });
            throw new Error(
              `Provider "${provider.name}": ${sanitizeSecrets(errorMsg)} — no available provider`,
              { cause: error instanceof Error ? error : undefined },
            );
          }
          logger.warn(`Provider usage quota exhausted, failing over (${label})`, {
            failedProvider: provider.name,
            nextProvider: remaining[0]!.name,
            error: sanitizeSecrets(errorMsg),
          });
          continue;
        }

        if (remaining.length === 0) {
          if (isReasoningTimeout && isSingleProvider) {
            const thinkingDisabled = health.isThinkingDisabled(provider.name);
            const hint = "Reasoning models (e.g. MiniMax) may exceed the API proxy timeout during extended thinking. "
              + (thinkingDisabled
                ? "Thinking has been auto-disabled for future retries. "
                : "")
              + "To fix: (1) configure a fallback provider via PROVIDER_CHAIN (e.g. PROVIDER_CHAIN=minimax,openai), or "
              + "(2) increase the provider's timeout/proxy limit.";
            logger.error(`Reasoning model timeout with no fallback (${label})`, {
              provider: provider.name,
              error: sanitizeSecrets(errorMsg),
              hint,
              thinkingDisabled,
            });
            throw new Error(
              `Provider "${provider.name}" timed out during reasoning with no fallback available. ${hint} `
              + `Original error: ${sanitizeSecrets(errorMsg)}`,
              { cause: error instanceof Error ? error : undefined },
            );
          }

          logger.error(`All providers failed (${label})`, {
            provider: provider.name,
            error: sanitizeSecrets(errorMsg),
            totalProviders: this.providers.length,
          });
          throw attachLost(new Error(`All providers failed. Last error: ${sanitizeSecrets(errorMsg)}`, { cause: error instanceof Error ? error : undefined }));
        }

        logger.warn(`Provider failed (${label}), trying next healthy provider`, {
          failedProvider: provider.name,
          nextProvider: remaining[0]!.name,
          error: errorMsg,
        });
      }
    }

    // The terminal reason names what this call actually measured. "In cooldown" is
    // claimed only when every provider was skipped by an ACTIVE cooldown; a failed
    // probe carries its error, and an in-flight probe says nothing was measured.
    let detail: string;
    if (attempted > 0) {
      detail = `Last error: ${sanitizeSecrets(lastError?.message ?? "")}`;
    } else if (probeFailed > 0) {
      // A call that finds a probe in flight waits for its verdict, so every
      // probed provider lands here as failed or goes on to real traffic.
      const cooled = this.providers.length - probeFailed;
      detail = `${probeFailed} provider(s) failed the recovery probe`
        + (cooled > 0 ? `, ${cooled} still in cooldown` : "")
        + `. Last probe error: ${sanitizeSecrets(lastError?.message ?? "")}`;
    } else {
      // "Try again later" is not a measurement. Every layer above logs this
      // sentence and the campaign writes it into a block a person reads, so a
      // two-hour quota wall and a thirty-second blink were indistinguishable
      // without opening the health file by hand (measured 2026-10-14). The
      // registry already holds each member's cause and expiry; say them. The
      // leading sentence is kept verbatim — callers match on it.
      detail = `All providers are in cooldown. ${describeCoolingChain(
        this.providers,
        (name) => health.getEntry(name),
        Date.now(),
      )}`;
    }
    throw attachLost(new Error(`All providers failed or unavailable. ${detail}`, { cause: lastError ?? undefined }));
  }
}

/**
 * Who is cooling, why, and when the chain has capacity again.
 *
 * Reads the health registry rather than guessing: `cooldownUntil` is when the
 * member is eligible again and `lastError` is what put it there. A member with
 * no recorded cooldown is named as such — the chain skipped it for a reason
 * this function cannot see, and claiming a wait it did not measure is the
 * defect this message exists to fix.
 */
export function describeCoolingChain(
  providers: ReadonlyArray<{ readonly name: string }>,
  entryOf: (name: string) => { readonly cooldownUntil?: number; readonly lastError?: string } | undefined,
  now: number,
): string {
  const parts: string[] = [];
  let soonest = Number.POSITIVE_INFINITY;
  for (const provider of providers) {
    const entry = entryOf(provider.name);
    const leftMs = (entry?.cooldownUntil ?? 0) - now;
    if (leftMs > 0 && leftMs < soonest) soonest = leftMs;
    const cause = sanitizeSecrets((entry?.lastError ?? "").trim()).replace(/\s+/gu, " ").slice(0, 120);
    const wait = leftMs > 0 ? `${formatWaitMs(leftMs)} left` : "no cooldown recorded";
    parts.push(`${provider.name}: ${wait}${cause === "" ? "" : ` (${cause})`}`);
  }
  if (parts.length === 0) return "The chain has no members.";
  const head = Number.isFinite(soonest) ? `Soonest capacity in ${formatWaitMs(soonest)}. ` : "";
  return `${head}${parts.join("; ")}`;
}

/** A wait a person can act on: seconds under a minute, then minutes, then hours. */
function formatWaitMs(ms: number): string {
  if (ms < 60_000) return `${Math.max(1, Math.round(ms / 1000))}s`;
  const minutes = Math.round(ms / 60_000);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${minutes % 60}m`;
}

/**
 * The attempt's backoff handler, then the caller's own when it passed one: the
 * chain listening for a 429 wait must not silence a caller that listens too.
 */
function withCallerBackoff(
  own: (info: BackoffInfo) => void,
  caller: ((info: BackoffInfo) => void) | undefined,
): (info: BackoffInfo) => void {
  return caller ? (info) => { own(info); caller(info); } : own;
}

/** What an aborted signal was aborted with, as an Error (the fetch layer's rule). */
function abortReasonOf(signal: AbortSignal): Error {
  const reason: unknown = signal.reason;
  return reason instanceof Error ? reason : new DOMException("This operation was aborted", "AbortError");
}

/** Rejects when the signal aborts; never resolves otherwise. */
function abortedPromise(signal: AbortSignal): Promise<never> {
  return new Promise<never>((_, reject) => {
    if (signal.aborted) { reject(new Error("aborted")); return; }
    signal.addEventListener("abort", () => reject(new Error("aborted")), { once: true });
  });
}
