//! `agent-core/routing/trajectory-phase-signal-retriever.ts`: how each provider did in a phase
//! of earlier, similar tasks.

use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, PhaseOutcomeStatus, VerifierDecision,
};
use sb_contracts::learning::types::{Trajectory, TrajectoryPhaseReplay};
use sb_js::{sort_by, to_lower_case, trim};
use sb_records::learning::trajectory_replay_match::{
    TrajectoryReplayMatchOptions, build_trajectory_replay_match, normalize_trajectory_replay_text,
};

use super::phase_verdict::score_phase_verdict_fallback;
use crate::math::{js_max, js_min};

#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryPhaseSignal {
    pub provider: String,
    pub phase: ExecutionPhase,
    pub sample_size: f64,
    pub same_world_matches: f64,
    pub verdict_sample_size: f64,
    pub verdict_score: f64,
    pub latest_timestamp: f64,
    pub score: f64,
}

#[derive(Clone, Debug)]
pub struct SignalQuery<'a> {
    pub task_description: &'a str,
    pub phase: ExecutionPhase,
    pub project_world_fingerprint: Option<&'a str>,
}

/// What the retriever reads of `LearningStorage`.
pub trait ReplayStorage {
    fn get_trajectories(&self, limit: f64) -> Result<Vec<Trajectory>, AppError>;

    /// `getLatestTrajectoryVerdictScores(ids)`, each id's score.
    fn get_latest_trajectory_verdict_scores(
        &self,
        trajectory_ids: &[String],
    ) -> Result<Vec<(String, f64)>, AppError>;
}

/// What the router asks of a signal retriever.
pub trait PhaseSignals {
    fn get_signals_for_task(
        &self,
        params: &SignalQuery<'_>,
    ) -> Result<Vec<TrajectoryPhaseSignal>, AppError>;
}

struct Candidate<'a> {
    phase_telemetry: &'a TrajectoryPhaseReplay,
    created_at: f64,
    weight: f64,
    same_world: bool,
    verdict_score: Option<f64>,
}

struct Group {
    provider: String,
    sample_size: f64,
    weighted_total: f64,
    weight_total: f64,
    same_world_matches: f64,
    verdict_sample_size: f64,
    verdict_weighted_total: f64,
    verdict_weight_total: f64,
    latest_timestamp: f64,
}

const NEUTRAL_SCORE: f64 = 0.5;
const PRIOR_WEIGHT: f64 = 2.0;
const VERDICT_BLEND_WEIGHT: f64 = 0.3;

pub struct TrajectoryPhaseSignalRetriever {
    storage: Rc<dyn ReplayStorage>,
    max_trajectories: f64,
}

impl TrajectoryPhaseSignalRetriever {
    pub fn new(storage: Rc<dyn ReplayStorage>, max_trajectories: Option<f64>) -> Self {
        Self {
            storage,
            max_trajectories: max_trajectories.unwrap_or(160.0),
        }
    }
}

impl PhaseSignals for TrajectoryPhaseSignalRetriever {
    fn get_signals_for_task(
        &self,
        params: &SignalQuery<'_>,
    ) -> Result<Vec<TrajectoryPhaseSignal>, AppError> {
        let normalized_task = normalize_trajectory_replay_text(params.task_description);
        if normalized_task.is_empty() {
            return Ok(Vec::new());
        }

        let trajectories = self.storage.get_trajectories(self.max_trajectories)?;
        let verdict_scores: HashMap<String, f64> = if phase_uses_trajectory_verdict(params.phase) {
            let ids: Vec<String> = trajectories
                .iter()
                .map(|trajectory| trajectory.id.as_str().to_owned())
                .collect();
            self.storage
                .get_latest_trajectory_verdict_scores(&ids)?
                .into_iter()
                .collect()
        } else {
            HashMap::new()
        };
        let mut candidates = Vec::new();
        for trajectory in &trajectories {
            collect_candidates(
                trajectory,
                &normalized_task,
                params.phase,
                params.project_world_fingerprint,
                verdict_scores.get(trajectory.id.as_str()).copied(),
                &mut candidates,
            );
        }
        sort_by(&mut candidates, |left: &Candidate<'_>, right| {
            right.weight - left.weight
        });

        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        // Insertion order, as the original's Map keeps it.
        let mut groups: Vec<Group> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        for candidate in &candidates {
            let provider = to_lower_case(trim(&candidate.phase_telemetry.provider));
            if provider.is_empty() {
                continue;
            }
            let place = *places.entry(provider.clone()).or_insert_with(|| {
                groups.push(Group {
                    provider,
                    sample_size: 0.0,
                    weighted_total: 0.0,
                    weight_total: 0.0,
                    same_world_matches: 0.0,
                    verdict_sample_size: 0.0,
                    verdict_weighted_total: 0.0,
                    verdict_weight_total: 0.0,
                    latest_timestamp: 0.0,
                });
                groups.len() - 1
            });
            let Some(current) = groups.get_mut(place) else {
                continue;
            };
            let contribution = score_candidate(candidate);
            current.sample_size += 1.0;
            current.weighted_total += contribution * candidate.weight;
            current.weight_total += candidate.weight;
            if candidate.same_world {
                current.same_world_matches += 1.0;
            }
            if let Some(verdict) = candidate.verdict_score {
                current.verdict_sample_size += 1.0;
                current.verdict_weighted_total += clamp(verdict) * candidate.weight;
                current.verdict_weight_total += candidate.weight;
            }
            current.latest_timestamp = js_max(
                js_max(
                    current.latest_timestamp,
                    candidate.phase_telemetry.timestamp,
                ),
                candidate.created_at,
            );
        }

        let mut signals: Vec<TrajectoryPhaseSignal> = groups
            .into_iter()
            .map(|entry| {
                let average = if entry.weight_total > 0.0 {
                    entry.weighted_total / entry.weight_total
                } else {
                    NEUTRAL_SCORE
                };
                TrajectoryPhaseSignal {
                    phase: params.phase,
                    sample_size: entry.sample_size,
                    same_world_matches: entry.same_world_matches,
                    verdict_sample_size: entry.verdict_sample_size,
                    verdict_score: if entry.verdict_weight_total > 0.0 {
                        clamp(entry.verdict_weighted_total / entry.verdict_weight_total)
                    } else {
                        NEUTRAL_SCORE
                    },
                    latest_timestamp: entry.latest_timestamp,
                    score: clamp((average + PRIOR_WEIGHT * NEUTRAL_SCORE) / (PRIOR_WEIGHT + 1.0)),
                    provider: entry.provider,
                }
            })
            .collect();
        sort_by(&mut signals, |left: &TrajectoryPhaseSignal, right| {
            first_difference([
                right.score - left.score,
                right.same_world_matches - left.same_world_matches,
                right.latest_timestamp - left.latest_timestamp,
            ])
        });
        Ok(signals)
    }
}

/// `a || b || c` of comparator differences: zero and NaN pass on to the next.
pub(crate) fn first_difference<const N: usize>(differences: [f64; N]) -> f64 {
    differences
        .into_iter()
        .find(|d| *d != 0.0 && !d.is_nan())
        .unwrap_or(0.0)
}

fn collect_candidates<'a>(
    trajectory: &'a Trajectory,
    normalized_task: &str,
    phase: ExecutionPhase,
    project_world_fingerprint: Option<&str>,
    verdict_score: Option<f64>,
    into: &mut Vec<Candidate<'a>>,
) {
    let telemetry = trajectory
        .outcome
        .replay_context
        .as_ref()
        .and_then(|context| context.phase_telemetry.as_ref())
        .filter(|entries| !entries.is_empty());
    let Some(telemetry) = telemetry else { return };

    let Some(found) = build_trajectory_replay_match(
        &trajectory.task_description,
        &trajectory.outcome,
        trajectory.created_at,
        normalized_task,
        project_world_fingerprint,
        TrajectoryReplayMatchOptions {
            recency_window_days: Some(45.0),
            ..Default::default()
        },
    ) else {
        return;
    };

    let weight = found.task_similarity * 0.55
        + if found.same_world { 0.25 } else { 0.0 }
        + found.recency_score * 0.15
        + found.verifier_boost;

    into.extend(
        telemetry
            .iter()
            .filter(|entry| entry.phase == phase.as_str())
            .map(|phase_telemetry| Candidate {
                phase_telemetry,
                created_at: trajectory.created_at,
                weight,
                same_world: found.same_world,
                verdict_score,
            }),
    );
}

fn score_candidate(candidate: &Candidate<'_>) -> f64 {
    let status_score = candidate
        .phase_telemetry
        .phase_verdict_score
        .unwrap_or_else(|| score_replay_status(candidate.phase_telemetry));
    let adjusted = match candidate.verdict_score {
        None => status_score,
        Some(verdict) => {
            status_score * (1.0 - VERDICT_BLEND_WEIGHT) + clamp(verdict) * VERDICT_BLEND_WEIGHT
        }
    };
    let same_world_bonus = if candidate.same_world { 0.05 } else { 0.0 };
    clamp(adjusted + same_world_bonus)
}

/// A stored status or decision that names none of the union's members counts as none.
fn score_replay_status(phase_telemetry: &TrajectoryPhaseReplay) -> f64 {
    score_phase_verdict_fallback(
        phase_telemetry
            .status
            .as_deref()
            .and_then(PhaseOutcomeStatus::parse),
        phase_telemetry
            .verifier_decision
            .as_deref()
            .and_then(VerifierDecision::parse),
    )
}

fn clamp(value: f64) -> f64 {
    js_max(0.0, js_min(1.0, value))
}

fn phase_uses_trajectory_verdict(phase: ExecutionPhase) -> bool {
    matches!(
        phase,
        ExecutionPhase::Synthesis
            | ExecutionPhase::CompletionReview
            | ExecutionPhase::VisibilityReview
            | ExecutionPhase::ConsensusReview
            | ExecutionPhase::ShellReview
    )
}
