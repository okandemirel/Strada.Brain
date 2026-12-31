//! `agent-core/routing/provider-router.ts`: each available provider is scored against a task by
//! the preset's weights and what is known of the provider.

mod candidate_pool;
mod history;
mod reason;
mod scoreboard;
mod scoring;
mod signals;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTrace, PhaseOutcome, PhaseScore, ProviderRoutingDecision,
    RoutingCatalogState, RoutingDecision, RoutingPreset, RoutingWeights, TaskClassification,
};
use sb_js::{to_lower_case, trim};
use sb_providers::agent_core::routing::free_seats_first::FreeSeatsFirst;
use sb_providers::agents::providers::dynamic_behavioral_profiles::{
    DynamicBehavioralProfileStore, DynamicProfileSnapshot, ModelWorkloadRanking,
};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_knowledge::{
    ModelIntelligenceLookup, ProviderIntelligenceSnapshot,
};

pub use candidate_pool::{AvailableProvider, ProviderHealthRef, ProviderManagerRef};

use super::routing_presets::routing_preset;
use super::trajectory_phase_signal_retriever::PhaseSignals;
use crate::math::js_min;

/// The bound of the decision, trace and outcome buffers and of the per-identity map.
const MAX_DECISIONS: usize = 100;
const PHASE_SCORE_NEUTRAL: f64 = 0.5;

#[derive(Default)]
pub struct ProviderRouterOptions {
    pub model_intelligence: Option<Rc<dyn ModelIntelligenceLookup>>,
    pub trajectory_phase_signal_retriever: Option<Rc<dyn PhaseSignals>>,
    /// Profiles blended from telemetry.
    pub dynamic_profiles: Option<Rc<DynamicBehavioralProfileStore>>,
    /// ROUTING_PHASE_SWITCHING; on if not said.
    pub phase_switching: Option<bool>,
    /// Providers in cooldown are dropped from the candidate pool.
    pub provider_health: Option<Rc<dyn ProviderHealthRef>>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ResolveOptions<'a> {
    pub identity_key: Option<&'a str>,
    pub task_description: Option<&'a str>,
    pub project_world_fingerprint: Option<&'a str>,
}

/// The snapshots made while one decision is taken, by `name:defaultModel`.
type SnapshotMemo = HashMap<String, Rc<ProviderIntelligenceSnapshot>>;

/// The tier router as the provider router delegates to it (`TierRouterRef`).
pub trait TierRouterRef {
    /// The provider and model of a tier.
    fn tier_provider(
        &self,
        tier: sb_contracts::config::subsystem_config_types::ModelTier,
    ) -> Result<(String, String), AppError>;
    fn escalation_tier(
        &self,
        tier: sb_contracts::config::subsystem_config_types::ModelTier,
    ) -> Option<sb_contracts::config::subsystem_config_types::ModelTier>;
    fn type_effective_tier(
        &self,
        r#type: &str,
        default_tier: sb_contracts::config::subsystem_config_types::ModelTier,
    ) -> sb_contracts::config::subsystem_config_types::ModelTier;
}

pub struct ProviderRouter {
    /// Set by the delegation stage.
    tier_router: RefCell<Option<Rc<dyn TierRouterRef>>>,
    weights: Cell<RoutingWeights>,
    preset: Cell<RoutingPreset>,
    decisions: RefCell<VecDeque<RoutingDecision>>,
    execution_traces: RefCell<VecDeque<ExecutionTrace>>,
    phase_outcomes: RefCell<VecDeque<PhaseOutcome>>,
    /// The last executing provider by identity, so that chats do not colour each other's
    /// diversity; the empty key holds the identity-less one. Oldest first.
    last_executing_provider: RefCell<Vec<(String, String)>>,
    provider_manager: Rc<dyn ProviderManagerRef>,
    model_intelligence: Option<Rc<dyn ModelIntelligenceLookup>>,
    trajectory_phase_signal_retriever: Option<Rc<dyn PhaseSignals>>,
    dynamic_profiles: Option<Rc<DynamicBehavioralProfileStore>>,
    phase_switching: bool,
    provider_health: Option<Rc<dyn ProviderHealthRef>>,
    free_seats: FreeSeatsFirst,
}

impl ProviderRouter {
    pub fn new(
        provider_manager: Rc<dyn ProviderManagerRef>,
        preset: RoutingPreset,
        options: ProviderRouterOptions,
    ) -> Self {
        Self {
            tier_router: RefCell::default(),
            weights: Cell::new(routing_preset(preset)),
            preset: Cell::new(preset),
            decisions: RefCell::default(),
            execution_traces: RefCell::default(),
            phase_outcomes: RefCell::default(),
            last_executing_provider: RefCell::default(),
            provider_manager,
            model_intelligence: options.model_intelligence,
            trajectory_phase_signal_retriever: options.trajectory_phase_signal_retriever,
            dynamic_profiles: options.dynamic_profiles,
            phase_switching: options.phase_switching.unwrap_or(true),
            provider_health: options.provider_health,
            free_seats: FreeSeatsFirst::new("provider-router"),
        }
    }

    pub fn set_tier_router(&self, router: Rc<dyn TierRouterRef>) {
        *self.tier_router.borrow_mut() = Some(router);
    }

    /// `None` when no tier router is wired.
    pub fn resolve_for_tier(
        &self,
        tier: sb_contracts::config::subsystem_config_types::ModelTier,
    ) -> Result<Option<(String, String)>, AppError> {
        let router = self.tier_router.borrow().clone();
        router.map(|router| router.tier_provider(tier)).transpose()
    }

    /// The next tier up; `None` at the top or with no tier router.
    pub fn get_escalation_tier(
        &self,
        tier: sb_contracts::config::subsystem_config_types::ModelTier,
    ) -> Option<sb_contracts::config::subsystem_config_types::ModelTier> {
        let router = self.tier_router.borrow().clone();
        router.and_then(|router| router.escalation_tier(tier))
    }

    /// `default_tier` with no tier router.
    pub fn get_type_effective_tier(
        &self,
        r#type: &str,
        default_tier: sb_contracts::config::subsystem_config_types::ModelTier,
    ) -> sb_contracts::config::subsystem_config_types::ModelTier {
        let router = self.tier_router.borrow().clone();
        router.map_or(default_tier, |router| {
            router.type_effective_tier(r#type, default_tier)
        })
    }

    /// The best provider for a task. In the reflecting phase diversity weighs more, to prefer
    /// another provider than the last one.
    pub fn resolve(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        options: &ResolveOptions<'_>,
    ) -> Result<RoutingDecision, AppError> {
        let candidates = self.get_available_providers(options.identity_key)?;
        let available = &candidates.pool;
        let with_health_note = |reason: String| match &candidates.note {
            Some(note) => format!("{reason}; {note}"),
            None => reason,
        };
        let identity_key = options.identity_key.map(str::to_owned);

        // A single provider needs no scoring.
        let Some(first) = available.first().filter(|_| available.len() > 1) else {
            let decision = RoutingDecision {
                provider: available
                    .first()
                    .map_or_else(|| "unknown".to_owned(), |entry| entry.name.clone()),
                model: None,
                reason: with_health_note("only available provider".to_owned()),
                task,
                timestamp: crate::host::date_now(),
                identity_key,
                shared: None,
                catalog_signal: None,
                replay_signal: None,
            };
            self.record_decision(decision.clone());
            return Ok(decision);
        };

        let signals = self.get_trajectory_signals_for_task(phase, options)?;

        let mut weights = self.weights.get();
        if self.phase_switching && phase == Some("reflecting") {
            weights = boosted_diversity(weights);
        }

        let mut best = first;
        let mut best_score = f64::NEG_INFINITY;
        let mut best_reason = String::new();
        let mut memo = SnapshotMemo::new();
        let scoring = scoring::Scoring {
            weights,
            task,
            phase,
            identity_key: options.identity_key,
            signals: signals.as_ref(),
        };
        for entry in available {
            let score = self.score_provider(entry, available, &scoring, &mut memo);
            if score > best_score {
                best_score = score;
                best = entry;
                best_reason = self.build_reason(entry, &scoring, &mut memo);
            }
        }

        let decision = RoutingDecision {
            provider: best.name.clone(),
            model: None,
            reason: with_health_note(best_reason),
            task,
            timestamp: crate::host::date_now(),
            identity_key,
            shared: None,
            catalog_signal: signals::to_routing_catalog_signal(best),
            replay_signal: signals::to_routing_replay_signal(&best.name, phase, signals.as_ref()),
        };

        self.record_decision(decision.clone());
        // Delete and set again, so that the map is bounded least recently used first.
        let scope = options.identity_key.unwrap_or_default();
        let mut last = self.last_executing_provider.borrow_mut();
        last.retain(|(key, _)| key != scope);
        last.push((scope.to_owned(), best.name.clone()));
        if last.len() > MAX_DECISIONS {
            last.remove(0);
        }
        Ok(decision)
    }

    /// Every available provider, best first, for a fallback chain. Nothing is recorded.
    pub fn resolve_ranked(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        options: &ResolveOptions<'_>,
    ) -> Result<Vec<String>, AppError> {
        let candidates = self.get_available_providers(options.identity_key)?;
        let (available, held) = (&candidates.pool, &candidates.held);
        if available.len() + held.len() <= 1 {
            return Ok(available
                .iter()
                .chain(held)
                .map(|entry| entry.name.clone())
                .collect());
        }

        let signals = self.get_trajectory_signals_for_task(phase, options)?;

        let mut weights = self.weights.get();
        if phase == Some("reflecting") {
            weights = boosted_diversity(weights);
        }
        let scoring = scoring::Scoring {
            weights,
            task,
            phase,
            identity_key: options.identity_key,
            signals: signals.as_ref(),
        };
        let mut memo = SnapshotMemo::new();
        // Ranked within each group: held paid seats end the chain, as its backup.
        let mut names = self.rank(available, &scoring, &mut memo);
        names.extend(self.rank(held, &scoring, &mut memo));
        Ok(names)
    }

    fn rank(
        &self,
        group: &[AvailableProvider],
        scoring: &scoring::Scoring<'_>,
        memo: &mut SnapshotMemo,
    ) -> Vec<String> {
        let mut scored: Vec<(String, f64)> = group
            .iter()
            .map(|entry| {
                (
                    entry.name.clone(),
                    self.score_provider(entry, group, scoring, memo),
                )
            })
            .collect();
        sb_js::sort_by(&mut scored, |a: &(String, f64), b| b.1 - a.1);
        scored.into_iter().map(|(name, _)| name).collect()
    }

    /// [`Self::resolve`], with the catalog state that informed the choice.
    pub fn resolve_with_catalog(
        &self,
        task: TaskClassification,
        phase: Option<&str>,
        options: &ResolveOptions<'_>,
    ) -> Result<ProviderRoutingDecision, AppError> {
        let decision = self.resolve(task, phase, options)?;
        let catalog = self
            .provider_manager
            .get_catalog_snapshot(options.identity_key)
            .transpose()?;
        let named = |name: &str| to_lower_case(trim(name));
        let wanted = named(&decision.provider);
        let provider = catalog.as_ref().and_then(|catalog| {
            catalog
                .providers
                .iter()
                .find(|entry| named(&entry.name) == wanted)
        });

        // On a catalog miss, the provider's real default model, never its name as a model.
        let fallback_default_model = self
            .provider_manager
            .list_available()?
            .into_iter()
            .find(|entry| named(&entry.name) == wanted)
            .map(|entry| entry.default_model);

        let health = catalog.as_ref().map(|catalog| catalog.health);
        Ok(ProviderRoutingDecision {
            model: provider
                .map(|entry| entry.model.clone())
                .or(fallback_default_model)
                .unwrap_or_else(|| decision.provider.clone()),
            provider: decision.provider,
            reason: decision.reason,
            timestamp: decision.timestamp,
            assignment_version: catalog.as_ref().map_or(0.0, |c| c.assignment_version),
            catalog: RoutingCatalogState {
                stale: provider
                    .and_then(|p| p.catalog_stale)
                    .or_else(|| catalog.as_ref().map(|c| c.stale))
                    .unwrap_or(false),
                degraded: catalog.as_ref().is_some_and(|c| c.degraded),
                freshness_score: provider
                    .and_then(|p| p.catalog_freshness_score)
                    .or_else(|| health.map(|h| h.freshness_score))
                    .unwrap_or(PHASE_SCORE_NEUTRAL),
                alignment_score: provider
                    .and_then(|p| p.official_alignment_score)
                    .or_else(|| health.map(|h| h.alignment_score))
                    .unwrap_or(PHASE_SCORE_NEUTRAL),
                updated_at: provider
                    .and_then(|p| p.catalog_updated_at)
                    .or_else(|| health.and_then(|h| h.updated_at)),
            },
        })
    }

    /// The first `n` rows of the scoreboard.
    pub fn get_phase_scoreboard(&self, n: f64, identity_key: Option<&str>) -> Vec<PhaseScore> {
        let mut scores = self.compute_phase_scores(identity_key);
        scores.truncate(history::slice_index(n, scores.len()));
        scores
    }

    /// Models ranked for a workload from the blended profiles, best first; empty without a
    /// store. `live_models` prunes de-supported ones.
    pub fn get_dynamic_model_rankings(
        &self,
        workload: WorkloadType,
        live_models: Option<&HashMap<String, std::collections::HashSet<String>>>,
    ) -> Vec<ModelWorkloadRanking> {
        self.dynamic_profiles
            .as_ref()
            .map(|store| store.rank_models_for_workload(workload, live_models))
            .unwrap_or_default()
    }

    pub fn get_dynamic_profile_snapshots(&self) -> Vec<DynamicProfileSnapshot> {
        self.dynamic_profiles
            .as_ref()
            .map(|store| store.get_all_snapshots())
            .unwrap_or_default()
    }

    pub fn set_preset(&self, preset: RoutingPreset) {
        self.weights.set(routing_preset(preset));
        self.preset.set(preset);
    }

    pub fn get_preset(&self) -> &'static str {
        self.preset.get().as_str()
    }

    pub fn get_weights(&self) -> RoutingWeights {
        self.weights.get()
    }
}

fn boosted_diversity(weights: RoutingWeights) -> RoutingWeights {
    RoutingWeights {
        diversity_weight: js_min(weights.diversity_weight + 0.4, 1.0),
        ..weights
    }
}

/// `normalizeExecutionPhase`.
fn normalize_execution_phase(phase: Option<&str>) -> Option<ExecutionPhase> {
    phase.and_then(ExecutionPhase::parse)
}
