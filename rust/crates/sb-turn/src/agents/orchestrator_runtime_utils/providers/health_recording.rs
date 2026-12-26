//! Which health-registry call a provider error earns, on a call made outside any chain.

use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::{AppError, ErrorClass};
use sb_js::{JsError, JsString};
use sb_net::common::fetch_with_retry::parse_reset_duration_ms;
use sb_providers::agents::providers::codex_model_rejection::codex_model_unsupported;
use sb_providers::agents::providers::provider_error_status::{
    http_status_of, model_unsupported, reports_http_status,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::chain_model_failure::is_quota_hard_stop_message;
use sb_values::agents::orchestrator_runtime_utils::quota_limit_re;

use crate::re::{fixed, test};

// Wording of a refused key, which a 401 or 403 can carry without the number.
fixed!(
    CREDENTIAL_WORDING,
    r"\bunauthorized\b|\binvalid[_ ]?(?:api[_ ]?key|token)\b",
    "i"
);
fixed!(STATUS_401, r"\b401\b", "");
// The provider saying when it will be back, in wording that commits to a cycle.
fixed!(
    QUOTA_CYCLE_EXHAUSTED,
    r"billing cycle|next cycle|next billing|monthly (?:quota|limit)|quota (?:will be )?(?:refresh|reset)(?:ed|s)?(?: in| at| on)? (?:the )?next",
    "i"
);

/// The registry `recordProviderHealthFailure` writes into. The four optional methods answer
/// `has_*` with whether the registry has them.
pub trait HealthFailureRegistry {
    fn record_failure(&self, name: &str, error: &str) -> Result<(), AppError>;
    fn record_quota_exhausted(&self, name: &str, error: &str) -> Result<(), AppError>;
    fn record_overloaded(&self, name: &str, error: &str) -> Result<(), AppError>;
    fn has_quota_exhausted_short(&self) -> bool {
        false
    }
    fn record_quota_exhausted_short(&self, _name: &str, _error: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn has_overloaded_short(&self) -> bool {
        false
    }
    fn record_overloaded_short(&self, _name: &str, _error: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn has_quota_hard_stop(&self) -> bool {
        false
    }
    fn record_quota_hard_stop(
        &self,
        _name: &str,
        _retry_after_ms: f64,
        _error: &str,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn has_credential_rejected(&self) -> bool {
        false
    }
    fn record_credential_rejected(&self, _name: &str, _error: &str) -> Result<(), AppError> {
        Ok(())
    }
}

impl HealthFailureRegistry for ProviderHealthRegistry {
    fn record_failure(&self, name: &str, error: &str) -> Result<(), AppError> {
        ProviderHealthRegistry::record_failure(self, name, error);
        Ok(())
    }
    fn record_quota_exhausted(&self, name: &str, error: &str) -> Result<(), AppError> {
        ProviderHealthRegistry::record_quota_exhausted(self, name, error);
        Ok(())
    }
    fn record_overloaded(&self, name: &str, error: &str) -> Result<(), AppError> {
        ProviderHealthRegistry::record_overloaded(self, name, error);
        Ok(())
    }
    fn has_quota_exhausted_short(&self) -> bool {
        true
    }
    fn record_quota_exhausted_short(&self, name: &str, error: &str) -> Result<(), AppError> {
        ProviderHealthRegistry::record_quota_exhausted_short(self, name, error);
        Ok(())
    }
    fn has_overloaded_short(&self) -> bool {
        true
    }
    fn record_overloaded_short(&self, name: &str, error: &str) -> Result<(), AppError> {
        ProviderHealthRegistry::record_overloaded_short(self, name, error);
        Ok(())
    }
    fn has_quota_hard_stop(&self) -> bool {
        true
    }
    fn record_quota_hard_stop(
        &self,
        name: &str,
        retry_after_ms: f64,
        error: &str,
    ) -> Result<(), AppError> {
        ProviderHealthRegistry::record_quota_hard_stop(self, name, retry_after_ms, error);
        Ok(())
    }
    fn has_credential_rejected(&self) -> bool {
        true
    }
    fn record_credential_rejected(&self, name: &str, error: &str) -> Result<(), AppError> {
        ProviderHealthRegistry::record_credential_rejected(self, name, error, None)
            .map_err(threw)
    }
}

fn threw(e: JsError) -> AppError {
    AppError::new(e.message)
}

/// Whether the provider is not a chain of several: a chain says how many members it has.
pub fn is_single_provider_chain(provider: &dyn IAIProvider) -> bool {
    provider.provider_count().is_none_or(|count| count == 1)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct HealthFailureOptions<'a> {
    pub is_single_provider: Option<bool>,
    pub retry_after_ms: Option<f64>,
    pub error: Option<&'a AppError>,
}

fn is_model_mismatch(message: &str) -> Result<bool, AppError> {
    Ok(model_unsupported(message).map_err(threw)?
        || codex_model_unsupported(message).map_err(threw)?)
}

fn status_of(error: Option<&AppError>) -> Option<f64> {
    match error?.class {
        Some(ErrorClass::ApiStatus(status) | ErrorClass::HttpStatus { status, .. }) => {
            Some(status)
        }
        _ => None,
    }
}

/// A key the provider refused: the status the error states decides.
fn is_credential_refusal(error: Option<&AppError>, message: &str) -> Result<bool, AppError> {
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

/// Routes a provider error to the registry method that fits it, as the fallback chain does.
pub fn record_provider_health_failure(
    registry: &dyn HealthFailureRegistry,
    provider_name: &str,
    message: &JsString,
    options: HealthFailureOptions<'_>,
) -> Result<(), AppError> {
    let single = options.is_single_provider.unwrap_or(false);
    let error = options.error;
    let message = message.to_string_lossy();
    let message = message.as_str();
    let reports = |codes: &[f64]| {
        reports_http_status(status_of(error), message, codes).map_err(threw)
    };
    if registry.has_quota_hard_stop() && is_quota_hard_stop_message(message)? {
        let retry_after = options
            .retry_after_ms
            .or_else(|| parse_reset_duration_ms(message))
            .unwrap_or(f64::NAN);
        registry.record_quota_hard_stop(provider_name, retry_after, message)
    } else if registry.has_credential_rejected() && is_credential_refusal(error, message)? {
        registry.record_credential_rejected(provider_name, message)
    } else if reports(&[403.0])? && quota_limit_re().test(message).map_err(threw)? {
        if single
            && registry.has_quota_exhausted_short()
            && !test(&QUOTA_CYCLE_EXHAUSTED, message).map_err(threw)?
        {
            registry.record_quota_exhausted_short(provider_name, message)
        } else {
            registry.record_quota_exhausted(provider_name, message)
        }
    } else if reports(&[503.0, 529.0])? {
        if single && registry.has_overloaded_short() {
            registry.record_overloaded_short(provider_name, message)
        } else {
            registry.record_overloaded(provider_name, message)
        }
    } else if is_model_mismatch(message)? {
        // A model the gateway does not serve says nothing about the seat.
        Ok(())
    } else {
        registry.record_failure(provider_name, message)
    }
}
