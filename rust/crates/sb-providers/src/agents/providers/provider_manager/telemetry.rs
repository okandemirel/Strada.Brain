//! What the model catalog says of a provider, and the scores made from it.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::ProviderRoutingDecision;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_source_registry::ProviderOfficialSnapshot;
use sb_contracts::agents::providers::provider_types::{
    ProviderCatalogHealth, ProviderExecutionCandidate,
};
use sb_js::{to_lower_case, trim};
use sb_rt::{date_now, start, yield_now};

use super::ProviderManager;
use super::selection::canonical_or_lower;
use crate::agents::providers::js_value::{max, min};
use crate::agents::providers::provider_catalog::{
    ProviderCatalogSnapshot, Refreshing, routing_metadata, snapshot,
};
use crate::agents::providers::provider_model_catalog::{ProviderModelCatalog, RefreshOptions};
use crate::re;

const CAPABILITY_ALIGNMENT_NEUTRAL: f64 = 0.5;
const CAPABILITY_ALIGNMENT_MISMATCH: f64 = 0.25;

/// The model catalog a manager is given. A method left at its default is one it lacks.
pub trait ModelCatalogLookup {
    /// The ids of the provider's models.
    fn get_provider_models(&self, provider: &str) -> Vec<String>;
    fn get_provider_official_snapshot(&self, _provider: &str) -> Option<ProviderOfficialSnapshot> {
        None
    }
    fn get_catalog_health(&self, _provider: &str) -> Option<ProviderCatalogHealth> {
        None
    }
    /// `None`: it has no `refresh`.
    fn refresh(&self) -> Option<Refreshing> {
        None
    }
    fn is_stale(&self, _provider: &str) -> Option<bool> {
        None
    }
    fn get_fetched_at(&self, _provider: &str) -> Option<f64> {
        None
    }
}

impl ModelCatalogLookup for Rc<ProviderModelCatalog> {
    fn get_provider_models(&self, provider: &str) -> Vec<String> {
        ProviderModelCatalog::get_provider_models(self, provider)
            .into_iter()
            .map(|model| model.id)
            .collect()
    }

    fn refresh(&self) -> Option<Refreshing> {
        let catalog = self.clone();
        Some(start(async move {
            Ok(Some(catalog.refresh(RefreshOptions::default()).await))
        }))
    }

    fn is_stale(&self, provider: &str) -> Option<bool> {
        Some(ProviderModelCatalog::is_stale(self, provider))
    }

    fn get_fetched_at(&self, provider: &str) -> Option<f64> {
        ProviderModelCatalog::get_fetched_at(self, provider)
    }
}

/// `{ stale, fetchedAt? }`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatalogFreshness {
    pub stale: bool,
    pub fetched_at: Option<f64>,
}

re::fixed!(SEPARATOR_RUN, r"[_\s]+", "g");
re::fixed!(NOT_ALPHANUMERIC, r"[^a-z0-9]+", "g");

fn normalize_feature_tag(tag: &str) -> String {
    re::replace_all(&SEPARATOR_RUN, &to_lower_case(trim(tag)), "-")
}

fn normalize_model_id(model: &str) -> String {
    re::replace_all(&NOT_ALPHANUMERIC, &to_lower_case(trim(model)), "")
}

fn score_catalog_freshness(age_ms: f64, refresh_interval_ms: f64) -> f64 {
    let interval = max(refresh_interval_ms, 60_000.0);
    let decay = min(age_ms / (interval * 4.0), 1.0);
    max(0.25, 1.0 - decay * 0.75)
}

fn compute_official_alignment(
    model: &str,
    base: Option<&ProviderCapabilities>,
    official: Option<&ProviderOfficialSnapshot>,
) -> (f64, Vec<String>) {
    let Some(official) = official else {
        return (CAPABILITY_ALIGNMENT_NEUTRAL, Vec::new());
    };
    let tags: Vec<String> = official
        .feature_tags
        .iter()
        .map(|tag| normalize_feature_tag(tag))
        .collect();
    let models: Vec<&str> = official
        .signals
        .iter()
        .filter(|signal| signal.kind.as_str() == "model")
        .map(|signal| signal.value.as_str())
        .filter(|value| !value.is_empty())
        .collect();
    let mut reasons = Vec::new();
    let mut checks: Vec<f64> = Vec::new();

    if !models.is_empty() {
        let wanted = normalize_model_id(model);
        let found = models.iter().any(|m| normalize_model_id(m) == wanted);
        checks.push(if found { 1.0 } else { 0.35 });
        if !found {
            reasons.push("default-model-missing-from-official-catalog".to_owned());
        }
    }

    for (tag, enabled, reason) in [
        (
            "tool-calling",
            base.map(|c| c.tool_calling),
            "tool-calling-not-reflected-locally",
        ),
        (
            "reasoning",
            base.and_then(|c| c.thinking_supported),
            "reasoning-not-reflected-locally",
        ),
        (
            "multimodal",
            base.map(|c| c.vision),
            "multimodal-not-reflected-locally",
        ),
        (
            "streaming",
            base.map(|c| c.streaming),
            "streaming-not-reflected-locally",
        ),
    ] {
        if !tags.iter().any(|t| t == tag) {
            continue;
        }
        let aligned = enabled == Some(true);
        checks.push(if aligned {
            1.0
        } else {
            CAPABILITY_ALIGNMENT_MISMATCH
        });
        if !aligned {
            reasons.push(reason.to_owned());
        }
    }

    if checks.is_empty() {
        return (CAPABILITY_ALIGNMENT_NEUTRAL, reasons);
    }
    let sum: f64 = checks.iter().fold(0.0, |sum, value| sum + value);
    (sum / checks.len() as f64, reasons)
}

/// `[...new Set(values)]`.
pub(super) fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

impl ProviderManager {
    pub fn set_model_catalog(&self, catalog: Option<Rc<dyn ModelCatalogLookup>>) {
        *self.model_catalog.borrow_mut() = catalog;
    }

    fn catalog(&self) -> Option<Rc<dyn ModelCatalogLookup>> {
        self.model_catalog.borrow().clone()
    }

    pub(super) fn catalog_model_ids(&self, provider: &str) -> Option<Vec<String>> {
        Some(self.catalog()?.get_provider_models(provider))
    }

    pub fn refresh_model_catalog(&self) -> Refreshing {
        let pending = self.catalog().and_then(|catalog| catalog.refresh());
        start(async move {
            match pending {
                Some(refreshing) => {
                    yield_now().await;
                    refreshing.await
                }
                None => Ok(None),
            }
        })
    }

    pub fn get_model_catalog_freshness(&self, name: &str) -> Option<CatalogFreshness> {
        let catalog = self.catalog()?;
        let name = canonical_or_lower(name);
        let stale = catalog.is_stale(&name).unwrap_or(true);
        Some(CatalogFreshness {
            stale,
            fetched_at: catalog.get_fetched_at(&name),
        })
    }

    pub fn get_catalog_snapshot(
        &self,
        identity_key: Option<&str>,
    ) -> Result<ProviderCatalogSnapshot, AppError> {
        // This manager never refreshes its own catalog view, so the revision stays 1.
        snapshot(self, 1.0, identity_key)
    }

    pub fn get_routing_metadata(
        &self,
        provider_name: &str,
        model: Option<&str>,
        identity_key: Option<&str>,
    ) -> Result<ProviderRoutingDecision, AppError> {
        routing_metadata(self, 1.0, provider_name, model, identity_key)
    }

    pub(super) fn official_snapshot(&self, name: &str) -> Option<ProviderOfficialSnapshot> {
        let name = canonical_or_lower(name);
        self.catalog()?.get_provider_official_snapshot(&name)
    }

    fn catalog_health(&self, name: &str) -> Option<ProviderCatalogHealth> {
        let name = canonical_or_lower(name);
        self.catalog()?.get_catalog_health(&name)
    }

    pub fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<ProviderCapabilities> {
        let base = self
            .build_primary_provider(name, model)
            .map(|provider| provider.capabilities());
        let official = self.official_snapshot(name);
        if base.is_none() && official.is_none() {
            return None;
        }
        let base = base.as_ref();
        let features = base
            .and_then(|c| c.special_features.clone())
            .unwrap_or_default()
            .into_iter()
            .chain(official.map(|o| o.feature_tags).unwrap_or_default());
        Some(ProviderCapabilities {
            max_tokens: base.map_or(0.0, |c| c.max_tokens),
            streaming: base.is_some_and(|c| c.streaming),
            structured_streaming: base.is_some_and(|c| c.structured_streaming),
            tool_calling: base.is_some_and(|c| c.tool_calling),
            vision: base.is_some_and(|c| c.vision),
            system_prompt: base.is_none_or(|c| c.system_prompt),
            context_window: base.and_then(|c| c.context_window),
            thinking_supported: base.and_then(|c| c.thinking_supported),
            structured_output: None,
            reasoning_effort: None,
            first_response_timeout_ms: None,
            special_features: Some(unique(features)),
        })
    }

    /// The catalog members of one entry, set on `entry`.
    pub(super) fn add_catalog_telemetry(
        &self,
        entry: &mut ProviderExecutionCandidate,
        name: &str,
        model: &str,
    ) {
        let official = self.official_snapshot(name);
        let health = self.catalog_health(name);
        let base = self
            .build_primary_provider(name, Some(model))
            .map(|provider| provider.capabilities());
        let age = health.and_then(|h| h.snapshot_age_ms).or_else(|| {
            official
                .as_ref()
                .map(|o| max(0.0, date_now() - o.last_updated))
        });
        let interval = health.map_or(24.0 * 60.0 * 60.0 * 1000.0, |h| h.refresh_interval_ms);
        let (alignment, reasons) =
            compute_official_alignment(model, base.as_ref(), official.as_ref());
        let stale = health.is_some_and(|h| h.stale);

        entry.catalog_updated_at = official.as_ref().map(|o| o.last_updated);
        entry.catalog_freshness_score = Some(match age {
            Some(age) => score_catalog_freshness(age, interval),
            None if stale => 0.35,
            None => CAPABILITY_ALIGNMENT_NEUTRAL,
        });
        entry.catalog_age_ms = age;
        entry.catalog_stale = Some(stale);
        entry.official_alignment_score = Some(alignment);
        entry.capability_drift_reasons = Some(reasons);
    }
}
