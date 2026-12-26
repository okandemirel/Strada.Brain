//! `core/chain-readiness.ts`: the one verdict on a provider chain that setup, the doctor and
//! boot share.

use std::collections::HashSet;

use sb_js::json::{Object, Value};
use sb_js::{to_lower_case, trim};

use super::response_provider_preflight::{
    ResponseProviderPreflightResult, format_provider_preflight_failures,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainReadinessState {
    Ready,
    Degraded,
    Unavailable,
}

impl ChainReadinessState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Degraded => "degraded",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainReadinessVerdict {
    pub state: ChainReadinessState,
    pub healthy_provider_ids: Vec<String>,
    pub failed_provider_ids: Vec<String>,
    pub primary_provider_id: Option<String>,
    pub primary_failed: bool,
    /// The provider that will actually answer first (`None` when unavailable).
    pub active_provider_id: Option<String>,
    pub warning: Option<String>,
    pub error: Option<String>,
}

impl ChainReadinessVerdict {
    /// The object as the original returns it, members in its order.
    pub fn to_value(&self) -> Value {
        let list = |ids: &[String]| Value::Array(ids.iter().map(|id| id.as_str().into()).collect());
        let text = |t: &Option<String>| t.as_deref().map_or(Value::Null, Value::from);
        let mut out = Object::new();
        out.insert("state", self.state.as_str());
        out.insert("healthyProviderIds", list(&self.healthy_provider_ids));
        out.insert("failedProviderIds", list(&self.failed_provider_ids));
        out.insert("primaryProviderId", text(&self.primary_provider_id));
        out.insert("primaryFailed", Value::Bool(self.primary_failed));
        out.insert("activeProviderId", text(&self.active_provider_id));
        out.insert("warning", text(&self.warning));
        out.insert("error", text(&self.error));
        Value::Object(out)
    }
}

fn normalize<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in ids {
        let id = to_lower_case(trim(raw));
        if !id.is_empty() && seen.insert(id.clone()) {
            out.push(id);
        }
    }
    out
}

/// `evaluateChainReadiness`; `requested_provider_ids` is `policy.requestedProviderIds`.
pub fn evaluate_chain_readiness(
    result: &ResponseProviderPreflightResult,
    requested_provider_ids: &[String],
) -> ChainReadinessVerdict {
    let requested = normalize(requested_provider_ids.iter().map(String::as_str));
    let healthy = normalize(result.passed_provider_ids.iter().map(String::as_str));
    let failed = normalize(result.failures.iter().map(|f| f.provider_id.as_str()));
    let primary = requested
        .first()
        .or_else(|| healthy.first())
        .or_else(|| failed.first())
        .cloned();
    let primary_failed = primary.as_ref().is_some_and(|p| !healthy.contains(p));
    let active = healthy.first().cloned();
    let failure_text = format_provider_preflight_failures(&result.failures);

    if healthy.is_empty() {
        let error = format!("Configured AI providers failed preflight. {failure_text}");
        return ChainReadinessVerdict {
            state: ChainReadinessState::Unavailable,
            healthy_provider_ids: healthy,
            failed_provider_ids: failed,
            primary_provider_id: primary,
            primary_failed,
            active_provider_id: None,
            warning: None,
            error: Some(trim(&error).to_owned()),
        };
    }

    if failed.is_empty() {
        return ChainReadinessVerdict {
            state: ChainReadinessState::Ready,
            healthy_provider_ids: healthy,
            failed_provider_ids: failed,
            primary_provider_id: primary,
            primary_failed: false,
            active_provider_id: active,
            warning: None,
            error: None,
        };
    }

    let warning = if primary_failed {
        format!(
            "Primary AI provider \"{}\" failed preflight; running on \"{}\" instead. {failure_text}",
            primary.as_deref().unwrap_or("null"),
            active.as_deref().unwrap_or("null"),
        )
    } else {
        format!("Some configured AI providers failed preflight and were skipped: {failure_text}")
    };

    ChainReadinessVerdict {
        state: ChainReadinessState::Degraded,
        healthy_provider_ids: healthy,
        failed_provider_ids: failed,
        primary_provider_id: primary,
        primary_failed,
        active_provider_id: active,
        warning: Some(warning),
        error: None,
    }
}
