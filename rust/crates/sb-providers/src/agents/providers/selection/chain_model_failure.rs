//! `agents/providers/selection/chain-model-failure.ts`: what a failed attempt of a fallback
//! chain means: whether the next member is asked, and which cooldown the seat earned.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::{AppError, ErrorClass};
use sb_js::{JsError, date};
use sb_log::{Meta, get_logger_safe};
use sb_net::common::fetch_with_retry::{QUOTA_EXHAUSTED_PHRASE, parse_reset_duration_ms};
use sb_values::agents::orchestrator_runtime_utils::quota_limit_re;

use super::model_roster::ModelRoster;
use crate::agents::providers::codex_model_rejection::codex_model_unsupported;
use crate::agents::providers::provider_error_status::{
    http_status_of, model_unsupported, reports_http_status,
};
use crate::agents::providers::provider_health::ProviderHealthRegistry;
use crate::agents::providers::provider_identity::provider_record_key;
use crate::re::{fixed, test};

fixed!(REASONING_CONTENT, "reasoning_content", "i");
// A 400 that names a request shape every provider would reject identically.
fixed!(
    UNIVERSAL_BAD_REQUEST,
    r"malformed|could not parse[\s\S]{0,40}json|invalid json|json[\s\S]{0,20}parse error|messages?:?[\s\S]{0,20}(?:is|are) required|at least one message",
    "i"
);
// The provider's account cannot pay for this request.
fixed!(
    BILLING,
    r"credit balance|insufficient[_ ](?:quota|balance|credits?|funds)|payment required|API error 402\b|^402\b|billing details",
    "i"
);
// Tool-call id and pairing rules differ per vendor.
fixed!(
    TOOL_CALL_ID_RULE,
    r"tool[_ ]?(?:call|use)[_ ]?ids?\b|tool_call_id|tool_result|tool_use_id|no tool output found",
    "i"
);
fixed!(
    INVALID_TOOL,
    "invalid.*tool|tool.*invalid|invalid.*schema",
    "i"
);
fixed!(RATE_LIMIT, "rate.?limit", "i");
fixed!(
    FREE_TIER_LIMIT,
    r"FreeUsageLimit|free[- ]?tier[^.]{0,20}(limit|quota)|free usage limit",
    "i"
);
fixed!(
    CONTEXT_LIMIT,
    "context length|context window|too many tokens|maximum context|context_length_exceeded|prompt is too long|exceeds the maximum number of tokens",
    "i"
);
fixed!(STATUS_400, r"\b400\b", "");
fixed!(STATUS_403, r"\b403\b", "");
fixed!(STATUS_401_403, r"\b40[13]\b", "");
// The phrase holds no character a regular expression reads specially.
fixed!(QUOTA_HARD_STOP, QUOTA_EXHAUSTED_PHRASE, "i");

fn thrown(e: JsError) -> AppError {
    AppError {
        name: format!("{:?}", e.kind),
        ..AppError::new(e.message)
    }
}

/// `QUOTA_LIMIT_RE.test(message)`.
pub(crate) fn quota_limit(message: &str) -> Result<bool, AppError> {
    quota_limit_re().test(message).map_err(thrown)
}

/// `QUOTA_HARD_STOP_RE.test(message)`.
pub fn is_quota_hard_stop_message(message: &str) -> Result<bool, AppError> {
    test(&QUOTA_HARD_STOP, message).map_err(thrown)
}

/// The `status` of an SDK error.
pub(crate) fn status_of(error: &AppError) -> Option<f64> {
    match error.class {
        Some(ErrorClass::ApiStatus(status)) => Some(status),
        _ => None,
    }
}

fn retry_after_of(error: &AppError) -> Option<f64> {
    match error.class {
        Some(ErrorClass::QuotaExhausted { retry_after_ms }) => Some(retry_after_ms),
        _ => None,
    }
}

fn codex_unsupported(message: &str) -> Result<bool, AppError> {
    codex_model_unsupported(message).map_err(thrown)
}

/// This provider cannot serve this request, but a sibling might.
fn provider_cannot_serve(message: &str) -> Result<bool, AppError> {
    Ok(codex_unsupported(message)? || test(&CONTEXT_LIMIT, message).map_err(thrown)?)
}

fn is_billing_rejection(message: &str) -> Result<bool, AppError> {
    test(&BILLING, message).map_err(thrown)
}

pub fn is_non_retryable_request_error(error: &AppError) -> Result<bool, AppError> {
    let msg = error.message.as_str();
    let is = |re| test(re, msg).map_err(thrown);
    if is(&REASONING_CONTENT)? || provider_cannot_serve(msg)? {
        return Ok(false);
    }
    // A per-provider config mismatch, not a fatal request error.
    if model_unsupported(msg).map_err(thrown)? {
        return Ok(false);
    }
    // About this seat's account or this vendor's id rules, not the request.
    if is_billing_rejection(msg)? || is(&TOOL_CALL_ID_RULE)? {
        return Ok(false);
    }
    // A 400 ends the chain only when the next provider would reject it identically.
    let bad_request = match status_of(error) {
        Some(status) => status == 400.0,
        None => is(&STATUS_400)?,
    };
    if bad_request && is(&UNIVERSAL_BAD_REQUEST)? {
        return Ok(true);
    }
    is(&INVALID_TOOL)
}

/// A credential the provider refused: HTTP 401, or a 403 that is not about quota.
pub fn is_credential_rejection(error: &AppError) -> Result<bool, AppError> {
    let msg = error.message.as_str();
    // A gateway answers a model it does not serve with a 401; the key is fine.
    if model_unsupported(msg).map_err(thrown)? || codex_unsupported(msg)? {
        return Ok(false);
    }
    // The response's own status decides when the error names one.
    if let Some(status) = http_status_of(status_of(error), msg).map_err(thrown)? {
        return Ok(status == 401.0 || (status == 403.0 && !quota_limit(msg)?));
    }
    if test(&STATUS_403, msg).map_err(thrown)? && quota_limit(msg)? {
        return Ok(false);
    }
    test(&STATUS_401_403, msg).map_err(thrown)
}

/// The message of the per-attempt first-response timeout.
pub fn first_response_timeout_error(message: String) -> AppError {
    AppError {
        class: Some(ErrorClass::FirstResponseTimeout),
        ..AppError::new(message)
    }
}

/// An attempt that failed because the provider rate-limited it.
pub fn rate_limited_error(message: String) -> AppError {
    AppError {
        class: Some(ErrorClass::RateLimited),
        ..AppError::new(message)
    }
}

fn is_quota_exhausted(error: &AppError) -> bool {
    matches!(error.class, Some(ErrorClass::QuotaExhausted { .. }))
}

fn reports(error: &AppError, message: &str, codes: &[f64]) -> Result<bool, AppError> {
    reports_http_status(status_of(error), message, codes).map_err(thrown)
}

/// Routes a failed attempt to the health method that matches its cause.
pub fn record_classified_failure(
    health: &ProviderHealthRegistry,
    seat_name: &str,
    error: &AppError,
    error_msg: &str,
    // The chain holds one seat: shorter cooldowns, since there is no fallback.
    is_single_provider: bool,
    // The model is not served: nothing is recorded against the seat, only said.
    on_model_mismatch: impl FnOnce() -> Result<(), AppError>,
) -> Result<(), AppError> {
    let hard_stop = is_quota_exhausted(error) || is_quota_hard_stop_message(error_msg)?;
    let rate_limited = !hard_stop
        && (error.class == Some(ErrorClass::RateLimited)
            || reports(error, error_msg, &[429.0])?
            || test(&RATE_LIMIT, error_msg).map_err(thrown)?);

    if codex_unsupported(error_msg)? {
        // Nothing is recorded: the provider stays healthy for a corrected model.
    } else if hard_stop {
        // The structured error first, else the reset the message states.
        let retry_after = retry_after_of(error)
            .or_else(|| parse_reset_duration_ms(error_msg))
            .unwrap_or(f64::NAN);
        health.record_quota_hard_stop(seat_name, retry_after, error_msg);
    } else if (reports(error, error_msg, &[403.0])? && quota_limit(error_msg)?)
        || is_billing_rejection(error_msg)?
    {
        if is_single_provider {
            health.record_quota_exhausted_short(seat_name, error_msg);
        } else {
            health.record_quota_exhausted(seat_name, error_msg);
        }
    } else if test(&FREE_TIER_LIMIT, error_msg).map_err(thrown)? {
        // A free-tier cap arrives as a 429 but is a quota.
        health.record_free_tier_exhausted(seat_name, error_msg);
    } else if reports(error, error_msg, &[503.0, 529.0])? || rate_limited {
        if is_single_provider {
            health.record_overloaded_short(seat_name, error_msg);
        } else {
            health.record_overloaded(seat_name, error_msg);
        }
    } else if model_unsupported(error_msg).map_err(thrown)? {
        on_model_mismatch()?;
        // The account may have stopped serving it.
        if let Some(benches) = installed() {
            benches.stale(&provider_record_key(seat_name))?;
        }
    } else {
        health.record_failure(seat_name, error_msg);
    }
    Ok(())
}

// ─── A newcomer member ──────────────────────────────────────────────────────

const MINUTE_MS: f64 = 60.0 * 1000.0;
const HOUR_MS: f64 = 60.0 * MINUTE_MS;
/// How often a refused configured model may have its seat's list read again.
const STALE_EVERY_MS: f64 = 10.0 * MINUTE_MS;
/// For a rate or quota refusal that did not say how long to wait.
const REFUSED_BENCH_MS: f64 = 45.0 * MINUTE_MS;

/// What a newcomer's failure costs that (seat, model). The seat is charged nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum NewcomerFailure {
    Bench {
        ms: f64,
        reason: String,
        refresh_list: bool,
    },
    Strike {
        reason: String,
    },
}

fn bench(ms: f64, reason: impl Into<String>) -> NewcomerFailure {
    NewcomerFailure::Bench {
        ms,
        reason: reason.into(),
        refresh_list: false,
    }
}

pub fn newcomer_failure(error: &AppError) -> Result<NewcomerFailure, AppError> {
    let msg = error.message.as_str();
    if model_unsupported(msg).map_err(thrown)? || codex_unsupported(msg)? {
        return Ok(NewcomerFailure::Bench {
            ms: 7.0 * 24.0 * HOUR_MS,
            reason: "not served".to_owned(),
            refresh_list: true,
        });
    }
    let status = http_status_of(status_of(error), msg).map_err(thrown)?;
    if is_quota_exhausted(error)
        || is_quota_hard_stop_message(msg)?
        || error.class == Some(ErrorClass::RateLimited)
        || status == Some(429.0)
        || test(&RATE_LIMIT, msg).map_err(thrown)?
        || test(&FREE_TIER_LIMIT, msg).map_err(thrown)?
        || (status == Some(403.0) && quota_limit(msg)?)
    {
        let stated = retry_after_of(error).or_else(|| parse_reset_duration_ms(msg));
        return Ok(bench(
            stated.unwrap_or(REFUSED_BENCH_MS),
            "rate or quota refusal",
        ));
    }
    // A 400 that reaches the chain was not corrected inside the provider.
    if matches!(status, Some(400.0 | 401.0 | 403.0))
        || is_billing_rejection(msg)?
        || is_credential_rejection(error)?
    {
        let code = status.map_or_else(String::new, |s| {
            format!(" ({})", sb_js::number::number_to_string(s))
        });
        return Ok(bench(24.0 * HOUR_MS, format!("refused{code}")));
    }
    let reason = if error.class == Some(ErrorClass::FirstResponseTimeout) {
        "no response"
    } else {
        "failed or answered nothing"
    };
    Ok(NewcomerFailure::Strike {
        reason: reason.to_owned(),
    })
}

/// The roster's side of a chain.
pub trait ModelBenches {
    fn benched(&self, seat: &str, model: &str) -> Result<bool, AppError>;
    fn failed(&self, seat: &str, model: &str, failure: &NewcomerFailure) -> Result<(), AppError>;
    fn answered(&self, seat: &str, model: &str) -> Result<(), AppError>;
    /// Read the seat's model list again.
    fn stale(&self, seat: &str) -> Result<(), AppError>;
}

type ListIsStale = Box<dyn Fn(&str) -> Result<(), AppError>>;

struct RosterBenches {
    roster: Rc<dyn ModelRoster>,
    now: Box<dyn Fn() -> f64>,
    list_is_stale: ListIsStale,
    // A configured model is not benched: without this every refused call would read the list.
    read: RefCell<HashMap<String, f64>>,
}

impl ModelBenches for RosterBenches {
    fn benched(&self, seat: &str, model: &str) -> Result<bool, AppError> {
        Ok(self
            .roster
            .benched_until(seat, model, (self.now)())?
            .is_some())
    }

    fn answered(&self, seat: &str, model: &str) -> Result<(), AppError> {
        self.roster.clear_strikes(seat, model)
    }

    fn stale(&self, seat: &str) -> Result<(), AppError> {
        let last = self.read.borrow().get(seat).copied();
        if (self.now)() - last.unwrap_or(f64::NEG_INFINITY) < STALE_EVERY_MS {
            return Ok(());
        }
        let now = (self.now)();
        self.read.borrow_mut().insert(seat.to_owned(), now);
        (self.list_is_stale)(seat)
    }

    fn failed(&self, seat: &str, model: &str, failure: &NewcomerFailure) -> Result<(), AppError> {
        let (until, reason) = match failure {
            NewcomerFailure::Bench { ms, reason, .. } => (
                Some(self.roster.bench(seat, model, *ms, reason, (self.now)())?),
                reason,
            ),
            NewcomerFailure::Strike { reason } => (
                self.roster.strike(seat, model, reason, (self.now)())?,
                reason,
            ),
        };
        if let Some(until) = until {
            let until = date::to_iso_string(date::time_clip(until)).ok_or_else(|| AppError {
                name: "RangeError".to_owned(),
                ..AppError::new("Invalid time value")
            })?;
            let mut meta = Meta::new();
            meta.insert("seat", seat);
            meta.insert("model", model);
            meta.insert("why", reason.as_str());
            meta.insert("until", until);
            get_logger_safe()
                .info("Model benched", Some(meta))
                .map_err(thrown)?;
        }
        if let NewcomerFailure::Bench {
            refresh_list: true, ..
        } = failure
        {
            (self.list_is_stale)(seat)?;
        }
        Ok(())
    }
}

/// The benches as the roster keeps them; `list_is_stale` reads a seat's list again.
pub fn roster_benches(
    roster: Rc<dyn ModelRoster>,
    now: Box<dyn Fn() -> f64>,
    list_is_stale: ListIsStale,
) -> Rc<dyn ModelBenches> {
    Rc::new(RosterBenches {
        roster,
        now,
        list_is_stale,
        read: RefCell::default(),
    })
}

thread_local! {
    static BENCHES: RefCell<Option<Rc<dyn ModelBenches>>> = const { RefCell::new(None) };
}

fn installed() -> Option<Rc<dyn ModelBenches>> {
    BENCHES.with_borrow(Clone::clone)
}

/// The returned function removes the benches unless others have replaced them.
pub fn install_model_benches(next: Rc<dyn ModelBenches>) -> Box<dyn Fn()> {
    BENCHES.set(Some(next.clone()));
    Box::new(move || {
        let mine =
            BENCHES.with_borrow(|have| have.as_ref().is_some_and(|have| Rc::ptr_eq(have, &next)));
        if mine {
            BENCHES.set(None);
        }
    })
}

/// A call never fails because the roster could not be read or written.
fn with_benches<T>(used: impl FnOnce(&dyn ModelBenches) -> Result<T, AppError>) -> Option<T> {
    let benches = installed()?;
    match used(benches.as_ref()) {
        Ok(value) => Some(value),
        Err(error) => {
            let mut meta = Meta::new();
            meta.insert("error", error.message);
            let _ = get_logger_safe().warn("Model roster unavailable", Some(meta));
            None
        }
    }
}

pub fn is_model_benched(seat: &str, model: &str) -> bool {
    with_benches(|roster| roster.benched(seat, model)).unwrap_or(false)
}

pub fn note_newcomer_failure(seat: &str, model: &str, error: &AppError) {
    with_benches(|roster| roster.failed(seat, model, &newcomer_failure(error)?));
}

pub fn note_newcomer_answer(seat: &str, model: &str) {
    with_benches(|roster| roster.answered(seat, model));
}
