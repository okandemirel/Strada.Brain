//! `agents/providers/dynamic-behavioral-profiles.ts`: the learned layer over the static
//! baseline profiles, fed by phase outcomes.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTraceSource, PhaseOutcome, PhaseOutcomeStatus, TaskCriticality,
    TaskType, VerifierDecision,
};
use sb_js::number::round;
use sb_js::{JsString, sort_by, trim};
use sb_rt::Task;

use super::js_value::{max, min};
use super::ordered::Map;
use super::provider_behavioral_profiles::{
    ALL_DIMENSIONS, BehavioralDimension, BehavioralProfile, WorkloadType, get_baseline_profile,
    lower_trimmed, workload_dimension_weights,
};
use super::provider_identity::is_chain_name;

/// How many observations it takes for evidence to equal the static baseline.
pub const PROFILE_PRIOR_WEIGHT: f64 = 4.0;
/// Saturation cap on the effective sample count per dimension.
pub const MAX_EFFECTIVE_SAMPLES: f64 = 30.0;
/// Used when a baseline profile is missing for a provider.
const NEUTRAL_SCORE: f64 = 0.5;

fn clamp01(value: f64) -> f64 {
    max(0.0, min(1.0, value))
}

/// A single observation of one dimension, in [0,1] with a confidence weight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DimensionObservation {
    pub dimension: BehavioralDimension,
    pub value: f64,
    pub weight: f64,
}

fn status_quality(status: PhaseOutcomeStatus) -> f64 {
    match status {
        PhaseOutcomeStatus::Approved => 1.0,
        PhaseOutcomeStatus::Continued => 0.65,
        PhaseOutcomeStatus::Replanned => 0.3,
        PhaseOutcomeStatus::Blocked => 0.12,
        PhaseOutcomeStatus::Failed => 0.0,
    }
}

/// Only the dimensions the telemetry informs are emitted; the rest stay with the prior.
pub fn outcome_to_dimension_observations(outcome: &PhaseOutcome) -> Vec<DimensionObservation> {
    use BehavioralDimension as D;
    let mut obs = Vec::new();
    let base = status_quality(outcome.status);
    let t = outcome.telemetry.as_ref();
    let decision = t.and_then(|t| t.verifier_decision);
    let phase = outcome.phase;
    let task_type = outcome.task.r#type;
    let critical = matches!(
        outcome.task.criticality,
        TaskCriticality::High | TaskCriticality::Critical
    );
    // Critical-task outcomes are stronger evidence than trivial ones.
    let base_weight = if critical { 1.3 } else { 1.0 };
    let mut push = |dimension, value, weight| {
        obs.push(DimensionObservation {
            dimension,
            value,
            weight,
        });
    };

    let mut v = base;
    if decision == Some(VerifierDecision::Approve) {
        v = max(v, 0.9);
    } else if decision == Some(VerifierDecision::Replan) {
        v = min(v, 0.3);
    }
    push(D::ToolCallReliability, clamp01(v), base_weight);

    let retries = t.and_then(|t| t.retry_count).unwrap_or(0.0);
    let rollbacks = t.and_then(|t| t.rollback_depth).unwrap_or(0.0);
    let pressure = retries + rollbacks;
    if pressure > 0.0 {
        push(
            D::ErrorRecovery,
            clamp01(base),
            base_weight * min(1.0 + pressure * 0.25, 2.0),
        );
    }

    let verdict = t.and_then(|t| t.phase_verdict_score).map(clamp01);

    let planning = phase == ExecutionPhase::Planning;
    if planning
        || phase.as_str() == "replanning"
        || phase.as_str() == "synthesis"
        || phase.as_str().ends_with("-review")
        || matches!(task_type, TaskType::Analysis | TaskType::Debugging)
    {
        push(
            D::ComplexReasoning,
            verdict.unwrap_or_else(|| clamp01(base)),
            base_weight,
        );
    }

    if planning || task_type == TaskType::Planning {
        push(
            D::DeepPlanning,
            verdict.unwrap_or_else(|| clamp01(base)),
            base_weight,
        );
    }

    if planning || phase.as_str() == "clarification-review" {
        let mut v = base;
        if decision == Some(VerifierDecision::Replan) {
            v = min(v, 0.25);
        } else if decision == Some(VerifierDecision::Approve) {
            v = max(v, 0.85);
        }
        push(D::IntentUnderstanding, clamp01(v), base_weight);
    }

    if matches!(task_type, TaskType::CodeGeneration | TaskType::Refactoring) {
        push(
            D::CodeRefactoring,
            verdict.unwrap_or_else(|| clamp01(base)),
            base_weight,
        );
    }

    obs
}

#[derive(Clone, Copy, Debug)]
struct DimensionStat {
    ema: f64,
    samples: f64,
}

/// One (key, dimension) accumulator, as persisted.
#[derive(Clone, Debug, PartialEq)]
pub struct ProfileAccumulatorRow {
    /// `provider` or `provider::model`.
    pub key: String,
    pub dimension: String,
    pub ema: f64,
    pub samples: f64,
    pub updated_at: f64,
    /// Total outcomes folded into this row's key; rows written before it existed have none.
    pub observations: Option<f64>,
}

/// The persistence boundary.
pub trait ProfilePersist {
    fn load(&self) -> Task<Result<Vec<ProfileAccumulatorRow>, AppError>>;
    fn save(&self, rows: Vec<ProfileAccumulatorRow>) -> Task<Result<(), AppError>>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct DynamicProfileSnapshot {
    pub key: String,
    pub provider: String,
    /// `None` for a provider-level aggregate.
    pub model: Option<String>,
    /// The blended dimension scores, in the order of the dimensions.
    pub scores: Vec<(BehavioralDimension, f64)>,
    pub confidence: Vec<(BehavioralDimension, f64)>,
    pub observation_count: f64,
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelWorkloadRanking {
    pub provider: String,
    pub model: Option<String>,
    pub key: String,
    pub score: f64,
    pub confidence: f64,
    pub drift: f64,
    pub observation_count: f64,
}

const KEY_SEP: &str = "::";

fn make_key(provider: &str, model: Option<&str>) -> String {
    let p = lower_trimmed(provider);
    match model {
        Some(model) if !model.is_empty() => format!("{p}{KEY_SEP}{}", trim(model)),
        _ => p,
    }
}

fn split_key(key: &str) -> (&str, Option<&str>) {
    match key.split_once(KEY_SEP) {
        Some((provider, model)) => (provider, Some(model)),
        None => (key, None),
    }
}

#[derive(Default)]
struct State {
    /// key → (dimension → stat).
    stats: Map<String, Map<BehavioralDimension, DimensionStat>>,
    /// key → total observations folded in.
    counts: HashMap<String, f64>,
    /// key → latest outcome timestamp.
    last_seen: HashMap<String, f64>,
}

impl State {
    fn count(&self, key: &str) -> f64 {
        self.counts.get(key).copied().unwrap_or(0.0)
    }

    fn seen(&self, key: &str) -> f64 {
        self.last_seen.get(key).copied().unwrap_or(0.0)
    }

    fn stats_for(&mut self, key: &str) -> Map<BehavioralDimension, DimensionStat> {
        match self.stats.get(key) {
            Some(by_dim) => by_dim.clone(),
            None => {
                self.stats.set(key.to_owned(), Map::default());
                Map::default()
            }
        }
    }

    /// Model-level evidence wins, else provider-level.
    fn stat_for(
        &self,
        dim: BehavioralDimension,
        provider_key: &str,
        model_key: Option<&str>,
    ) -> Option<DimensionStat> {
        model_key
            .and_then(|key| self.stats.get(key)?.get(&dim))
            .or_else(|| self.stats.get(provider_key)?.get(&dim))
            .copied()
    }
}

/// Construct once, feed it every phase outcome, read blended profiles from it.
pub struct DynamicBehavioralProfileStore {
    state: RefCell<State>,
    dirty: Cell<bool>,
    persist: Option<Rc<dyn ProfilePersist>>,
    prior_weight: f64,
    max_samples: f64,
}

impl DynamicBehavioralProfileStore {
    pub fn new(persist: Option<Rc<dyn ProfilePersist>>) -> Self {
        Self::with_tuning(persist, PROFILE_PRIOR_WEIGHT, MAX_EFFECTIVE_SAMPLES)
    }

    pub fn with_tuning(
        persist: Option<Rc<dyn ProfilePersist>>,
        prior_weight: f64,
        max_samples: f64,
    ) -> Self {
        Self {
            state: RefCell::default(),
            dirty: Cell::new(false),
            persist,
            prior_weight,
            max_samples,
        }
    }

    /// Loads persisted accumulators (once at boot). Never fails.
    pub async fn initialize(&self) {
        let Some(persist) = &self.persist else { return };
        // A failed load leaves the store in memory only.
        let Ok(rows) = persist.load().await else {
            return;
        };
        let mut state = self.state.borrow_mut();
        for row in rows {
            // Rows filed under a chain name before it was refused (ingest) stay out.
            let Some(dim) = BehavioralDimension::parse(&row.dimension) else {
                continue;
            };
            if is_chain_name(Some(&row.key)) {
                continue;
            }
            let mut by_dim = state.stats_for(&row.key);
            by_dim.set(
                dim,
                DimensionStat {
                    ema: clamp01(row.ema),
                    samples: max(0.0, min(row.samples, self.max_samples)),
                },
            );
            state.stats.set(row.key.clone(), by_dim);
            if row.updated_at > state.seen(&row.key) {
                state.last_seen.insert(row.key.clone(), row.updated_at);
            }
            // The count is per key and repeated on each dimension row; take the max.
            let observations = row
                .observations
                .filter(|n| n.is_finite())
                .map_or(0.0, |n| max(0.0, n));
            if observations > state.count(&row.key) {
                state.counts.insert(row.key, observations);
            }
        }
    }

    /// Folds one outcome into the provider-level and model-level accumulators.
    pub fn ingest(&self, outcome: &PhaseOutcome) {
        // A shell review's status says what it thought of someone's command, not how
        // well it reviewed.
        if outcome.provider.is_empty()
            || is_chain_name(Some(&outcome.provider))
            || outcome.source == ExecutionTraceSource::ShellReview
        {
            return;
        }
        let observations = outcome_to_dimension_observations(outcome);
        if observations.is_empty() {
            return;
        }
        let ts = outcome.timestamp;

        let mut keys = vec![make_key(&outcome.provider, None)];
        if let Some(model) = outcome.model.as_deref().filter(|m| !m.is_empty()) {
            keys.push(make_key(&outcome.provider, Some(model)));
        }

        let mut state = self.state.borrow_mut();
        for key in keys {
            let mut by_dim = state.stats_for(&key);
            for o in &observations {
                let mut stat = by_dim.get(&o.dimension).copied().unwrap_or(DimensionStat {
                    ema: o.value,
                    samples: 0.0,
                });
                // EMA with a floor on alpha (samples saturate).
                let effective = min(stat.samples, self.max_samples);
                let alpha = o.weight / (effective + o.weight);
                stat.ema = clamp01(stat.ema + alpha * (o.value - stat.ema));
                stat.samples = min(stat.samples + o.weight, self.max_samples);
                by_dim.set(o.dimension, stat);
            }
            state.stats.set(key.clone(), by_dim);
            let count = state.count(&key) + 1.0;
            state.counts.insert(key.clone(), count);
            if ts > state.seen(&key) {
                state.last_seen.insert(key, ts);
            }
        }
        self.dirty.set(true);
    }

    /// The blended profile for a provider or one of its models; `None` when there is neither
    /// a baseline nor any evidence.
    pub fn get_blended_profile(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> Option<BehavioralProfile> {
        let baseline = get_baseline_profile(provider);
        let provider_key = make_key(provider, None);
        let model_key = model
            .filter(|m| !m.is_empty())
            .map(|m| make_key(provider, Some(m)));
        let state = self.state.borrow();
        let has_evidence = state.stats.get(&provider_key).is_some()
            || model_key
                .as_ref()
                .is_some_and(|key| state.stats.get(key).is_some());
        if baseline.is_none() && !has_evidence {
            return None;
        }

        let scores = ALL_DIMENSIONS.map(|dim| {
            let prior = baseline.as_ref().map_or(NEUTRAL_SCORE, |b| b.score(dim));
            match state.stat_for(dim, &provider_key, model_key.as_deref()) {
                Some(stat) if stat.samples <= 0.0 => prior,
                Some(stat) => clamp01(
                    (self.prior_weight * prior + stat.samples * stat.ema)
                        / (self.prior_weight + stat.samples),
                ),
                None => prior,
            }
        });

        let key = model_key.as_deref().unwrap_or(&provider_key);
        let updated_at = state
            .last_seen
            .get(key)
            .copied()
            .or_else(|| baseline.as_ref().map(|b| b.updated_at))
            .unwrap_or(0.0);
        Some(BehavioralProfile::new(
            JsString::from(lower_trimmed(provider).as_str()),
            scores,
            baseline.map(|b| b.best_workloads).unwrap_or_default(),
            updated_at,
        ))
    }

    /// samples / (samples + prior), for the dimensions that have evidence.
    fn confidence_for(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> Vec<(BehavioralDimension, f64)> {
        let provider_key = make_key(provider, None);
        let model_key = model
            .filter(|m| !m.is_empty())
            .map(|m| make_key(provider, Some(m)));
        let state = self.state.borrow();
        ALL_DIMENSIONS
            .into_iter()
            .filter_map(|dim| {
                let stat = state.stat_for(dim, &provider_key, model_key.as_deref())?;
                (stat.samples > 0.0)
                    .then(|| (dim, stat.samples / (stat.samples + self.prior_weight)))
            })
            .collect()
    }

    pub fn get_snapshot(
        &self,
        provider: &str,
        model: Option<&str>,
    ) -> Option<DynamicProfileSnapshot> {
        let blended = self.get_blended_profile(provider, model)?;
        let key = make_key(provider, model);
        let confidence = self.confidence_for(provider, model);
        let state = self.state.borrow();
        Some(DynamicProfileSnapshot {
            provider: lower_trimmed(provider),
            model: model.map(str::to_owned),
            scores: blended.scores().collect(),
            confidence,
            observation_count: state.count(&key),
            updated_at: state.seen(&key),
            key,
        })
    }

    fn keys(&self) -> Vec<String> {
        let state = self.state.borrow();
        state.stats.iter().map(|(k, _)| k.clone()).collect()
    }

    pub fn get_all_snapshots(&self) -> Vec<DynamicProfileSnapshot> {
        self.keys()
            .iter()
            .filter_map(|key| {
                let (provider, model) = split_key(key);
                self.get_snapshot(provider, model)
            })
            .collect()
    }

    /// Ranks what was observed for a workload, best first. With `live_models`, a model that
    /// is not in its provider's non-empty set is left out.
    pub fn rank_models_for_workload(
        &self,
        workload: WorkloadType,
        live_models: Option<&HashMap<String, HashSet<String>>>,
    ) -> Vec<ModelWorkloadRanking> {
        let weights = workload_dimension_weights(workload);
        let mut rankings = Vec::new();
        for key in self.keys() {
            let (provider, model) = split_key(&key);
            if let (Some(model), Some(live_models)) = (model.filter(|m| !m.is_empty()), live_models)
                && let Some(live) = live_models.get(&lower_trimmed(provider))
                && !live.is_empty()
                && !live.contains(model)
            {
                continue;
            }
            let Some(blended) = self.get_blended_profile(provider, model) else {
                continue;
            };
            let baseline = get_baseline_profile(provider);
            let conf = self.confidence_for(provider, model);

            let mut score = 0.0;
            let mut prior_score = 0.0;
            let mut weighted_confidence = 0.0;
            for &(dim, w) in weights {
                score += blended.score(dim) * w;
                prior_score += baseline.as_ref().map_or(NEUTRAL_SCORE, |b| b.score(dim)) * w;
                weighted_confidence +=
                    conf.iter().find(|(d, _)| *d == dim).map_or(0.0, |c| c.1) * w;
            }
            rankings.push(ModelWorkloadRanking {
                provider: provider.to_owned(),
                model: model.map(str::to_owned),
                score: round(score * 1000.0) / 1000.0,
                confidence: round(weighted_confidence * 1000.0) / 1000.0,
                drift: round((score - prior_score) * 1000.0) / 1000.0,
                observation_count: self.state.borrow().count(&key),
                key: key.clone(),
            });
        }

        sort_by(&mut rankings, |a, b| b.score - a.score);
        rankings
    }

    pub fn to_rows(&self) -> Vec<ProfileAccumulatorRow> {
        let state = self.state.borrow();
        let mut rows = Vec::new();
        for (key, by_dim) in state.stats.iter() {
            for (dim, stat) in by_dim.iter() {
                rows.push(ProfileAccumulatorRow {
                    key: key.clone(),
                    dimension: dim.as_str().to_owned(),
                    ema: stat.ema,
                    samples: stat.samples,
                    updated_at: state.seen(key),
                    observations: Some(state.count(key)),
                });
            }
        }
        rows
    }

    /// Flushes through the persistence boundary. Never fails.
    pub async fn flush(&self) {
        let Some(persist) = &self.persist else { return };
        if !self.dirty.get() {
            return;
        }
        // A failed save keeps the dirty flag; a later flush may succeed.
        if persist.save(self.to_rows()).await.is_ok() {
            self.dirty.set(false);
        }
    }
}
