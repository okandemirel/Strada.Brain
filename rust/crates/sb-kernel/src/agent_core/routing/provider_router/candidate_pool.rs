//! The providers a decision may choose from: scoped, health-gated and free seats first.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate;
use sb_js::log10;
use sb_providers::agent_core::routing::free_seats_first::Seat;
use sb_providers::agents::providers::provider_catalog::ProviderCatalogSnapshot;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::{
    CapabilityView, ProviderIntelligenceSnapshot, get_provider_intelligence_snapshot,
};
use sb_providers::agents::providers::provider_manager::ProviderManager;
use std::rc::Rc;

use super::{ProviderRouter, SnapshotMemo};
use crate::math::{js_max, js_min};

/// A provider as the manager lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AvailableProvider {
    pub name: String,
    pub label: String,
    pub default_model: String,
    pub capabilities: Option<ProviderCapabilities>,
    pub catalog_updated_at: Option<f64>,
    pub catalog_freshness_score: Option<f64>,
    pub catalog_stale: Option<bool>,
    pub official_alignment_score: Option<f64>,
}

/// What the router asks of the provider manager. A method the manager lacks answers `None`.
pub trait ProviderManagerRef {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError>;

    fn list_execution_candidates(
        &self,
        _identity_key: Option<&str>,
    ) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        None
    }

    fn describe_available(&self) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        None
    }

    fn get_provider_capabilities(
        &self,
        _name: &str,
        _model: Option<&str>,
    ) -> Option<ProviderCapabilities> {
        None
    }

    fn get_catalog_snapshot(
        &self,
        _identity_key: Option<&str>,
    ) -> Option<Result<ProviderCatalogSnapshot, AppError>> {
        None
    }
}

/// Runtime provider health: false while a provider cools down.
pub trait ProviderHealthRef {
    fn is_available(&self, name: &str) -> bool;
}

impl ProviderHealthRef for ProviderHealthRegistry {
    fn is_available(&self, name: &str) -> bool {
        ProviderHealthRegistry::is_available(self, name)
    }
}

fn listed(entry: ProviderExecutionCandidate) -> AvailableProvider {
    AvailableProvider {
        name: entry.name,
        label: entry.label,
        default_model: entry.default_model,
        capabilities: None,
        catalog_updated_at: entry.catalog_updated_at,
        catalog_freshness_score: entry.catalog_freshness_score,
        catalog_stale: entry.catalog_stale,
        official_alignment_score: entry.official_alignment_score,
    }
}

impl ProviderManagerRef for ProviderManager {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(ProviderManager::list_available(self)
            .into_iter()
            .map(listed)
            .collect())
    }

    fn list_execution_candidates(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<Vec<AvailableProvider>, AppError>> {
        Some(
            ProviderManager::list_execution_candidates(self, identity_key)
                .map(|entries| entries.into_iter().map(listed).collect()),
        )
    }

    fn get_provider_capabilities(
        &self,
        name: &str,
        model: Option<&str>,
    ) -> Option<ProviderCapabilities> {
        ProviderManager::get_provider_capabilities(self, name, model)
    }

    fn get_catalog_snapshot(
        &self,
        identity_key: Option<&str>,
    ) -> Option<Result<ProviderCatalogSnapshot, AppError>> {
        Some(ProviderManager::get_catalog_snapshot(self, identity_key))
    }
}

pub(super) struct Candidates {
    pub pool: Vec<AvailableProvider>,
    /// Live paid seats held back while a free seat is live.
    pub held: Vec<AvailableProvider>,
    pub note: Option<String>,
}

impl ProviderRouter {
    pub(super) fn get_available_providers(
        &self,
        identity_key: Option<&str>,
    ) -> Result<Candidates, AppError> {
        let manager = &self.provider_manager;
        let pool = match manager.list_execution_candidates(identity_key) {
            Some(candidates) => self.with_capabilities(candidates?),
            None => self.get_default_available_providers()?,
        };

        // A provider in cooldown must not win the route: the chain would skip it and credit a
        // sibling's work to it. When every candidate cools, the pool is kept whole and the
        // decision says so. Then free seats first.
        let live: Vec<AvailableProvider> = match &self.provider_health {
            Some(health) => pool
                .iter()
                .filter(|entry| health.is_available(&entry.name))
                .cloned()
                .collect(),
            None => pool.clone(),
        };
        if live.is_empty() {
            return Ok(Candidates {
                pool,
                held: Vec::new(),
                note: Some("every candidate is cooling — health gate not applied, the provider chain will report the outage".to_owned()),
            });
        }
        let split = self.free_seats.split(&pool, &live, |entry| Seat {
            name: entry.name.clone(),
            model: Some(entry.default_model.clone()),
        });
        let at = |places: &[usize]| {
            places
                .iter()
                .filter_map(|&i| live.get(i).cloned())
                .collect()
        };
        Ok(Candidates {
            pool: at(&split.chosen),
            held: at(&split.held),
            note: split.note,
        })
    }

    /// Fills in what an entry does not state itself, entry by entry.
    fn with_capabilities(&self, entries: Vec<AvailableProvider>) -> Vec<AvailableProvider> {
        entries
            .into_iter()
            .map(|mut entry| {
                if entry.capabilities.is_none() {
                    entry.capabilities = self
                        .provider_manager
                        .get_provider_capabilities(&entry.name, Some(&entry.default_model));
                }
                entry
            })
            .collect()
    }

    fn get_default_available_providers(&self) -> Result<Vec<AvailableProvider>, AppError> {
        if let Some(described) = self.provider_manager.describe_available() {
            return described;
        }
        // Here what the manager says replaces whatever a listed entry carried.
        Ok(self
            .provider_manager
            .list_available()?
            .into_iter()
            .map(|mut entry| {
                entry.capabilities = self
                    .provider_manager
                    .get_provider_capabilities(&entry.name, Some(&entry.default_model));
                entry
            })
            .collect())
    }

    pub(super) fn get_snapshot(
        &self,
        entry: &AvailableProvider,
        memo: &mut SnapshotMemo,
    ) -> Rc<ProviderIntelligenceSnapshot> {
        let key = format!("{}:{}", entry.name, entry.default_model);
        if let Some(snapshot) = memo.get(&key) {
            return snapshot.clone();
        }
        let asked = match entry.capabilities {
            Some(_) => None,
            None => self
                .provider_manager
                .get_provider_capabilities(&entry.name, Some(&entry.default_model)),
        };
        // The blended profile drives workload scoring when there is evidence.
        let profile = self
            .dynamic_profiles
            .as_ref()
            .and_then(|store| store.get_blended_profile(&entry.name, Some(&entry.default_model)));
        let snapshot = Rc::new(get_provider_intelligence_snapshot(
            &entry.name,
            Some(&entry.default_model),
            self.model_intelligence.as_deref(),
            entry
                .capabilities
                .as_ref()
                .or(asked.as_ref())
                .map(CapabilityView::Full),
            Some(&entry.label),
            profile.as_ref(),
        ));
        memo.insert(key, snapshot.clone());
        snapshot
    }
}

pub(super) fn normalize_context_window(tokens: f64) -> f64 {
    js_min(log10(js_max(tokens, 4_000.0)) / log10(1_000_000.0), 1.0)
}

#[cfg(test)]
mod tests {
    use super::normalize_context_window;

    /// `Math.min(Math.log10(Math.max(tokens, 4_000)) / Math.log10(1_000_000), 1.0)` in Node
    /// 26.15.0.
    #[test]
    fn a_context_window_weighs_what_node_makes_of_it() {
        for (tokens, weight) in [
            (0.0, 0.6003433318879937),
            (4000.0, 0.6003433318879937),
            (4001.0, 0.6003614252298329),
            (4720.0, 0.6123236664390147),
            (5427.0, 0.6224266369299127),
            (7101.0, 0.6418865854414576),
            (8192.0, 0.6522316572719592),
            (32768.0, 0.752574989159953),
            (128000.0, 0.8512016616079782),
            (131072.0, 0.8529183210479467),
            (200000.0, 0.8835049992773302),
            (262144.0, 0.9030899869919436),
            (1048576.0, 1.0),
            (f64::INFINITY, 1.0),
        ] {
            assert_eq!(normalize_context_window(tokens), weight, "{tokens}");
        }
        assert!(normalize_context_window(f64::NAN).is_nan());
    }
}
