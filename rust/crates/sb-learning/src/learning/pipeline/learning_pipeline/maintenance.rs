//! Evolution, scope promotion, error patterns and the retention sweeps.

use std::future::Future;

use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::error_signature::to_signature_error_details;
use sb_contracts::learning::types::{
    ErrorDetails, ErrorPattern, Instinct, InstinctScopeEvent, InstinctStatus,
};

use super::facade::{LearningPipeline, Result};
use crate::host::{call, date_now, random_uuid};
use crate::learning::runtime_artifact_manager::Materialized;
use crate::learning::storage::json_records::error_details_value;
use crate::learning::storage::learning_storage::{InstinctFilter, LearningStorageError};

/// Unrepaired failures older than this are dropped by the periodic pass.
const STALE_RESOLUTION_THRESHOLD_MS: f64 = 10.0 * 60.0 * 1000.0;
const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// What an evolution pass made.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EvolutionRun {
    pub proposals: f64,
    pub artifacts: f64,
}

/// What the history sweeps deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HistoryPruned {
    pub credits: f64,
    pub interventions: f64,
    pub trajectories: f64,
    pub session_hits: f64,
    pub trust_signals: f64,
    pub response_attributions: f64,
}

/// What the exposure sweep measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExposureSweep {
    pub deleted: f64,
    pub older_than_ms: f64,
    pub retention_days: f64,
}

/// What the observation sweep measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ObservationSweep {
    pub deleted: f64,
    pub older_than_ms: f64,
    pub retention_days: f64,
}

impl LearningPipeline {
    /// Makes runtime artifacts of the rules at the bar.
    pub fn run_evolution(&self) -> Result<EvolutionRun> {
        let mut run = EvolutionRun::default();
        let inner = &self.inner;
        if !inner.config.enabled {
            return Ok(run);
        }
        // The same bar and observation minimum as promotion, and permanent rules too: a rule
        // that crossed the bar is promoted before this tick runs.
        let minimum = inner.bayesian.promotion_min_observations;
        let mut candidates = Vec::new();
        for status in [InstinctStatus::Active, InstinctStatus::Permanent] {
            candidates.extend(inner.storage.get_instincts(&InstinctFilter {
                status: Some(status),
                min_confidence: Some(inner.auto_evolve_bar),
                ..Default::default()
            })?);
        }
        candidates.retain(|i| i.stats.times_applied + i.stats.times_failed >= minimum);

        for instinct in &candidates {
            if self
                .materialize_runtime_artifact(instinct)?
                .proposal_created
            {
                run.proposals += 1.0;
                run.artifacts += 1.0;
            }
        }
        Ok(run)
    }

    pub fn materialize_runtime_artifact(&self, instinct: &Instinct) -> Result<Materialized> {
        Ok(self
            .inner
            .runtime_artifacts
            .materialize_shadow_artifact(instinct, self.inner.project_path.borrow().as_deref())?)
    }

    /// Promotes to universal scope a rule seen in enough projects. A failure never affects the
    /// creation.
    pub(super) fn check_scope_promotion(&self, instinct: &Instinct) {
        let Some(project_path) = self.project_path() else {
            return;
        };
        let _ = self.promote_scope(instinct, project_path);
    }

    fn promote_scope(&self, instinct: &Instinct, project_path: String) -> Result<()> {
        let storage = &self.inner.storage;
        let count = storage.get_instinct_scope_count(instinct.id.as_str())?;
        if count >= self.inner.promotion_threshold.get() {
            storage.add_instinct_scope(instinct.id.as_str(), "*")?;
            if let Some(bus) = &self.inner.event_bus {
                bus.emit(&LearningEvent::InstinctScopePromoted(Box::new(
                    InstinctScopeEvent {
                        instinct: instinct.clone(),
                        project_path,
                        promoted_to_universal: true,
                        distinct_project_count: count,
                        timestamp: date_now(),
                    },
                )));
            }
        }
        Ok(())
    }

    /// The periodic pass: stale resolutions, unprocessed trajectories, retention. The future is
    /// `async`: start it.
    pub(super) fn run_periodic_extraction(&self) -> impl Future<Output = Result<()>> + 'static {
        let pipeline = self.clone();
        async move {
            let stale = date_now() - STALE_RESOLUTION_THRESHOLD_MS;
            pipeline
                .inner
                .pending_resolutions
                .borrow_mut()
                .retain(|_, pending| pending.timestamp >= stale);

            let unprocessed = pipeline.inner.storage.get_unprocessed_trajectories(None)?;
            for trajectory in &unprocessed {
                call(pipeline.extract_instinct_from_trajectory(trajectory.clone())).await?;
            }
            let ids: Vec<String> = unprocessed.into_iter().map(|t| t.id).collect();
            pipeline.inner.storage.mark_trajectories_processed(&ids)?;

            pipeline.prune_observations()?;
            pipeline.prune_exposures();
            pipeline.prune_history();
            Ok(())
        }
    }

    /// Retention of the other append-only tables. Each sweep stands alone.
    pub fn prune_history(&self) -> HistoryPruned {
        let inner = &self.inner;
        let ledger_cutoff = date_now() - inner.config.exposure_retention_days * DAY_MS;
        let history_cutoff = date_now() - inner.config.history_retention_days * DAY_MS;
        let storage = &inner.storage;
        let swept = |result: std::result::Result<f64, LearningStorageError>| result.unwrap_or(0.0);
        HistoryPruned {
            credits: swept(storage.prune_instinct_credits(ledger_cutoff)),
            interventions: swept(storage.prune_intervention_log(history_cutoff)),
            trajectories: swept(storage.prune_processed_trajectories(history_cutoff)),
            session_hits: swept(storage.prune_session_hit_markers(history_cutoff)),
            trust_signals: swept(storage.prune_trust_signals(history_cutoff)),
            // Sent-response records keep their own short window.
            response_attributions: swept(inner.response_attributions.prune()),
        }
    }

    /// Retention of the guidance exposure log.
    pub fn prune_exposures(&self) -> ExposureSweep {
        let retention_days = self.inner.config.exposure_retention_days;
        let older_than_ms = date_now() - retention_days * DAY_MS;
        let deleted = self
            .inner
            .storage
            .prune_instinct_exposures(older_than_ms)
            .unwrap_or(0.0);
        ExposureSweep {
            deleted,
            older_than_ms,
            retention_days,
        }
    }

    /// Deletes processed observations older than the retention; unprocessed rows stay.
    pub fn prune_observations(&self) -> Result<ObservationSweep> {
        let retention_days = self.inner.config.observation_retention_days;
        let older_than_ms = date_now() - retention_days * DAY_MS;
        let deleted = self
            .inner
            .storage
            .prune_processed_observations(older_than_ms)?;
        Ok(ObservationSweep {
            deleted,
            older_than_ms,
            retention_days,
        })
    }

    /// Whatever the caller passed, only the signature is kept and the stored message is the
    /// template.
    pub(super) fn record_error_pattern(&self, error_details: &ErrorDetails) -> Result<()> {
        let Some(details) = to_signature_error_details(&error_details_value(error_details), None)
        else {
            return Ok(());
        };
        let pattern = ErrorPattern {
            id: format!("error_{}", random_uuid()),
            name: format!("{} pattern", details.category.as_str()).into(),
            category: details.category,
            code_pattern: details.code.map(Into::into),
            message_pattern: details.message,
            stack_pattern: None,
            file_patterns: details
                .file
                .filter(|f| !f.is_empty())
                .map(Into::into)
                .into_iter()
                .collect(),
            tool_patterns: None,
            occurrence_count: 1.0,
            solution_instinct_id: None,
            first_seen: date_now(),
            last_seen: date_now(),
            average_resolution_ms: None,
            is_active: true,
        };
        self.inner.storage.upsert_error_pattern(&pattern)?;
        Ok(())
    }
}
