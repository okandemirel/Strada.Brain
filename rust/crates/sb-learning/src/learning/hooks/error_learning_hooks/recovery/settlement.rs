//! What a resolution does to the rules: reinforcement, penalty, and the weak evidence against
//! what was shown and not used.

use std::future::Future;

use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
use sb_contracts::learning::types::{ErrorCategory, ErrorDetails, Instinct, InstinctStatus};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::admission::NON_APPLICATION_BETA;
use super::episodes::exposure_episode;
use super::evidence::ApplicationEvidence;
use super::hooks::{ErrorLearningHooks, Result};
use crate::host::call;
use crate::learning::pipeline::learning_pipeline::{GuidanceApplied, GuidanceNotApplied, ToolUse};

/// Verdict score a successfully resolved error credits its applied rule with.
const RESOLVED_VERDICT_SCORE: f64 = 0.9;

/// What `reinforceInstinct` is given.
#[derive(Clone, Debug, PartialEq)]
pub struct Reinforcement {
    pub error_context: ErrorContext,
    pub success: bool,
    pub verdict_score: Option<f64>,
}

/// What `penalizeInstinct` is given.
#[derive(Clone, Debug, PartialEq)]
pub struct FailedApplication {
    pub error_context: ErrorContext,
    pub reason: JsString,
}

/// The confidence an application moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConfidenceMovement {
    pub confidence_before: f64,
    pub confidence_after: f64,
}

impl ErrorLearningHooks {
    /// Reinforces an instinct after an application, and says how far it moved.
    pub fn reinforce_instinct(
        &self,
        instinct_id: &str,
        context: &Reinforcement,
    ) -> Result<Option<ConfidenceMovement>> {
        if !self.inner.enabled.get() {
            return Ok(None);
        }
        let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
            return Ok(None);
        };
        let updated =
            self.inner
                .scorer
                .update_confidence(&instinct, context.success, context.verdict_score);
        self.settle_instinct(&updated)?;
        Ok(Some(ConfidenceMovement {
            confidence_before: instinct.confidence,
            confidence_after: updated.confidence,
        }))
    }

    /// Penalizes an instinct after a failed application.
    pub fn penalize_instinct(&self, instinct_id: &str, context: &FailedApplication) -> Result<()> {
        if !self.inner.enabled.get() {
            return Ok(());
        }
        let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
            return Ok(());
        };
        let updated = self
            .inner
            .scorer
            .update_confidence(&instinct, false, Some(0.2));
        self.settle_instinct(&updated)?;

        // Recorded for pattern analysis.
        let mut input = Object::new();
        input.insert(JsString::from("instinctId"), Value::from(instinct_id));
        input.insert(JsString::from("action"), Value::String(instinct.action));
        self.inner.pipeline.observe_tool_use(&ToolUse {
            session_id: context.error_context.session_id.clone(),
            tool_name: context.error_context.tool_name.clone(),
            input,
            output: context.reason.clone(),
            success: false,
            error_details: Some(ErrorDetails {
                code: None,
                category: ErrorCategory::Unknown,
                message: context.reason.clone(),
                file: None,
                line: None,
                stack_trace: None,
                suggested_fixes: None,
                read_from: Object::new(),
            }),
        })?;
        Ok(())
    }

    /// The pipeline's state machine is the one lifecycle authority. A retired, superseded or
    /// held rule keeps its evidence and its status.
    fn settle_instinct(&self, instinct: &Instinct) -> Result<()> {
        if matches!(
            instinct.status,
            InstinctStatus::Deprecated | InstinctStatus::Evolved | InstinctStatus::Quarantined
        ) {
            self.inner.storage.update_instinct(instinct)?;
            return Ok(());
        }
        self.inner.pipeline.update_instinct_status(instinct)
    }

    pub(super) fn handle_successful_resolution(
        &self,
        resolution: ResolutionContext,
        applied: Option<String>,
        error_id: String,
        demonstrated: bool,
    ) -> impl Future<Output = Result<()>> + 'static {
        let hooks = self.clone();
        async move {
            if let Some(applied) = applied {
                let moved = hooks.reinforce_instinct(
                    &applied,
                    &Reinforcement {
                        error_context: resolution.error_context.clone(),
                        success: true,
                        verdict_score: Some(RESOLVED_VERDICT_SCORE),
                    },
                )?;
                // Said through the one judgement writer, but only for a demonstrated
                // application: matching wording is no observation.
                if let Some(moved) = moved
                    && demonstrated
                {
                    let exposed_at = hooks
                        .inner
                        .shown_guidance
                        .borrow()
                        .get(&error_id)
                        .map(|shown| shown.shown_at);
                    hooks
                        .inner
                        .pipeline
                        .note_guidance_applied(&GuidanceApplied {
                            session_id: resolution.error_context.session_id.clone(),
                            task_run_id: resolution.task_run_id.clone().filter(|r| !r.is_empty()),
                            instinct_id: applied,
                            exposed_at,
                            success: true,
                            verdict_score: RESOLVED_VERDICT_SCORE,
                            confidence_before: moved.confidence_before,
                            confidence_after: moved.confidence_after,
                            exposure_run_id: Some(exposure_episode(
                                &error_id,
                                resolution.error_context.task_run_id.as_deref(),
                            )),
                        })?;
                }
            } else if super::minting::describes_a_repair(&resolution) {
                call(hooks.consider_instinct_from_resolution(resolution)).await?;
            }
            Ok(())
        }
    }

    pub(super) fn handle_failed_resolution(
        &self,
        resolution: &ResolutionContext,
        applied: Option<&str>,
    ) -> Result<()> {
        if let Some(applied) = applied {
            self.penalize_instinct(
                applied,
                &FailedApplication {
                    error_context: resolution.error_context.clone(),
                    reason: resolution.action.clone(),
                },
            )?;
        }
        Ok(())
    }

    /// Weak evidence against every rule this run was shown and did not use: its action was
    /// never tried, so only the posterior shifts.
    pub(super) fn record_non_applications(
        &self,
        error_id: &str,
        resolution: &ResolutionContext,
        evidence: &ApplicationEvidence,
    ) -> Result<()> {
        let shown = self.inner.shown_guidance.borrow_mut().remove(error_id);
        let Some(shown) = shown.filter(|s| !s.instinct_ids.is_empty()) else {
            return Ok(());
        };
        // No explicit, complete report, no penalty.
        if !evidence.demonstrated {
            return Ok(());
        }
        for instinct_id in &shown.instinct_ids {
            if evidence.applied.contains(instinct_id) {
                continue;
            }
            // The pipeline holds the run's credit, so it alone can keep one exposure to one row.
            self.inner
                .pipeline
                .note_guidance_not_applied(&GuidanceNotApplied {
                    session_id: resolution.error_context.session_id.clone(),
                    task_run_id: resolution.task_run_id.clone().filter(|r| !r.is_empty()),
                    instinct_id: instinct_id.clone(),
                    exposed_at: Some(shown.shown_at),
                    beta_delta: NON_APPLICATION_BETA,
                    exposure_run_id: Some(exposure_episode(
                        error_id,
                        resolution.error_context.task_run_id.as_deref(),
                    )),
                })?;
        }
        Ok(())
    }
}
