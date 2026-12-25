//! `agents/providers/provider-types.ts`.

use sb_js::JsString;

use super::provider_core_interface::ProviderCapabilities;
use super::provider_health::ProviderHealthStatus;
use super::provider_preferences::ProviderSelectionMode;
use super::provider_source_registry::{ProviderOfficialSignal, ProviderOfficialSnapshot};
use crate::str_union::str_union;

str_union!(RefreshSource {
    Litellm = "litellm",
    ModelsDev = "models.dev",
    Cache = "cache",
    Hardcoded = "hardcoded",
});

#[derive(Clone, Debug, PartialEq)]
pub struct RefreshResult {
    pub models_updated: f64,
    pub source: RefreshSource,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderActiveInfo {
    pub provider_name: String,
    pub model: String,
    pub is_default: bool,
    pub selection_mode: ProviderSelectionMode,
    pub execution_policy_note: String,
    /// Attached only when the selected provider is not healthy.
    pub health_status: Option<ProviderHealthStatus>,
    pub health_error: Option<JsString>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderDescriptor {
    pub name: String,
    pub label: String,
    pub default_model: String,
    pub capabilities: Option<ProviderCapabilities>,
    pub official_snapshot: Option<ProviderOfficialSnapshot>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderExecutionCandidate {
    pub name: String,
    pub label: String,
    pub default_model: String,
    pub context_window: Option<f64>,
    pub thinking_supported: Option<bool>,
    pub special_features: Option<Vec<String>>,
    pub official_signals: Option<Vec<ProviderOfficialSignal>>,
    pub official_source_urls: Option<Vec<String>>,
    pub catalog_updated_at: Option<f64>,
    pub catalog_freshness_score: Option<f64>,
    pub catalog_age_ms: Option<f64>,
    pub catalog_stale: Option<bool>,
    pub official_alignment_score: Option<f64>,
    pub capability_drift_reasons: Option<Vec<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProviderCatalogHealth {
    pub refresh_interval_ms: f64,
    pub stale: bool,
    pub snapshot_age_ms: Option<f64>,
}
