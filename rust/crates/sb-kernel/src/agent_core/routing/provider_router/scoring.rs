//! How well a provider fits a task, from 0 to 1 per factor, and the biases on top.

use std::collections::HashMap;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, RoutingWeights, TaskClassification, TaskType,
};
use sb_js::to_lower_case;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_knowledge::{
    ProviderIntelligenceSnapshot, ProviderWorkload,
};
use sb_providers::agents::providers::selection::model_verdicts::task_type_to_workload;

use super::candidate_pool::normalize_context_window;
use super::signals::Signals;
use super::{
    AvailableProvider, PHASE_SCORE_NEUTRAL, ProviderRouter, SnapshotMemo, normalize_execution_phase,
};
use crate::math::{js_max, js_min};

const PHASE_SCORE_BIAS_WEIGHT: f64 = 0.18;
const TRAJECTORY_SIGNAL_BIAS_WEIGHT: f64 = 0.12;
const CATALOG_FRESHNESS_WEIGHT: f64 = 0.08;
const OFFICIAL_ALIGNMENT_WEIGHT: f64 = 0.1;

/// What every provider of one decision is scored against.
pub(super) struct Scoring<'a> {
    pub weights: RoutingWeights,
    pub task: TaskClassification,
    pub phase: Option<&'a str>,
    pub identity_key: Option<&'a str>,
    pub signals: Option<&'a Signals>,
}

pub(super) fn get_workload(task: TaskType) -> ProviderWorkload {
    match task_type_to_workload(task) {
        WorkloadType::Planning => ProviderWorkload::Planning,
        WorkloadType::Implementation => ProviderWorkload::Implementation,
        WorkloadType::Review => ProviderWorkload::Review,
        WorkloadType::Analysis => ProviderWorkload::Analysis,
        WorkloadType::Coordination => ProviderWorkload::Coordination,
        WorkloadType::Debugging => ProviderWorkload::Debugging,
    }
}

/// The input and output price together, where either is known.
fn price(snapshot: &ProviderIntelligenceSnapshot) -> Option<f64> {
    let input = snapshot.economics.input_price_per_million;
    let output = snapshot.economics.output_price_per_million;
    (input.is_some() || output.is_some()).then(|| input.unwrap_or(0.0) + output.unwrap_or(0.0))
}

fn lower_tags(snapshot: &ProviderIntelligenceSnapshot) -> Vec<String> {
    snapshot
        .feature_tags
        .iter()
        .map(|tag| to_lower_case(tag))
        .collect()
}

fn has(tags: &[String], wanted: &[&str]) -> bool {
    tags.iter().any(|tag| wanted.contains(&tag.as_str()))
}

fn number(flag: bool) -> f64 {
    if flag { 1.0 } else { 0.0 }
}

impl ProviderRouter {
    pub(super) fn score_provider(
        &self,
        entry: &AvailableProvider,
        available: &[AvailableProvider],
        scoring: &Scoring<'_>,
        memo: &mut SnapshotMemo,
    ) -> f64 {
        let Scoring {
            weights,
            task,
            phase,
            identity_key,
            signals,
        } = *scoring;
        let cost = self.cost_score(entry, available, memo);
        let capability = self.capability_score(entry, task, memo);
        let speed = self.speed_score(entry, memo);
        let diversity = self.diversity_score(&entry.name, identity_key);
        let adaptive_bias = self.phase_reliability_bias(&entry.name, phase, identity_key);
        let replay_bias = trajectory_phase_bias(&entry.name, phase, signals);
        let sensitivity = get_catalog_sensitivity(task, phase);
        let catalog_freshness_bias = entry.catalog_freshness_score.map_or(0.0, |score| {
            (score - PHASE_SCORE_NEUTRAL) * CATALOG_FRESHNESS_WEIGHT * sensitivity
        });
        let official_alignment_bias = entry.official_alignment_score.map_or(0.0, |score| {
            (score - PHASE_SCORE_NEUTRAL) * OFFICIAL_ALIGNMENT_WEIGHT * sensitivity
        });

        weights.cost_weight * cost
            + weights.capability_weight * capability
            + weights.speed_weight * speed
            + weights.diversity_weight * diversity
            + adaptive_bias
            + replay_bias
            + catalog_freshness_bias
            + official_alignment_bias
    }

    fn get_feature_fit(
        &self,
        entry: &AvailableProvider,
        task: TaskClassification,
        memo: &mut SnapshotMemo,
    ) -> f64 {
        let snapshot = self.get_snapshot(entry, memo);
        let features = lower_tags(&snapshot);
        let search = number(has(&features, &["search", "grounding", "web-search"]));
        let coding = number(has(
            &features,
            &[
                "coding",
                "implementation",
                "agentic-coding",
                "code-execution",
            ],
        ));
        let reviewer = number(has(
            &features,
            &["reviewer", "prompt-caching", "context-caching"],
        ));
        let speed = if has(&features, &["fast-inference", "latency-sensitive"]) {
            1.0
        } else {
            0.5
        };
        let cheapness = self.cost_score(entry, std::slice::from_ref(entry), memo);

        let can = snapshot.capabilities;
        let thinking = number(can.supports_thinking);
        let tools = number(can.supports_tool_calling);
        match task.r#type {
            TaskType::Planning => (thinking + search + reviewer) / 3.0,
            TaskType::CodeGeneration | TaskType::Refactoring => (tools + coding + speed) / 3.0,
            TaskType::CodeReview => (thinking + reviewer + tools) / 3.0,
            TaskType::Analysis => (search + number(can.supports_vision) + thinking) / 3.0,
            TaskType::Debugging | TaskType::DestructiveOperation => {
                (thinking + tools + coding) / 3.0
            }
            TaskType::SimpleQuestion => (speed + cheapness + number(can.supports_streaming)) / 3.0,
            TaskType::Conversational => 0.5,
        }
    }

    /// Cheaper is higher, by live model pricing where there is one.
    fn cost_score(
        &self,
        entry: &AvailableProvider,
        available: &[AvailableProvider],
        memo: &mut SnapshotMemo,
    ) -> f64 {
        let priced: Vec<f64> = available
            .iter()
            .map(|provider| self.get_snapshot(provider, memo))
            .collect::<Vec<_>>()
            .iter()
            .filter_map(|snapshot| price(snapshot))
            .collect();

        let snapshot = self.get_snapshot(entry, memo);
        if let Some(total) = price(&snapshot)
            && priced.len() >= 2
        {
            let min = priced.iter().copied().fold(f64::INFINITY, js_min);
            let max = priced.iter().copied().fold(f64::NEG_INFINITY, js_max);
            if min == max {
                return 1.0;
            }
            return js_max(0.0, 1.0 - (total - min) / (max - min));
        }

        let features = lower_tags(&snapshot);
        if has(&features, &["local-inference", "privacy", "offline"]) {
            return 1.0;
        }
        if has(&features, &["cost-efficient", "cost-aware"]) {
            return 0.8;
        }
        0.5
    }

    /// Workload fit, context window and task-specific features.
    fn capability_score(
        &self,
        entry: &AvailableProvider,
        task: TaskClassification,
        memo: &mut SnapshotMemo,
    ) -> f64 {
        let snapshot = self.get_snapshot(entry, memo);
        let workload_score = snapshot.workload_score(get_workload(task.r#type));
        let context_score = normalize_context_window(snapshot.context_window);
        let feature_fit = self.get_feature_fit(entry, task, memo);

        workload_score * 0.6 + context_score * 0.25 + feature_fit * 0.15
    }

    /// Faster is higher. The tags are compared as they are.
    fn speed_score(&self, entry: &AvailableProvider, memo: &mut SnapshotMemo) -> f64 {
        let snapshot = self.get_snapshot(entry, memo);
        if has(
            &snapshot.feature_tags,
            &["fast-inference", "latency-sensitive"],
        ) {
            return 1.0;
        }
        if has(&snapshot.feature_tags, &["local-inference"]) {
            return 0.35;
        }
        0.5
    }

    /// A bonus for another provider than the last one of this identity.
    fn diversity_score(&self, name: &str, identity_key: Option<&str>) -> f64 {
        let scope = identity_key.unwrap_or_default();
        let last = self.last_executing_provider.borrow();
        match last.iter().find(|(key, _)| key == scope) {
            Some((_, last)) if !last.is_empty() => {
                if name == last {
                    0.0
                } else {
                    1.0
                }
            }
            _ => 0.5,
        }
    }

    fn phase_reliability_bias(
        &self,
        provider_name: &str,
        phase: Option<&str>,
        identity_key: Option<&str>,
    ) -> f64 {
        self.get_provider_phase_score(provider_name, phase, identity_key)
            .map_or(0.0, |found| {
                (found.score - PHASE_SCORE_NEUTRAL) * PHASE_SCORE_BIAS_WEIGHT
            })
    }
}

fn get_catalog_sensitivity(task: TaskClassification, phase: Option<&str>) -> f64 {
    let phase_boost = number(matches!(
        normalize_execution_phase(phase),
        Some(
            ExecutionPhase::Planning
                | ExecutionPhase::ClarificationReview
                | ExecutionPhase::CompletionReview
                | ExecutionPhase::VisibilityReview
                | ExecutionPhase::ConsensusReview
                | ExecutionPhase::Synthesis
        )
    ));
    let base = match task.r#type {
        TaskType::Planning
        | TaskType::Analysis
        | TaskType::CodeReview
        | TaskType::Debugging
        | TaskType::DestructiveOperation => 0.9,
        TaskType::CodeGeneration | TaskType::Refactoring => 0.75,
        TaskType::SimpleQuestion => 0.4,
        TaskType::Conversational => 0.6,
    };
    js_max(base, phase_boost)
}

fn trajectory_phase_bias(
    provider_name: &str,
    phase: Option<&str>,
    signals: Option<&Signals>,
) -> f64 {
    super::signals::get_provider_trajectory_signal(provider_name, phase, signals)
        .map_or(0.0, |signal| {
            (signal.score - PHASE_SCORE_NEUTRAL) * TRAJECTORY_SIGNAL_BIAS_WEIGHT
        })
}

/// `scorePhaseOutcome`, `normalizePhaseCostEfficiency` and `clampScore`.
pub(super) mod score {
    use super::*;
    use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;

    pub(crate) fn score_phase_outcome(status: PhaseOutcomeStatus) -> f64 {
        match status {
            PhaseOutcomeStatus::Approved => 1.0,
            PhaseOutcomeStatus::Continued => 0.65,
            PhaseOutcomeStatus::Replanned => 0.25,
            PhaseOutcomeStatus::Blocked => 0.1,
            PhaseOutcomeStatus::Failed => 0.0,
        }
    }

    /// Cheaper against the other providers of the same phase is higher.
    pub(crate) fn normalize_phase_cost_efficiency(
        costs_by_phase: &HashMap<ExecutionPhase, Vec<f64>>,
        phase: ExecutionPhase,
        avg_token_cost: f64,
    ) -> f64 {
        let costs: Vec<f64> = costs_by_phase
            .get(&phase)
            .into_iter()
            .flatten()
            .copied()
            .filter(|cost| cost.is_finite())
            .collect();
        if costs.len() < 2 {
            return PHASE_SCORE_NEUTRAL;
        }
        let min = costs.iter().copied().fold(f64::INFINITY, js_min);
        let max = costs.iter().copied().fold(f64::NEG_INFINITY, js_max);
        if min == max {
            return PHASE_SCORE_NEUTRAL;
        }
        1.0 - (avg_token_cost - min) / (max - min)
    }

    pub(crate) fn clamp_score(value: f64) -> f64 {
        js_max(0.0, js_min(1.0, value))
    }
}
