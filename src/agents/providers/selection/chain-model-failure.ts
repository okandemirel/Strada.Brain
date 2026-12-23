/**
 * What a failed attempt of a fallback chain means: whether the next member is
 * asked, and which cooldown the seat earned. A leaf beside fallback-chain.ts.
 */
import type { ProviderHealthRegistry } from "../provider-health.js";
import { providerRecordKey } from "../provider-identity.js";
import type { ModelRoster } from "./model-roster.js";
import { QUOTA_LIMIT_RE } from "../../orchestrator-runtime-utils.js";
import { QuotaExhaustedError, QUOTA_EXHAUSTED_PHRASE, parseResetDurationMs } from "../../../common/fetch-with-retry.js";
import { CODEX_MODEL_UNSUPPORTED_RE } from "../codex-model-rejection.js";
import { MODEL_UNSUPPORTED_RE, httpStatusOf, reportsHttpStatus } from "../provider-error-status.js";
import { getLoggerSafe } from "../../../utils/logger.js";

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
/** Server overload statuses (HTTP 529, 503) — trigger extended cooldown */
const OVERLOAD_STATUSES = [503, 529] as const;
/**
 * The "rate-limited" phrasing fetch-with-retry.ts emits. With a 429 status it
 * classifies a failure as rate-limited, NOT as an "unresponsive endpoint". The
 * status is read by reportsHttpStatus: a bare 429 anywhere in a 400 body is
 * not one.
 */
const RATE_LIMIT_RE = /rate.?limit/i;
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
export const QUOTA_HARD_STOP_RE = new RegExp(QUOTA_EXHAUSTED_PHRASE, "i");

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

export function isNonRetryableRequestError(error: unknown): boolean {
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
export function isCredentialRejection(error: unknown): boolean {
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

/** A provider saying the FREE tier's own cap is spent — a quota, not congestion. */
const FREE_TIER_LIMIT_RE = /FreeUsageLimit|free[- ]?tier[^.]{0,20}(limit|quota)|free usage limit/i;

/**
 * Thrown by the per-attempt first-response timeout. Distinct type so the catch
 * path can both treat it as a retryable failure (fail over) AND notify
 * onModelUnresponsive, which lets the manager auto-demote a model that keeps
 * failing to respond.
 */
export class FirstResponseTimeoutError extends Error {}

/**
 * Thrown when an attempt fails specifically because the provider rate-limited us
 * (HTTP 429) — either the provider's retry wrapper exhausted its 429 retries, or a
 * 429 backoff was still in flight when the budget elapsed. Distinct type so the
 * catch path reports it honestly as rate-limiting instead of "unresponsive endpoint",
 * and so it is NOT counted as an unresponsive-streak auto-demote signal (a
 * rate-limited model is alive, just throttled).
 */
export class RateLimitedError extends Error {}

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
export function recordClassifiedFailure(
  health: ProviderHealthRegistry,
  seatName: string,
  error: unknown,
  errorMsg: string,
  /** The chain holds one seat: shorter cooldowns, since there is no fallback. */
  isSingleProvider: boolean,
  /** The model is not served: nothing is recorded against the seat, only said. */
  onModelMismatch: () => void,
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
      seatName,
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
    health[method](seatName, errorMsg);
  } else if (FREE_TIER_LIMIT_RE.test(errorMsg)) {
    // A free-tier usage cap arrives as a 429, but it is a QUOTA, not
    // congestion: it does not clear in the five minutes an overload gets.
    // Measured live 2026-09-03: three OpenCode accounts held
    // FreeUsageLimitError, each 5-minute cooldown expired into a probe that
    // drew another 429, and the campaign sat in a 195-refusal loop for
    // hours. Treat it as the quota it says it is.
    health.recordFreeTierExhausted(seatName, errorMsg);
  } else if (reportsHttpStatus(error, errorMsg, OVERLOAD_STATUSES) || isRateLimited) {
    const method = isSingleProvider ? "recordOverloadedShort" : "recordOverloaded";
    health[method](seatName, errorMsg);
  } else if (MODEL_UNSUPPORTED_RE.test(errorMsg)) {
    // A model this gateway does not serve says nothing about the seat. Health
    // is keyed by seat, so one chat's model pick would otherwise walk the seat
    // down the ladder for every chat on its default model.
    onModelMismatch();
    // The account may have stopped serving it: with the list read again, the
    // next choice leaves it (design section 6).
    benches?.stale(providerRecordKey(seatName));
  } else {
    health.recordFailure(seatName, errorMsg);
  }
}

// ─── A newcomer member (design section 6) ───────────────────────────────────

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
/** How often a refused configured model may have its seat's list read again. */
const STALE_EVERY_MS = 10 * MINUTE_MS;
/** For a rate or quota refusal that did not say how long to wait. */
const REFUSED_BENCH_MS = 45 * MINUTE_MS;

/** What a newcomer's failure costs that (seat, model). The seat is charged nothing. */
export type NewcomerFailure =
  | { readonly kind: "bench"; readonly ms: number; readonly reason: string; readonly refreshList?: boolean }
  | { readonly kind: "strike"; readonly reason: string };

export function newcomerFailure(error: unknown): NewcomerFailure {
  const msg = error instanceof Error ? error.message : String(error);
  if (MODEL_UNSUPPORTED_RE.test(msg) || CODEX_MODEL_UNSUPPORTED_RE.test(msg)) {
    return { kind: "bench", ms: 7 * 24 * HOUR_MS, reason: "not served", refreshList: true };
  }
  const status = httpStatusOf(error, msg);
  const hardStop = error instanceof QuotaExhaustedError ? error : undefined;
  if (
    hardStop || QUOTA_HARD_STOP_RE.test(msg) || error instanceof RateLimitedError || status === 429
    || RATE_LIMIT_RE.test(msg) || FREE_TIER_LIMIT_RE.test(msg) || (status === 403 && QUOTA_LIMIT_RE.test(msg))
  ) {
    const stated = hardStop?.retryAfterMs ?? parseResetDurationMs(msg);
    return { kind: "bench", ms: stated ?? REFUSED_BENCH_MS, reason: "rate or quota refusal" };
  }
  // A request field the provider could correct was retried inside the provider;
  // a 400 that reaches the chain was not.
  if (status === 400 || status === 401 || status === 403 || isBillingRejection(msg) || isCredentialRejection(error)) {
    return { kind: "bench", ms: 24 * HOUR_MS, reason: `refused${status === undefined ? "" : ` (${status})`}` };
  }
  return { kind: "strike", reason: error instanceof FirstResponseTimeoutError ? "no response" : "failed or answered nothing" };
}

/** The roster's side of a chain: what is benched, and what a newcomer's call earned. */
export interface ModelBenches {
  benched(seat: string, model: string): boolean;
  failed(seat: string, model: string, failure: NewcomerFailure): void;
  answered(seat: string, model: string): void;
  /** Read the seat's model list again. */
  stale(seat: string): void;
}

/** The benches as the roster keeps them; `listIsStale` reads a seat's list again. */
export function rosterBenches(
  roster: Pick<ModelRoster, "benchedUntil" | "bench" | "strike" | "clearStrikes">,
  now: () => number,
  listIsStale: (seat: string) => void,
): ModelBenches {
  // A configured model is not benched: without this every refused call would read the list.
  const read = new Map<string, number>();
  return {
    benched: (seat, model) => roster.benchedUntil(seat, model, now()) !== undefined,
    answered: (seat, model) => roster.clearStrikes(seat, model),
    stale: (seat) => {
      if (now() - (read.get(seat) ?? -Infinity) < STALE_EVERY_MS) return;
      read.set(seat, now());
      listIsStale(seat);
    },
    failed: (seat, model, failure) => {
      const until = failure.kind === "bench"
        ? roster.bench(seat, model, failure.ms, failure.reason, now())
        : roster.strike(seat, model, failure.reason, now());
      if (until !== undefined) {
        getLoggerSafe().info("Model benched", { seat, model, why: failure.reason, until: new Date(until).toISOString() });
      }
      if (failure.kind === "bench" && failure.refreshList) listIsStale(seat);
    },
  };
}

let benches: ModelBenches | undefined;

/** The returned function removes the benches unless others have replaced them. */
export function installModelBenches(next: ModelBenches): () => void {
  benches = next;
  return () => {
    if (benches === next) benches = undefined;
  };
}

/** A call never fails because the roster could not be read or written. */
function withBenches<T>(use: (benches: ModelBenches) => T): T | undefined {
  if (!benches) return undefined;
  try {
    return use(benches);
  } catch (error) {
    getLoggerSafe().warn("Model roster unavailable", { error: error instanceof Error ? error.message : String(error) });
    return undefined;
  }
}

export const isModelBenched = (seat: string, model: string): boolean =>
  withBenches((roster) => roster.benched(seat, model)) ?? false;
export const noteNewcomerFailure = (seat: string, model: string, error: unknown): void => {
  withBenches((roster) => roster.failed(seat, model, newcomerFailure(error)));
};
export const noteNewcomerAnswer = (seat: string, model: string): void => {
  withBenches((roster) => roster.answered(seat, model));
};
