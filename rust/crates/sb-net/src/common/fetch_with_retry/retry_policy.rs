//! The retry loop: status and transport budgets, `Retry-After`, the hard quota stop.

use std::rc::Rc;

use sb_contracts::common::fetch_with_retry::{BackoffInfo, RateLimitDiagnostics};
use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, parse_float, round};
use sb_js::{JsError, JsString, Regex};
use sb_log::{Logger, Meta, MetaValue, get_logger, sanitize_secrets};
use sb_rt::{AbortSignal, Task, date_now, set_timeout, start};

use super::body_guard::{Permit, attach_release_on_body_close};
use super::limiter::{pace_provider_start, provider_semaphore};
use super::quota::{
    QUOTA_EXHAUSTED_PHRASE, body_reset_ms, extract_quota_reason, format_reset_duration,
};
use super::util::describe_thrown;
use crate::net::{Fetch, Headers, QuotaExhaustedError, RequestInit, Response, Thrown};

/// `isRetryableStatus`.
pub type IsRetryableStatus = Rc<dyn Fn(f64, &Headers) -> bool>;

#[derive(Clone, Default)]
pub struct FetchWithRetryOptions {
    /// Status retries (default 3).
    pub max_retries: Option<f64>,
    /// Retries for a transport failure (default 10).
    pub network_max_retries: Option<f64>,
    /// Ceiling on one transport backoff (default 60 s).
    pub network_max_delay_ms: Option<f64>,
    /// Default 500.
    pub base_delay_ms: Option<f64>,
    /// Default 60 000.
    pub max_delay_ms: Option<f64>,
    pub caller_name: Option<String>,
    pub signal: Option<AbortSignal>,
    /// Called before each backoff sleep.
    pub on_backoff: Option<Rc<dyn Fn(BackoffInfo)>>,
    /// Default: 429 and 5xx except 529.
    pub is_retryable_status: Option<IsRetryableStatus>,
    /// Hand back the last failed response in place of throwing.
    pub return_final_response: bool,
}

const MAX_RETRIES: f64 = 3.0;
const NETWORK_MAX_RETRIES: f64 = 10.0;
const NETWORK_MAX_DELAY_MS: f64 = 60_000.0;
const BASE_DELAY_MS: f64 = 500.0;
const MAX_DELAY_MS: f64 = 60_000.0;
const CALLER_NAME: &str = "HTTP";

/// Headers safe to log; no authorization, cookie or key is in this list.
const RATE_LIMIT_HEADER_NAMES: [&str; 10] = [
    "retry-after",
    "x-ratelimit-limit-requests",
    "x-ratelimit-remaining-requests",
    "x-ratelimit-reset-requests",
    "x-ratelimit-limit-tokens",
    "x-ratelimit-remaining-tokens",
    "x-ratelimit-reset-tokens",
    "x-ratelimit-limit-concurrency",
    "x-ratelimit-remaining-concurrency",
    "x-concurrency-limit",
];

const MAX_RATE_LIMIT_BODY_CHARS: i64 = 500;

fn logger() -> Result<&'static Logger, Thrown> {
    get_logger().map_err(|e| Thrown::error(e.to_string()))
}

fn js(error: JsError) -> Thrown {
    Thrown::named(&format!("{:?}", error.kind), error.message)
}

fn sanitized(text: impl Into<JsString>) -> Result<JsString, Thrown> {
    sanitize_secrets(text).map_err(js)
}

/// Sleeps for `ms`; an abort ends it with the signal's reason.
pub fn sleep(ms: f64, signal: Option<&AbortSignal>) -> Task<Result<(), Thrown>> {
    let done = Task::pending();
    if let Some(reason) = signal.and_then(AbortSignal::reason) {
        done.settle(Err(Thrown::from_reason(&reason)));
        return done;
    }
    let slept = done.clone();
    let timer = set_timeout(ms, move || slept.settle(Ok(())));
    if let Some(signal) = signal {
        let aborted = done.clone();
        signal.add_listener(move |reason| {
            timer.clear();
            aborted.settle(Err(Thrown::from_reason(reason)));
            Ok(())
        });
    }
    done
}

/// `fetch` with retries, holding a permit of the provider until the body is done with.
pub async fn fetch_with_retry(
    fetch: Rc<dyn Fetch>,
    url: String,
    init: RequestInit,
    opts: FetchWithRetryOptions,
) -> Result<Response, Thrown> {
    let caller_name = opts
        .caller_name
        .as_deref()
        .unwrap_or(CALLER_NAME)
        .to_owned();
    let semaphore = provider_semaphore(&caller_name);

    let queued_at = date_now();
    let signal = opts.signal.clone().or_else(|| init.signal.clone());
    start(semaphore.clone().acquire(signal)).await?;
    let queued_ms = date_now() - queued_at;
    if queued_ms > 1000.0 {
        // The wait was our pacing: the caller's stall budget restarts.
        if let Some(on_backoff) = &opts.on_backoff {
            on_backoff(BackoffInfo {
                status: 0.0,
                delay_ms: 0.0,
                rate_limit: None,
            });
        }
        let mut meta = Meta::new();
        meta.insert("provider", caller_name.as_str());
        meta.insert("queuedMs", queued_ms);
        let message = format!("{caller_name} HTTP call admitted after queueing");
        logger()?.debug(message, Some(meta)).map_err(js)?;
    }
    start(pace_provider_start(caller_name)).await;
    let permit = Permit::new(semaphore);
    match start(run_fetch_loop(fetch, url, init, opts)).await {
        // The permit is held until the body is consumed: the caller reads it after this.
        Ok(response) => match response.body.clone() {
            Some(body) => attach_release_on_body_close(response, body, permit),
            None => {
                permit.release();
                Ok(response)
            }
        },
        Err(error) => {
            permit.release();
            Err(error)
        }
    }
}

/// The retry policy over the caller's own `send`, without the permit or the start pacing.
pub fn retry_http_attempts(
    url: String,
    init: RequestInit,
    send: Rc<dyn Fetch>,
    opts: FetchWithRetryOptions,
) -> Task<Result<Response, Thrown>> {
    start(run_fetch_loop(send, url, init, opts))
}

async fn rate_limit_diagnostics(response: Response) -> RateLimitDiagnostics {
    let headers = RATE_LIMIT_HEADER_NAMES
        .iter()
        .filter_map(|name| Some(((*name).to_owned(), response.headers.get(name)?)))
        .collect();
    let body = async {
        let raw = JsString::from(response.text().await?).slice(0, Some(MAX_RATE_LIMIT_BODY_CHARS));
        sanitized(raw)
    };
    // The diagnostics never break the retry path.
    let body = body.await.unwrap_or_else(|_| "(unreadable)".into());
    RateLimitDiagnostics { headers, body }
}

async fn run_fetch_loop(
    send: Rc<dyn Fetch>,
    url: String,
    init: RequestInit,
    opts: FetchWithRetryOptions,
) -> Result<Response, Thrown> {
    let max_retries = opts.max_retries.unwrap_or(MAX_RETRIES);
    let network_max_retries = opts.network_max_retries.unwrap_or(NETWORK_MAX_RETRIES);
    let network_max_delay_ms = opts.network_max_delay_ms.unwrap_or(NETWORK_MAX_DELAY_MS);
    let base_delay_ms = opts.base_delay_ms.unwrap_or(BASE_DELAY_MS);
    let max_delay_ms = opts.max_delay_ms.unwrap_or(MAX_DELAY_MS);
    let caller_name = opts.caller_name.as_deref().unwrap_or(CALLER_NAME);

    let logger = logger()?;
    // Backoff sleeps end on abort.
    let abort_signal = opts.signal.clone().or_else(|| init.signal.clone());

    // Transport failures have their own budget.
    let mut network_attempt = 0.0;
    let mut attempt = 0.0;
    while attempt <= max_retries {
        let mut fetch_init = init.clone();
        if let Some(signal) = &opts.signal {
            fetch_init.signal = Some(signal.clone());
        }
        let response = match send.fetch(&url, fetch_init).await {
            Ok(response) => response,
            Err(error) => {
                // An abort is ours, not the network's.
                let said_aborted = || -> Result<bool, Thrown> {
                    if error.name() == "AbortError" {
                        return Ok(true);
                    }
                    let mut word = Regex::new(r"\baborted\b", "iu").map_err(js)?;
                    word.test_js(&error.message_js()).map_err(js)
                };
                let was_aborted = abort_signal.as_ref().is_some_and(AbortSignal::aborted)
                    || (error.is_error() && said_aborted()?);
                let thrown = |error: Thrown| {
                    if error.is_error() {
                        error
                    } else {
                        Thrown::error(describe_thrown(&error))
                    }
                };
                if was_aborted {
                    return Err(thrown(error));
                }
                if network_attempt >= network_max_retries {
                    let mut meta = Meta::new();
                    meta.insert("attempts", network_max_retries);
                    meta.insert("error", describe_thrown(&error));
                    let message = format!(
                        "{caller_name} gave up: {} network attempts exhausted",
                        number_to_string(network_max_retries)
                    );
                    logger.error(message, Some(meta)).map_err(js)?;
                    return Err(thrown(error));
                }
                let backoff = base_delay_ms * 2f64.powf(network_attempt) + send.random() * 100.0;
                let network_delay = if backoff.is_nan() || network_max_delay_ms.is_nan() {
                    f64::NAN
                } else {
                    backoff.min(network_max_delay_ms)
                };
                let mut meta = Meta::new();
                meta.insert("attempt", network_attempt + 1.0);
                meta.insert("maxRetries", network_max_retries);
                meta.insert("error", error.message_js());
                let message = format!(
                    "{caller_name} network error, retrying in {}ms",
                    number_to_string(round(network_delay))
                );
                logger.warn(message, Some(meta)).map_err(js)?;
                network_attempt += 1.0;
                // Not a turn against the status budget: the server never answered.
                sleep(network_delay, abort_signal.as_ref()).await?;
                continue;
            }
        };

        if response.ok() {
            return Ok(response);
        }

        let status = response.status;
        // 529 is left to the FallbackChain's circuit breaker.
        let retryable = match &opts.is_retryable_status {
            Some(is_retryable) => is_retryable(status, &response.headers),
            None => status != 529.0 && (status == 429.0 || (500.0..600.0).contains(&status)),
        };

        if !retryable || attempt == max_retries {
            if opts.return_final_response {
                return Ok(response);
            }
            let text = response
                .text()
                .await
                .unwrap_or_else(|_| "(unreadable)".to_owned());
            let error_text = sanitized(JsString::from(text).slice(0, Some(1500)))?;
            let status_text = number_to_string(status);
            let mut message: JsString = if status == 429.0 {
                format!("{caller_name} rate-limited (HTTP 429): ").into()
            } else {
                format!("{caller_name} API error {status_text}: ").into()
            };
            message.push(&error_text);
            return Err(Thrown::error(message));
        }

        // `Retry-After` sizes the backoff and drives the hard quota stop.
        let header = response.headers.get("retry-after").unwrap_or_default();
        let raw_retry_after_ms = parse_float(&header) * 1000.0;
        let has_retry_after = raw_retry_after_ms.is_finite() && raw_retry_after_ms > 0.0;

        let delay = if has_retry_after {
            if max_delay_ms.is_nan() {
                f64::NAN
            } else {
                raw_retry_after_ms.min(max_delay_ms)
            }
        } else {
            base_delay_ms * 2f64.powf(attempt) + send.random() * 100.0
        };

        // The 429 body is read, which also drains it, before it says why.
        let mut rate_limit = None;
        if status == 429.0 {
            rate_limit = Some(start(rate_limit_diagnostics(response.clone())).await);
        } else if let Some(body) = &response.body {
            let _ = body.cancel().await;
        }

        // A reset stated in the body counts when it is the longer one.
        let mut effective_ms = if has_retry_after {
            raw_retry_after_ms
        } else {
            0.0
        };
        if let Some(limit) = rate_limit.as_ref().filter(|_| status == 429.0)
            && let Some(body_ms) = body_reset_ms(&limit.body).map_err(js)?
            && body_ms.is_finite()
            && body_ms > effective_ms
        {
            effective_ms = body_ms;
        }

        if status == 429.0 && effective_ms > 0.0 && effective_ms > max_retries * max_delay_ms {
            let reset = format_reset_duration(effective_ms);
            let mut message: JsString =
                format!("{caller_name} {QUOTA_EXHAUSTED_PHRASE} (resets in {reset})").into();
            let reason = match &rate_limit {
                Some(limit) => extract_quota_reason(&limit.body).map_err(js)?,
                None => None,
            };
            if let Some(reason) = reason.filter(|r| !r.is_empty()) {
                message.push_str(": ");
                message.push(&reason);
            }
            return Err(Thrown::Quota(Box::new(QuotaExhaustedError {
                provider: caller_name.to_owned(),
                retry_after_ms: effective_ms,
                message,
            })));
        }

        // The wait is deliberate: the caller restarts its silence timer.
        if let Some(on_backoff) = &opts.on_backoff {
            on_backoff(BackoffInfo {
                status,
                delay_ms: delay,
                rate_limit: rate_limit.clone(),
            });
        }

        let message = format!(
            "{caller_name} API {}, retrying in {}ms",
            number_to_string(status),
            number_to_string(round(delay))
        );
        let mut meta = Meta::new();
        meta.insert("attempt", attempt + 1.0);
        meta.insert("maxRetries", max_retries);
        if status == 429.0
            && let Some(limit) = &rate_limit
        {
            let mut headers = Object::new();
            for (name, value) in &limit.headers {
                headers.insert(name.as_str(), value.as_str());
            }
            meta.insert("rateLimitHeaders", MetaValue::Data(Value::Object(headers)));
            meta.insert("body", limit.body.clone());
        }
        logger.warn(message, Some(meta)).map_err(js)?;

        sleep(delay, abort_signal.as_ref()).await?;
        attempt += 1.0;
    }

    Err(Thrown::error(format!("{caller_name} max retries exceeded")))
}
