//! The scoreboard: how each provider did in each phase.

use std::collections::HashMap;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionRole, PhaseOutcomeStatus, PhaseScore, VerifierDecision,
};
use sb_js::{JsString, sort_by, trim};

use super::scoring::score::{clamp_score, normalize_phase_cost_efficiency, score_phase_outcome};
use super::{PHASE_SCORE_NEUTRAL, ProviderRouter, normalize_execution_phase};
use crate::agent_core::routing::trajectory_phase_signal_retriever::first_difference;
use crate::math::{js_max, js_min};

const PHASE_SCORE_PRIOR_WEIGHT: f64 = 4.0;
const PHASE_SCORE_VERDICT_WEIGHT: f64 = 0.14;
const PHASE_SCORE_VERIFIER_WEIGHT: f64 = 0.2;
const PHASE_SCORE_ROLLBACK_WEIGHT: f64 = 0.12;
const PHASE_SCORE_RETRY_WEIGHT: f64 = 0.1;
const PHASE_SCORE_COST_WEIGHT: f64 = 0.08;
const PHASE_SCORE_REPEAT_FAILURE_WEIGHT: f64 = 0.08;
const PHASE_SCORE_WORLD_CONTEXT_WEIGHT: f64 = 0.06;

/// The sums of one provider in one phase, whatever its role was.
struct Group {
    provider: String,
    role: ExecutionRole,
    phase: ExecutionPhase,
    sample_size: f64,
    weighted_total: f64,
    approved_count: f64,
    continued_count: f64,
    replanned_count: f64,
    blocked_count: f64,
    failed_count: f64,
    verifier_approved_count: f64,
    verifier_continue_count: f64,
    verifier_replan_count: f64,
    verifier_sample_size: f64,
    verdict_sample_size: f64,
    verdict_weighted_total: f64,
    rollback_events: f64,
    total_retry_count: f64,
    total_token_cost: f64,
    failure_fingerprints: HashMap<String, usize>,
    world_fingerprints: HashMap<String, usize>,
    latest_timestamp: f64,
    latest_reason: JsString,
}

fn count(fingerprints: &mut HashMap<String, usize>, fingerprint: Option<&str>) {
    if let Some(fingerprint) = fingerprint.map(trim).filter(|f| !f.is_empty()) {
        *fingerprints.entry(fingerprint.to_owned()).or_insert(0) += 1;
    }
}

fn repeated(fingerprints: &HashMap<String, usize>) -> f64 {
    fingerprints.values().filter(|&&count| count > 1).count() as f64
}

/// The row, with the score of its outcomes alone in `score`.
fn summarize(entry: Group, identity_key: Option<&str>) -> PhaseScore {
    let share = |total: f64| {
        if entry.sample_size > 0.0 {
            total / entry.sample_size
        } else {
            0.0
        }
    };
    PhaseScore {
        role: entry.role,
        phase: entry.phase,
        sample_size: entry.sample_size,
        score: (entry.weighted_total + PHASE_SCORE_PRIOR_WEIGHT * PHASE_SCORE_NEUTRAL)
            / (entry.sample_size + PHASE_SCORE_PRIOR_WEIGHT),
        approved_count: entry.approved_count,
        continued_count: entry.continued_count,
        replanned_count: entry.replanned_count,
        blocked_count: entry.blocked_count,
        failed_count: entry.failed_count,
        verifier_sample_size: entry.verifier_sample_size,
        verifier_clean_rate: if entry.verifier_sample_size > 0.0 {
            (entry.verifier_approved_count
                + entry.verifier_continue_count * 0.45
                + entry.verifier_replan_count * 0.1)
                / entry.verifier_sample_size
        } else {
            PHASE_SCORE_NEUTRAL
        },
        verdict_sample_size: entry.verdict_sample_size,
        verdict_score: if entry.verdict_sample_size > 0.0 {
            entry.verdict_weighted_total / entry.verdict_sample_size
        } else {
            PHASE_SCORE_NEUTRAL
        },
        rollback_rate: share(entry.rollback_events),
        avg_retry_count: share(entry.total_retry_count),
        avg_token_cost: share(entry.total_token_cost),
        repeated_failure_count: repeated(&entry.failure_fingerprints),
        repeated_world_context_count: repeated(&entry.world_fingerprints),
        latest_timestamp: entry.latest_timestamp,
        latest_reason: entry.latest_reason,
        identity_key: identity_key.map(str::to_owned),
        provider: entry.provider,
    }
}

impl ProviderRouter {
    pub(super) fn compute_phase_scores(&self, identity_key: Option<&str>) -> Vec<PhaseScore> {
        let outcomes = self.phase_outcomes.borrow();
        let wanted = identity_key.filter(|key| !key.is_empty());

        // In the order the groups are first met.
        let mut groups: Vec<Group> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        for outcome in outcomes
            .iter()
            .filter(|o| wanted.is_none() || o.identity_key.as_deref() == wanted)
        {
            // By provider and phase only, so that the query below and the grouping agree; the
            // role is the latest outcome's, a hint for the reader.
            let key = format!("{}:{}", outcome.provider, outcome.phase);
            let place = *places.entry(key).or_insert_with(|| {
                groups.push(Group {
                    provider: outcome.provider.clone(),
                    role: outcome.role,
                    phase: outcome.phase,
                    sample_size: 0.0,
                    weighted_total: 0.0,
                    approved_count: 0.0,
                    continued_count: 0.0,
                    replanned_count: 0.0,
                    blocked_count: 0.0,
                    failed_count: 0.0,
                    verifier_approved_count: 0.0,
                    verifier_continue_count: 0.0,
                    verifier_replan_count: 0.0,
                    verifier_sample_size: 0.0,
                    verdict_sample_size: 0.0,
                    verdict_weighted_total: 0.0,
                    rollback_events: 0.0,
                    total_retry_count: 0.0,
                    total_token_cost: 0.0,
                    failure_fingerprints: HashMap::new(),
                    world_fingerprints: HashMap::new(),
                    latest_timestamp: 0.0,
                    latest_reason: JsString::new(),
                });
                groups.len() - 1
            });
            let Some(current) = groups.get_mut(place) else {
                continue;
            };
            let telemetry = outcome.telemetry.as_ref();
            let verdict = telemetry.and_then(|t| t.phase_verdict_score);
            current.sample_size += 1.0;
            current.weighted_total +=
                verdict.unwrap_or_else(|| score_phase_outcome(outcome.status));
            match outcome.status {
                PhaseOutcomeStatus::Approved => current.approved_count += 1.0,
                PhaseOutcomeStatus::Continued => current.continued_count += 1.0,
                PhaseOutcomeStatus::Replanned => current.replanned_count += 1.0,
                PhaseOutcomeStatus::Blocked => current.blocked_count += 1.0,
                PhaseOutcomeStatus::Failed => current.failed_count += 1.0,
            }
            if let Some(decision) = telemetry.and_then(|t| t.verifier_decision) {
                match decision {
                    VerifierDecision::Approve => current.verifier_approved_count += 1.0,
                    VerifierDecision::Continue => current.verifier_continue_count += 1.0,
                    VerifierDecision::Replan => current.verifier_replan_count += 1.0,
                }
                current.verifier_sample_size += 1.0;
            }
            if let Some(verdict) = verdict {
                current.verdict_sample_size += 1.0;
                current.verdict_weighted_total += clamp_score(verdict);
            }
            if telemetry
                .and_then(|t| t.rollback_depth)
                .is_some_and(|depth| depth > 0.0)
            {
                current.rollback_events += 1.0;
            }
            let number = |read: Option<f64>| js_max(0.0, read.unwrap_or(0.0));
            current.total_retry_count += number(telemetry.and_then(|t| t.retry_count));
            current.total_token_cost += number(telemetry.and_then(|t| t.input_tokens))
                + number(telemetry.and_then(|t| t.output_tokens));
            count(
                &mut current.failure_fingerprints,
                telemetry.and_then(|t| t.failure_fingerprint.as_deref()),
            );
            count(
                &mut current.world_fingerprints,
                telemetry.and_then(|t| t.project_world_fingerprint.as_deref()),
            );
            if outcome.timestamp >= current.latest_timestamp {
                current.latest_timestamp = outcome.timestamp;
                current.latest_reason = outcome.reason.clone();
                current.role = outcome.role;
            }
        }

        let mut scored: Vec<PhaseScore> = groups
            .into_iter()
            .map(|entry| summarize(entry, identity_key))
            .collect();

        let mut costs_by_phase: HashMap<ExecutionPhase, Vec<f64>> = HashMap::new();
        for entry in &scored {
            costs_by_phase
                .entry(entry.phase)
                .or_default()
                .push(entry.avg_token_cost);
        }
        for entry in &mut scored {
            let outcome_score = entry.score;
            entry.score = clamp_score(
                outcome_score
                    * (1.0
                        - PHASE_SCORE_VERDICT_WEIGHT
                        - PHASE_SCORE_VERIFIER_WEIGHT
                        - PHASE_SCORE_ROLLBACK_WEIGHT
                        - PHASE_SCORE_RETRY_WEIGHT
                        - PHASE_SCORE_COST_WEIGHT)
                    + entry.verdict_score * PHASE_SCORE_VERDICT_WEIGHT
                    + entry.verifier_clean_rate * PHASE_SCORE_VERIFIER_WEIGHT
                    + (1.0 - entry.rollback_rate) * PHASE_SCORE_ROLLBACK_WEIGHT
                    + (1.0 - js_min(entry.avg_retry_count / 4.0, 1.0)) * PHASE_SCORE_RETRY_WEIGHT
                    + normalize_phase_cost_efficiency(
                        &costs_by_phase,
                        entry.phase,
                        entry.avg_token_cost,
                    ) * PHASE_SCORE_COST_WEIGHT
                    - js_min(entry.repeated_failure_count / 3.0, 1.0)
                        * PHASE_SCORE_REPEAT_FAILURE_WEIGHT
                    - js_min(entry.repeated_world_context_count / 3.0, 1.0)
                        * PHASE_SCORE_WORLD_CONTEXT_WEIGHT,
            );
        }
        sort_by(&mut scored, |left: &PhaseScore, right| {
            first_difference([
                right.score - left.score,
                right.latest_timestamp - left.latest_timestamp,
            ])
        });
        scored
    }

    /// One row per provider and phase, whatever the role: the identity's own when it has two
    /// outcomes, else everybody's.
    pub(super) fn get_provider_phase_score(
        &self,
        provider_name: &str,
        phase: Option<&str>,
        identity_key: Option<&str>,
    ) -> Option<PhaseScore> {
        let phase = normalize_execution_phase(phase)?;
        let row = |identity_key| {
            self.compute_phase_scores(identity_key)
                .into_iter()
                .find(|entry| entry.provider == provider_name && entry.phase == phase)
        };
        let scoped = row(identity_key);
        match scoped {
            Some(scoped) if scoped.sample_size >= 2.0 => Some(scoped),
            scoped => row(None).or(scoped),
        }
    }
}
