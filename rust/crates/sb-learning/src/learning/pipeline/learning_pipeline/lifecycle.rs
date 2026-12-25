//! Verdicts, human trust signals, reactions, and the status machine of an instinct.

use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::types::{
    Instinct, InstinctLifecycleEvent, InstinctStatus, JudgeType, TrustLevel, Verdict,
    VerdictDimensions,
};
use sb_js::JsString;
use sb_js::number::{number_to_string, to_fixed};
use sb_log::{Meta, get_logger_safe};

use super::facade::{LearningPipeline, Result};
use super::run_credit::truthy;
use crate::host::{date_now, random_uuid};
use crate::learning::intervention::intervention_engine::{
    TRUST_SIGNAL_WINDOW, TrustContext, TrustSignalKind,
};
use crate::learning::scoring::confidence_scorer::EVIDENCE_WEIGHTS;
use crate::learning::storage::learning_storage::{
    CreditFilter, LifecycleEntry, TrustSignal, TrustSignalEntry, WeeklyEvent,
};

/// The dimensions a judge gave; a missing one is 0.5.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartialDimensions {
    pub efficiency: Option<f64>,
    pub correctness: Option<f64>,
    pub quality: Option<f64>,
    pub best_practices: Option<f64>,
}

/// The parameters of `submitVerdict`.
#[derive(Clone, Debug, PartialEq)]
pub struct VerdictSubmission {
    pub trajectory_id: String,
    pub judge_type: JudgeType,
    pub score: f64,
    pub dimensions: PartialDimensions,
    pub feedback: Option<JsString>,
}

/// An approval or rejection a person gave a run that applied an instinct.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrustSignalParams {
    pub instinct_id: String,
    pub user_id: Option<String>,
    pub requester_user_id: Option<String>,
    pub run_id: Option<String>,
    /// `signal`: approval, else rejection.
    pub approval: bool,
}

/// The requester's verdict on a warning they were shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WarningVerdict {
    pub instinct_id: String,
    pub tool_name: String,
    pub user_id: Option<String>,
    pub requester_user_id: Option<String>,
    pub run_id: Option<String>,
    pub accepted: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Exposure {
    Applied,
    Warned,
}

/// What a trust signal did: whether it was recorded, and the level when it changed.
struct TrustOutcome {
    recorded: bool,
    to: Option<TrustLevel>,
}

const NOTHING: TrustOutcome = TrustOutcome {
    recorded: false,
    to: None,
};

fn fixed(n: f64, digits: u32) -> String {
    to_fixed(n, digits).unwrap_or_default()
}

impl LearningPipeline {
    pub fn submit_verdict(&self, params: VerdictSubmission) -> Result<()> {
        let verdict = Verdict {
            id: format!("verdict_{}", random_uuid()),
            trajectory_id: params.trajectory_id.clone(),
            judge_type: params.judge_type,
            score: params.score,
            dimensions: VerdictDimensions {
                efficiency: params.dimensions.efficiency.unwrap_or(0.5),
                correctness: params.dimensions.correctness.unwrap_or(0.5),
                quality: params.dimensions.quality.unwrap_or(0.5),
                best_practices: params.dimensions.best_practices.unwrap_or(0.5),
                innovation: None,
                maintainability: None,
            },
            feedback: params.feedback,
            created_at: date_now(),
            judge_id: "system".to_owned(),
            overrides: None,
        };
        self.inner.storage.record_verdict(&verdict)?;
        self.update_instincts_from_verdict(&params.trajectory_id, params.score)
    }

    /// An explicit human signal moves a learned instinct's trust level; the new level when it
    /// changed.
    pub fn record_human_trust_signal(&self, params: &TrustSignalParams) -> Option<TrustLevel> {
        self.apply_human_trust_signal(params, Exposure::Applied).to
    }

    /// The requester's verdict on a warning they were shown: logged, and a trust signal.
    pub fn record_warning_verdict(&self, params: &WarningVerdict) -> Option<TrustLevel> {
        let outcome = self.apply_human_trust_signal(
            &TrustSignalParams {
                instinct_id: params.instinct_id.clone(),
                user_id: params.user_id.clone(),
                requester_user_id: params.requester_user_id.clone(),
                run_id: params.run_id.clone(),
                approval: params.accepted,
            },
            Exposure::Warned,
        );
        if outcome.recorded {
            let _ = self.inner.trust_ladder.log_intervention(
                &params.instinct_id,
                &params.tool_name,
                "warn",
                if params.accepted {
                    "accepted"
                } else {
                    "dismissed"
                },
                params.user_id.as_deref().map(sb_js::trim),
            );
        }
        outcome.to
    }

    /// A trust update is bookkeeping: it never breaks reaction handling.
    fn apply_human_trust_signal(
        &self,
        params: &TrustSignalParams,
        exposure: Exposure,
    ) -> TrustOutcome {
        self.trust_signal(params, exposure).unwrap_or(NOTHING)
    }

    fn trust_signal(&self, params: &TrustSignalParams, exposure: Exposure) -> Result<TrustOutcome> {
        let user_id = params.user_id.as_deref().map(sb_js::trim);
        let run_id = params.run_id.as_deref().map(sb_js::trim);
        let (Some(user_id), Some(run_id)) = (
            user_id.filter(|u| !u.is_empty()),
            run_id.filter(|r| !r.is_empty()),
        ) else {
            return Ok(NOTHING);
        };
        if Some(user_id) != params.requester_user_id.as_deref().map(sb_js::trim) {
            return Ok(NOTHING);
        }
        let storage = &self.inner.storage;
        let Some(instinct) = storage.get_instinct(&params.instinct_id)? else {
            return Ok(NOTHING);
        };
        let seed = instinct.seed == Some(true);
        if exposure == Exposure::Applied {
            if seed {
                return Ok(NOTHING);
            }
            let applied = storage
                .get_instinct_credits(&CreditFilter {
                    instinct_id: Some(params.instinct_id.clone()),
                    task_run_id: Some(run_id.to_owned()),
                    limit: Some(20.0),
                    ..Default::default()
                })?
                .iter()
                .any(|credit| credit.applied);
            if !applied {
                return Ok(NOTHING);
            }
        }
        let signal = if params.approval {
            TrustSignal::Approval
        } else {
            TrustSignal::Rejection
        };
        let recorded = storage.record_trust_signal(&TrustSignalEntry {
            instinct_id: params.instinct_id.clone(),
            user_id: user_id.to_owned(),
            run_key: format!("run:{run_id}"),
            signal,
            created_at: date_now(),
            keep: TRUST_SIGNAL_WINDOW * 5.0,
        })?;
        if !recorded {
            return Ok(NOTHING);
        }
        // A seed's row only makes its warning verdict count once per person and run.
        if seed {
            return Ok(TrustOutcome {
                recorded: true,
                to: None,
            });
        }

        let window = storage.get_trust_signals(&params.instinct_id, TRUST_SIGNAL_WINDOW)?;
        let approvals = window
            .iter()
            .filter(|s| **s == TrustSignal::Approval)
            .count() as f64;
        let rejections = window.len() as f64 - approvals;
        let from = instinct.trust_level.clone().unwrap_or(TrustLevel::New);
        let to = self.inner.trust_ladder.advance_trust(
            &from,
            &TrustContext {
                approvals,
                rejections,
                signal: if params.approval {
                    TrustSignalKind::Approval
                } else {
                    TrustSignalKind::Rejection
                },
            },
        );
        if to == from {
            return Ok(TrustOutcome {
                recorded: true,
                to: None,
            });
        }
        storage.update_instinct_trust_level(&params.instinct_id, &to)?;
        // Ids and counts only: the instinct's text is learned content.
        let mut meta = Meta::new();
        meta.insert("instinctId", params.instinct_id.as_str());
        meta.insert("from", from.as_str());
        meta.insert("to", to.as_str());
        meta.insert(
            "signal",
            if params.approval {
                "approval"
            } else {
                "rejection"
            },
        );
        meta.insert("approvals", approvals);
        meta.insert("rejections", rejections);
        meta.insert("window", window.len() as f64);
        let _ = get_logger_safe().info("Learned instinct trust level changed", Some(meta));
        Ok(TrustOutcome {
            recorded: true,
            to: Some(to),
        })
    }

    /// A thumbs reaction moves the posterior and runs the status machine; stats are untouched.
    pub(super) fn apply_reaction_evidence(
        &self,
        instinct: &Instinct,
        positive: bool,
    ) -> Result<()> {
        if instinct.status == InstinctStatus::Permanent {
            return self.record_permanent_evidence(instinct, positive);
        }
        let updated = self.inner.scorer.apply_evidence(
            instinct,
            if positive {
                EVIDENCE_WEIGHTS::REACTION_UP
            } else {
                EVIDENCE_WEIGHTS::REACTION_DOWN
            },
        );
        self.update_instinct_status(&updated)
    }

    /// The outcome of a task an instinct informed, pushed into the posterior.
    pub fn record_instinct_outcome_evidence(&self, instinct_id: &str, success: bool) -> Result<()> {
        let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
            return Ok(());
        };
        if instinct.status == InstinctStatus::Permanent {
            return self.record_permanent_evidence(&instinct, success);
        }
        let updated = self.inner.scorer.apply_evidence(
            &instinct,
            if success {
                EVIDENCE_WEIGHTS::OUTCOME_SUCCESS
            } else {
                EVIDENCE_WEIGHTS::OUTCOME_FAILURE
            },
        );
        self.update_instinct_status(&updated)
    }

    /// The one thing a permanent instinct answers for: consecutive negative outcomes
    /// quarantine it, and any positive one resets the count.
    pub(super) fn record_permanent_evidence(
        &self,
        instinct: &Instinct,
        positive: bool,
    ) -> Result<()> {
        let consecutive = instinct.cooling_failures.unwrap_or(0.0);
        let with_failures = |failures: f64| {
            let mut updated = instinct.clone();
            updated.cooling_failures = Some(failures);
            updated.updated_at = date_now();
            updated
        };

        if positive {
            if consecutive == 0.0 {
                return Ok(());
            }
            self.inner.storage.update_instinct(&with_failures(0.0))?;
            return Ok(());
        }

        let failures = consecutive + 1.0;
        let max = self.inner.bayesian.cooling_max_failures;
        let threshold = if max.is_nan() { max } else { max.max(1.0) };
        if failures < threshold {
            self.inner
                .storage
                .update_instinct(&with_failures(failures))?;
            return Ok(());
        }

        let reason = format!(
            "Quarantined: {} consecutive negative outcomes on a permanent instinct (>= {})",
            number_to_string(failures),
            number_to_string(threshold)
        );
        let mut quarantined = with_failures(failures);
        quarantined.status = InstinctStatus::Quarantined;
        self.inner.storage.update_instinct(&quarantined)?;
        self.emit_lifecycle_event(
            LearningEvent::InstinctQuarantined,
            &quarantined,
            InstinctStatus::Permanent,
            InstinctStatus::Quarantined,
            &reason,
        );
        self.write_lifecycle_log_safe(instinct, InstinctStatus::Quarantined, &reason);
        let mut meta = Meta::new();
        meta.insert("instinctId", instinct.id.as_str());
        meta.insert("name", sb_js::json::Value::String(instinct.name.clone()));
        meta.insert("consecutiveFailures", failures);
        meta.insert("threshold", threshold);
        meta.insert("confidence", instinct.confidence);
        let _ = get_logger_safe().warn(
            "instinct quarantined: a permanent teaching kept being wrong",
            Some(meta),
        );
        Ok(())
    }

    /// The one lifecycle authority: promotion, cooling, deprecation and activation.
    pub fn update_instinct_status(&self, instinct: &Instinct) -> Result<()> {
        let config = &self.inner.bayesian;
        let storage = &self.inner.storage;
        let mut updated = instinct.clone();

        // Permanent instincts are frozen.
        if instinct.status == InstinctStatus::Permanent {
            updated.updated_at = date_now();
            storage.update_instinct(&updated)?;
            return Ok(());
        }

        let total = instinct.stats.times_applied + instinct.stats.times_failed;
        let bar = self.inner.auto_evolve_bar;

        // Promotion comes before cooling: high confidence trumps everything.
        if instinct.confidence >= bar
            && total >= config.promotion_min_observations
            && instinct.status == InstinctStatus::Active
        {
            updated.status = InstinctStatus::Permanent;
            updated.updated_at = date_now();
            storage.update_instinct(&updated)?;
            self.emit_lifecycle_event(
                LearningEvent::InstinctPromoted,
                &updated,
                instinct.status.clone(),
                InstinctStatus::Permanent,
                &format!(
                    "Promoted to permanent: confidence={}, observations={}",
                    fixed(instinct.confidence, 3),
                    number_to_string(total)
                ),
            );
            self.write_lifecycle_log_safe(
                instinct,
                InstinctStatus::Permanent,
                &format!(
                    "Auto-promoted: confidence {} >= {} with {} observations",
                    fixed(instinct.confidence, 3),
                    fixed(bar, 3),
                    number_to_string(total)
                ),
            );
            self.increment_weekly_counter_safe(WeeklyEvent::Promoted);
            return Ok(());
        }

        // Cooling.
        if instinct.confidence < config.deprecated_threshold
            && total >= config.cooling_min_observations
        {
            match instinct.cooling_started_at.filter(|at| truthy(*at)) {
                None => {
                    updated.cooling_started_at = Some(date_now());
                    updated.cooling_failures = Some(0.0);
                    updated.updated_at = date_now();
                    storage.update_instinct(&updated)?;
                    self.emit_lifecycle_event(
                        LearningEvent::InstinctCoolingStarted,
                        &updated,
                        instinct.status.clone(),
                        instinct.status.clone(),
                        &format!(
                            "Cooling started: confidence={}, observations={}",
                            fixed(instinct.confidence, 3),
                            number_to_string(total)
                        ),
                    );
                    // `cooling` is not a status of the union; the log holds the word.
                    self.write_lifecycle_log_safe(
                        instinct,
                        InstinctStatus::from("cooling"),
                        &format!(
                            "Cooling started: confidence {} < {} with {} observations",
                            fixed(instinct.confidence, 3),
                            number_to_string(config.deprecated_threshold),
                            number_to_string(total)
                        ),
                    );
                    self.increment_weekly_counter_safe(WeeklyEvent::CoolingStarted);
                    return Ok(());
                }
                Some(started) => {
                    let days = (date_now() - started) / (1000.0 * 60.0 * 60.0 * 24.0);
                    let expired = days >= config.cooling_period_days;
                    if expired
                        || instinct.cooling_failures.unwrap_or(0.0) >= config.cooling_max_failures
                    {
                        let reason = if expired {
                            format!(
                                "Cooling period expired: {} days >= {}",
                                fixed(days, 1),
                                number_to_string(config.cooling_period_days)
                            )
                        } else {
                            format!(
                                "Consecutive failures: {} >= {}",
                                instinct
                                    .cooling_failures
                                    .map_or_else(|| "undefined".to_owned(), number_to_string),
                                number_to_string(config.cooling_max_failures)
                            )
                        };
                        updated.status = InstinctStatus::Deprecated;
                        updated.cooling_started_at = None;
                        updated.cooling_failures = Some(0.0);
                        updated.updated_at = date_now();
                        storage.update_instinct(&updated)?;
                        self.emit_lifecycle_event(
                            LearningEvent::InstinctDeprecated,
                            &updated,
                            instinct.status.clone(),
                            InstinctStatus::Deprecated,
                            &reason,
                        );
                        self.write_lifecycle_log_safe(
                            instinct,
                            InstinctStatus::Deprecated,
                            &reason,
                        );
                        self.increment_weekly_counter_safe(WeeklyEvent::Deprecated);
                        return Ok(());
                    }
                }
            }
        }

        // Cooling recovery.
        if instinct.cooling_started_at.is_some_and(truthy)
            && instinct.confidence >= config.deprecated_threshold
        {
            updated.cooling_started_at = None;
            updated.cooling_failures = Some(0.0);
            updated.updated_at = date_now();
            storage.update_instinct(&updated)?;
            self.increment_weekly_counter_safe(WeeklyEvent::CoolingRecovered);
            return Ok(());
        }

        // Proposed to active.
        if instinct.confidence >= config.active_threshold
            && instinct.status == InstinctStatus::Proposed
        {
            updated.status = InstinctStatus::Active;
        }
        updated.updated_at = date_now();
        storage.update_instinct(&updated)?;
        Ok(())
    }

    fn emit_lifecycle_event(
        &self,
        event: fn(Box<InstinctLifecycleEvent>) -> LearningEvent,
        instinct: &Instinct,
        from_status: InstinctStatus,
        to_status: InstinctStatus,
        reason: &str,
    ) {
        let Some(bus) = &self.inner.event_bus else {
            return;
        };
        bus.emit(&event(Box::new(InstinctLifecycleEvent {
            instinct: instinct.clone(),
            from_status,
            to_status,
            reason: reason.into(),
            timestamp: date_now(),
        })));
    }

    fn write_lifecycle_log_safe(
        &self,
        instinct: &Instinct,
        to_status: InstinctStatus,
        reason: &str,
    ) {
        let _ = self.inner.storage.write_lifecycle_log(&LifecycleEntry {
            instinct_id: instinct.id.as_str().to_owned(),
            from_status: instinct.status.clone(),
            to_status,
            reason: reason.into(),
            confidence_at_transition: instinct.confidence,
            bayesian_alpha: instinct.bayesian_alpha.unwrap_or(1.0),
            bayesian_beta: instinct.bayesian_beta.unwrap_or(1.0),
            observation_count: instinct.stats.times_applied + instinct.stats.times_failed,
            timestamp: date_now(),
        });
    }

    fn increment_weekly_counter_safe(&self, event: WeeklyEvent) {
        let _ = self.inner.storage.increment_weekly_counter(event);
    }
}
