//! `agents/orchestrator-runtime-utils.ts`, the parts about a provider's reply and health.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::{JsError, trim_units};
use sb_net::common::fetch_with_retry::parse_reset_duration_ms;
use sb_values::agents::orchestrator_runtime_utils::holds_no_answer;

use super::providers::codex_model_rejection::codex_model_unsupported;
use super::providers::provider_error_status::{
    http_status_of, model_unsupported, reports_http_status,
};
use super::providers::provider_health::{ProviderHealthRegistry, SuccessKind};
use super::providers::selection::chain_model_failure::{
    is_quota_hard_stop_message, quota_limit, status_of,
};
use crate::re::{fixed, test};

// The provider saying when it will be back, in wording that commits to a cycle.
fixed!(
    QUOTA_CYCLE_EXHAUSTED,
    r"billing cycle|next cycle|next billing|monthly (?:quota|limit)|quota (?:will be )?(?:refresh|reset)(?:ed|s)?(?: in| at| on)? (?:the )?next",
    "i"
);
// Wording of a refused key, which a 401 or 403 can carry without the number.
fixed!(
    CREDENTIAL_WORDING,
    r"\bunauthorized\b|\binvalid[_ ]?(?:api[_ ]?key|token)\b",
    "i"
);
fixed!(STATUS_401, r"\b401\b", "");

fn threw(e: JsError) -> AppError {
    AppError::new(e.message)
}

/// No visible text and no tool calls; the token count is not looked at.
pub fn is_empty_provider_response(response: &ProviderResponse) -> bool {
    response.meta.as_ref().and_then(|m| m.empty) == Some(true)
        || (trim_units(response.text.units()).is_empty() && response.tool_calls.is_empty())
}

fn is_model_mismatch(message: &str) -> Result<bool, AppError> {
    Ok(model_unsupported(message).map_err(threw)?
        || codex_model_unsupported(message).map_err(threw)?)
}

/// A key the provider refused: the status the error states decides.
fn is_credential_refusal(error: &AppError, message: &str) -> Result<bool, AppError> {
    if is_model_mismatch(message)? {
        return Ok(false);
    }
    let wording = || test(&CREDENTIAL_WORDING, message).map_err(threw);
    Ok(
        match http_status_of(status_of(error), message).map_err(threw)? {
            Some(status) => status == 401.0 || (status == 403.0 && wording()?),
            None => test(&STATUS_401, message).map_err(threw)? || wording()?,
        },
    )
}

fn record_provider_health_failure(
    health: &ProviderHealthRegistry,
    name: &str,
    error: &AppError,
    single: bool,
) -> Result<(), AppError> {
    let message = error.message.as_str();
    let reports =
        |codes: &[f64]| reports_http_status(status_of(error), message, codes).map_err(threw);
    if is_quota_hard_stop_message(message)? {
        let retry_after = parse_reset_duration_ms(message).unwrap_or(f64::NAN);
        health.record_quota_hard_stop(name, retry_after, message);
    } else if is_credential_refusal(error, message)? {
        health
            .record_credential_rejected(name, message, None)
            .map_err(threw)?;
    } else if reports(&[403.0])? && quota_limit(message)? {
        if single && !test(&QUOTA_CYCLE_EXHAUSTED, message).map_err(threw)? {
            health.record_quota_exhausted_short(name, message);
        } else {
            health.record_quota_exhausted(name, message);
        }
    } else if reports(&[503.0, 529.0])? {
        if single {
            health.record_overloaded_short(name, message);
        } else {
            health.record_overloaded(name, message);
        }
    } else if !is_model_mismatch(message)? {
        // A model the gateway does not serve says nothing about the seat.
        health.record_failure(name, message);
    }
    Ok(())
}

/// Health for a provider called bare, outside any chain (a chain records its own members).
/// `is_single_provider`: whether this seat is the only one that could serve.
pub fn record_bare_provider_outcome(
    health: &ProviderHealthRegistry,
    provider: &dyn IAIProvider,
    outcome: Result<&ProviderResponse, &AppError>,
    is_single_provider: bool,
) {
    if provider.provider_count().is_some() {
        return;
    }
    let name = provider.name();
    match outcome {
        // Bookkeeping never fails the call it describes.
        Err(error) => {
            let _ = record_provider_health_failure(health, &name, error, is_single_provider);
        }
        Ok(response) if holds_no_answer(Some(&response.text), response.tool_calls.len()) => {
            health.record_failure(
                &name,
                &format!("Provider \"{name}\" returned an empty response (no text or tool calls)"),
            );
        }
        Ok(_) => health.record_success(&name, SuccessKind::Real),
    }
}
