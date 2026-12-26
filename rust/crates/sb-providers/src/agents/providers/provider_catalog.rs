//! `agents/providers/provider-catalog.ts`: the providers as a routing decision reads them.
//!
//! The source always lists execution candidates, so the descriptor path of the original is gone.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ProviderRoutingDecision, RoutingCatalogState,
};
use sb_contracts::agents::providers::provider_types::{
    ProviderActiveInfo, ProviderExecutionCandidate, RefreshResult,
};
use sb_js::{to_lower_case, trim};
use sb_rt::{Task, start, yield_now};

pub type Refreshing = Task<Result<Option<RefreshResult>, AppError>>;

pub trait ProviderCatalogSource {
    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError>;

    /// `None`: the source has no `getActiveInfo`.
    fn get_active_info(&self, _chat_id: &str) -> Option<Result<ProviderActiveInfo, AppError>> {
        None
    }

    /// `None`: the source has no `refreshModelCatalog`.
    fn refresh_model_catalog(&self) -> Option<Refreshing> {
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderCatalogEntry {
    pub name: String,
    pub label: String,
    pub default_model: String,
    pub model: String,
    pub active: bool,
    pub catalog_updated_at: Option<f64>,
    pub catalog_freshness_score: Option<f64>,
    pub catalog_age_ms: Option<f64>,
    pub catalog_stale: Option<bool>,
    pub official_alignment_score: Option<f64>,
    pub capability_drift_reasons: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProviderCatalogSnapshotHealth {
    pub stale: bool,
    pub degraded: bool,
    pub freshness_score: f64,
    pub alignment_score: f64,
    pub updated_at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderCatalogSnapshot {
    pub generated_at: f64,
    pub assignment_version: f64,
    pub stale: bool,
    pub degraded: bool,
    pub health: ProviderCatalogSnapshotHealth,
    pub active_provider: Option<String>,
    pub active_model: Option<String>,
    pub providers: Vec<ProviderCatalogEntry>,
}

fn normalize_name(value: &str) -> String {
    to_lower_case(trim(value))
}

fn average(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.5;
    }
    values.iter().fold(0.0, |sum, value| sum + value) / values.len() as f64
}

fn pick_latest_timestamp(entries: &[ProviderCatalogEntry]) -> Option<f64> {
    let mut latest = 0.0;
    for entry in entries {
        if let Some(at) = entry.catalog_updated_at.filter(|at| *at > latest) {
            latest = at;
        }
    }
    (latest > 0.0).then_some(latest)
}

pub struct ProviderCatalog<S: ?Sized> {
    revision: Cell<f64>,
    source: S,
}

impl<S: ProviderCatalogSource> ProviderCatalog<S> {
    pub fn new(source: S) -> Self {
        Self {
            revision: Cell::new(1.0),
            source,
        }
    }

    pub fn refresh(self: &Rc<Self>) -> Refreshing
    where
        S: 'static,
    {
        let pending = self.source.refresh_model_catalog();
        let me = self.clone();
        start(async move {
            let result = match pending {
                Some(refreshing) => refreshing.await?,
                None => {
                    yield_now().await;
                    None
                }
            };
            if result.is_some() {
                me.revision.set(me.revision.get() + 1.0);
            }
            Ok(result)
        })
    }

    pub fn snapshot(
        &self,
        identity_key: Option<&str>,
    ) -> Result<ProviderCatalogSnapshot, AppError> {
        snapshot(&self.source, self.revision.get(), identity_key)
    }

    pub fn get_routing_metadata(
        &self,
        provider_name: &str,
        model: Option<&str>,
        identity_key: Option<&str>,
    ) -> Result<ProviderRoutingDecision, AppError> {
        routing_metadata(
            &self.source,
            self.revision.get(),
            provider_name,
            model,
            identity_key,
        )
    }
}

/// `catalog.snapshot(identityKey)` of a source at `revision`.
pub(crate) fn snapshot<S: ProviderCatalogSource + ?Sized>(
    source: &S,
    revision: f64,
    identity_key: Option<&str>,
) -> Result<ProviderCatalogSnapshot, AppError> {
    let candidates = source.list_execution_candidates(identity_key)?;
    let active_info = match identity_key.filter(|key| !key.is_empty()) {
        Some(key) => source.get_active_info(key).transpose()?,
        None => None,
    };
    let providers: Vec<ProviderCatalogEntry> = candidates
        .into_iter()
        .map(|entry| to_catalog_entry(entry, active_info.as_ref()))
        .collect();

    let scores = |of: fn(&ProviderCatalogEntry) -> Option<f64>| {
        providers.iter().filter_map(of).collect::<Vec<f64>>()
    };
    let freshness = scores(|entry| entry.catalog_freshness_score);
    let alignment = scores(|entry| entry.official_alignment_score);
    let stale = providers.is_empty() || providers.iter().any(|e| e.catalog_stale == Some(true));
    let degraded = providers.is_empty()
        || stale
        || (freshness.is_empty() && alignment.is_empty())
        || average(&freshness) < 0.45
        || average(&alignment) < 0.45;
    let latest = pick_latest_timestamp(&providers);

    Ok(ProviderCatalogSnapshot {
        generated_at: sb_rt::date_now(),
        assignment_version: revision,
        stale,
        degraded,
        health: ProviderCatalogSnapshotHealth {
            stale,
            degraded,
            freshness_score: if freshness.is_empty() {
                if stale { 0.35 } else { 0.5 }
            } else {
                average(&freshness)
            },
            alignment_score: if alignment.is_empty() {
                0.5
            } else {
                average(&alignment)
            },
            updated_at: latest,
        },
        active_provider: active_info.as_ref().map(|i| i.provider_name.clone()),
        active_model: active_info.map(|i| i.model),
        providers,
    })
}

pub(crate) fn routing_metadata<S: ProviderCatalogSource + ?Sized>(
    source: &S,
    revision: f64,
    provider_name: &str,
    model: Option<&str>,
    identity_key: Option<&str>,
) -> Result<ProviderRoutingDecision, AppError> {
    let snapshot = snapshot(source, revision, identity_key)?;
    let normalized_provider = normalize_name(provider_name);
    let provider = snapshot
        .providers
        .iter()
        .find(|entry| normalize_name(&entry.name) == normalized_provider);
    let resolved_model = model
        .or_else(|| provider.map(|p| p.model.as_str()))
        .unwrap_or("")
        .to_owned();
    let stale = provider
        .and_then(|p| p.catalog_stale)
        .unwrap_or(snapshot.stale);
    let degraded = snapshot.degraded;
    let freshness_score = provider
        .and_then(|p| p.catalog_freshness_score)
        .unwrap_or(snapshot.health.freshness_score);
    let alignment_score = provider
        .and_then(|p| p.official_alignment_score)
        .unwrap_or(snapshot.health.alignment_score);
    let updated_at = provider
        .and_then(|p| p.catalog_updated_at)
        .or(snapshot.health.updated_at);
    let reason = match provider.filter(|p| !p.capability_drift_reasons.is_empty()) {
        Some(p) => p.capability_drift_reasons.join(", "),
        None if stale => "catalog-stale".to_owned(),
        None if degraded => "catalog-degraded".to_owned(),
        None => "catalog-fresh".to_owned(),
    };

    Ok(ProviderRoutingDecision {
        provider: normalized_provider,
        model: resolved_model,
        reason,
        timestamp: snapshot.generated_at,
        assignment_version: snapshot.assignment_version,
        catalog: RoutingCatalogState {
            stale,
            degraded,
            freshness_score,
            alignment_score,
            updated_at,
        },
    })
}

fn to_catalog_entry(
    entry: ProviderExecutionCandidate,
    active_info: Option<&ProviderActiveInfo>,
) -> ProviderCatalogEntry {
    let active = active_info
        .is_some_and(|info| normalize_name(&info.provider_name) == normalize_name(&entry.name));
    let model = match active_info {
        Some(info) if active => info.model.clone(),
        _ => entry.default_model.clone(),
    };
    ProviderCatalogEntry {
        name: entry.name,
        label: entry.label,
        default_model: entry.default_model,
        model,
        active,
        catalog_updated_at: entry.catalog_updated_at,
        catalog_freshness_score: entry.catalog_freshness_score,
        catalog_age_ms: entry.catalog_age_ms,
        catalog_stale: entry.catalog_stale,
        official_alignment_score: entry.official_alignment_score,
        capability_drift_reasons: entry.capability_drift_reasons.unwrap_or_default(),
    }
}
