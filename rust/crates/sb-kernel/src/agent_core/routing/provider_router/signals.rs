//! What the persisted trajectories and the catalog say of a provider.

use std::collections::HashMap;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{RoutingCatalogSignal, RoutingReplaySignal};
use sb_js::{to_lower_case, trim};

use super::{
    AvailableProvider, PHASE_SCORE_NEUTRAL, ProviderRouter, ResolveOptions,
    normalize_execution_phase,
};
use crate::agent_core::routing::trajectory_phase_signal_retriever::{
    SignalQuery, TrajectoryPhaseSignal,
};

/// By `phase:provider`.
pub(super) type Signals = HashMap<String, TrajectoryPhaseSignal>;

pub(super) fn get_provider_trajectory_signal<'a>(
    provider_name: &str,
    phase: Option<&str>,
    signals: Option<&'a Signals>,
) -> Option<&'a TrajectoryPhaseSignal> {
    let phase = normalize_execution_phase(phase)?;
    let key = format!("{phase}:{}", to_lower_case(trim(provider_name)));
    signals?.get(&key)
}

pub(super) fn to_routing_replay_signal(
    provider_name: &str,
    phase: Option<&str>,
    signals: Option<&Signals>,
) -> Option<RoutingReplaySignal> {
    let normalized = normalize_execution_phase(phase)?;
    let signal = get_provider_trajectory_signal(provider_name, phase, signals)?;
    Some(RoutingReplaySignal {
        phase: normalized,
        score: signal.score,
        sample_size: signal.sample_size,
        same_world_matches: signal.same_world_matches,
        verdict_sample_size: signal.verdict_sample_size,
        verdict_score: signal.verdict_score,
        latest_timestamp: signal.latest_timestamp,
    })
}

pub(super) fn to_routing_catalog_signal(entry: &AvailableProvider) -> Option<RoutingCatalogSignal> {
    if entry.catalog_freshness_score.is_none() && entry.official_alignment_score.is_none() {
        return None;
    }
    Some(RoutingCatalogSignal {
        freshness_score: entry.catalog_freshness_score.unwrap_or(PHASE_SCORE_NEUTRAL),
        alignment_score: entry
            .official_alignment_score
            .unwrap_or(PHASE_SCORE_NEUTRAL),
        stale: entry.catalog_stale.unwrap_or(false),
        updated_at: entry.catalog_updated_at,
    })
}

impl ProviderRouter {
    pub(super) fn get_trajectory_signals_for_task(
        &self,
        phase: Option<&str>,
        options: &ResolveOptions<'_>,
    ) -> Result<Option<Signals>, AppError> {
        let phase = normalize_execution_phase(phase);
        let task = options.task_description.map(trim);
        let (Some(retriever), Some(phase), Some(task)) =
            (&self.trajectory_phase_signal_retriever, phase, task)
        else {
            return Ok(None);
        };
        if task.is_empty() {
            return Ok(None);
        }
        let signals = retriever.get_signals_for_task(&SignalQuery {
            task_description: task,
            phase,
            project_world_fingerprint: options.project_world_fingerprint,
        })?;
        Ok(Some(
            signals
                .into_iter()
                .map(|signal| {
                    let provider = to_lower_case(trim(&signal.provider));
                    (format!("{}:{provider}", signal.phase), signal)
                })
                .collect(),
        ))
    }
}
