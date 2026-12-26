//! What callers report: tool events, trajectories, corrections and teachings.

use std::collections::HashSet;
use std::future::Future;

use sb_contracts::core::event_bus::{ToolErrorDetails, ToolResultEvent};
use sb_contracts::learning::error_signature::to_signature_error_details;
use sb_contracts::learning::types::{
    CONFIDENCE_THRESHOLDS, CorrectionRecord, ErrorDetails, InstinctStatus, InstinctType, JudgeType,
    Observation, ObservationType, ScopeType, Trajectory, TrajectoryOutcome, TrajectoryStep,
    VerdictDimensions,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;

use super::creation::{extract_trigger_pattern, sanitize_pattern};
use super::facade::{LearningPipeline, Result};
use super::miners::{InlineResult, PendingResolution, observation_id};
use super::repair::{is_repair_of, repair_target};
use super::run_credit::{is_instinct_relevant_to_tool, run_credit_key};
use super::{ConsiderInstinct, NewInstinct, PartialDimensions, VerdictSubmission};
use crate::host::{call, date_now, random_uuid};
use crate::learning::feedback::learned_text::{MAX_LEARNED_TEXT_CHARS, cap_learned_text};

/// How long after a failure a success can be its repair.
const RESOLUTION_LINK_WINDOW_MS: f64 = 5.0 * 60.0 * 1000.0;
/// The verdict score from which a verdict counts as a success.
const HIGH_VERDICT_SCORE: f64 = 0.7;
const PERFECT_VERDICT_SCORE: f64 = 1.0;

/// The parameters of `observeToolUse`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolUse {
    pub session_id: String,
    pub tool_name: String,
    pub input: Object,
    pub output: JsString,
    pub success: bool,
    pub error_details: Option<ErrorDetails>,
}

/// The parameters of `observeCorrection`.
#[derive(Clone, Debug, PartialEq)]
pub struct CorrectionObservation {
    pub session_id: String,
    pub tool_name: String,
    pub original_input: Object,
    pub original_output: JsString,
    pub correction: JsString,
}

/// The parameters of `recordTrajectory`.
#[derive(Clone, Debug, PartialEq)]
pub struct TrajectoryRecord {
    pub session_id: String,
    pub chat_id: Option<String>,
    pub task_run_id: Option<String>,
    /// The owner replay retrieval is scoped to.
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub task_description: JsString,
    pub steps: Vec<TrajectoryStep>,
    pub outcome: TrajectoryOutcome,
    pub applied_instinct_ids: Option<Vec<String>>,
}

/// The details of an event, as the value the signature is read from.
fn event_details_value(details: &ToolErrorDetails) -> Value {
    let mut object = Object::new();
    if let Some(code) = &details.code {
        object.insert(JsString::from("code"), Value::from(code.as_str()));
    }
    object.insert(
        JsString::from("category"),
        Value::from(details.category.as_str()),
    );
    object.insert(
        JsString::from("message"),
        Value::String(details.message.clone()),
    );
    if let Some(file) = &details.file {
        object.insert(JsString::from("file"), Value::from(file.as_str()));
    }
    if let Some(line) = details.line {
        object.insert(JsString::from("line"), Value::Number(line));
    }
    Value::Object(object)
}

impl LearningPipeline {
    /// Observations are recorded by the event bus path; here only the error pattern is.
    pub fn observe_tool_use(&self, params: &ToolUse) -> Result<()> {
        if !params.success
            && let Some(details) = &params.error_details
        {
            self.record_error_pattern(details)?;
        }
        Ok(())
    }

    /// The future is `async`: start it.
    pub fn observe_correction(
        &self,
        params: CorrectionObservation,
    ) -> impl Future<Output = Result<()>> + 'static {
        let pipeline = self.clone();
        async move {
            let observation = Observation {
                id: observation_id(),
                r#type: ObservationType::Correction,
                session_id: params.session_id,
                chat_id: None,
                tool_name: Some(params.tool_name.clone()),
                input: Some(params.original_input),
                output: Some(params.original_output.clone()),
                success: None,
                error_details: None,
                correction: Some(params.correction.clone()),
                feedback: None,
                timestamp: date_now(),
                // Instinct creation runs inline below, so the row is processed as written.
                processed: true,
                trajectory_id: None,
            };
            pipeline.inner.storage.record_observation(observation)?;
            pipeline.inner.storage.flush()?;

            let mut consider = ConsiderInstinct::new(
                InstinctType::Correction,
                extract_trigger_pattern(&params.original_output),
                params.correction,
            );
            consider.tool_name = Some(params.tool_name);
            call(pipeline.consider_instinct_creation(consider)).await?;
            Ok(())
        }
    }

    /// The whole pipeline for one tool result: observe, process, note the credit, detect. The
    /// future is `async`: start it.
    pub fn handle_tool_result(
        &self,
        event: ToolResultEvent,
    ) -> impl Future<Output = Result<()>> + 'static {
        let pipeline = self.clone();
        async move { pipeline.handle(event).await }
    }

    async fn handle(self, event: ToolResultEvent) -> Result<()> {
        // Validated here as well as at the producer: only the signature survives, so no tool
        // output reaches patterns or instincts.
        let error_details = if event.success {
            None
        } else {
            event
                .error_details
                .as_ref()
                .and_then(|d| to_signature_error_details(&event_details_value(d), None))
        };
        let observation = Observation {
            id: observation_id(),
            r#type: if event.success {
                ObservationType::Success
            } else {
                ObservationType::Error
            },
            session_id: event.session_id.clone(),
            chat_id: None,
            tool_name: Some(event.tool_name.clone()),
            input: Some(event.input.clone()),
            output: Some(event.output.clone()),
            success: Some(event.success),
            error_details: error_details.clone(),
            correction: None,
            feedback: None,
            timestamp: date_now(),
            processed: false,
            trajectory_id: None,
        };
        self.inner.storage.record_observation(observation.clone())?;

        // Error to repair chains, keyed by run, session and tool: another session's or a
        // sibling run's success repairs nothing here.
        let key = format!(
            "{}:{}",
            run_credit_key(&event.session_id, event.task_run_id.as_deref()),
            event.tool_name
        );
        let input = Value::Object(event.input.clone());
        if !event.success {
            let pending = PendingResolution {
                error_observation: observation.clone(),
                timestamp: date_now(),
                target: repair_target(&input),
            };
            let mut map = self.inner.pending_resolutions.borrow_mut();
            match map.get_mut(&key) {
                Some(slot) => *slot = pending,
                None => {
                    map.insert(key, pending);
                }
            }
        } else {
            let pending = self.inner.pending_resolutions.borrow().get(&key).cloned();
            // A repair acts on the same target or re-runs the same operation.
            if let Some(pending) = pending {
                let elapsed = date_now() - pending.timestamp;
                let target = repair_target(&input);
                if elapsed >= RESOLUTION_LINK_WINDOW_MS {
                    self.inner.pending_resolutions.borrow_mut().remove(&key);
                } else if is_repair_of(pending.target.as_ref(), target.as_ref()) {
                    self.inner.pending_resolutions.borrow_mut().remove(&key);
                    call(self.record_auto_resolution(
                        pending.error_observation,
                        observation.clone(),
                        event.tool_name.clone(),
                        target,
                    ))
                    .await?;
                }
                // Otherwise the pending error stays for the call that does repair it.
            }
        }

        // The error pattern is recorded here, as the startup drain records it.
        let id = observation.id.clone();
        call(self.process_observation(observation)).await?;
        // Flushed before it is marked, which is a direct update.
        self.inner.storage.flush()?;
        self.inner.storage.mark_observations_processed(&[id])?;

        // Idempotent: already done at emit time for events of the bus.
        self.note_applied_instinct_credit(&event)?;

        // Awaited, so what it creates is stored before the queue hands over the next event.
        call(self.detect_pattern_inline(InlineResult {
            session_id: event.session_id,
            tool_name: event.tool_name,
            success: event.success,
            error_details,
        }))
        .await
    }

    pub fn record_trajectory(&self, params: TrajectoryRecord) -> Result<()> {
        // Trajectory-level credit: off by default, and no production caller passes ids.
        let credit_ids = match &params.applied_instinct_ids {
            Some(ids) if self.inner.config.trajectory_level_credit && !ids.is_empty() => {
                self.compute_trajectory_credit_ids(ids, &params.steps)?
            }
            _ => Vec::new(),
        };

        let trajectory = Trajectory {
            id: format!("traj_{}", random_uuid()),
            session_id: params.session_id,
            chat_id: params.chat_id.filter(|c| !c.is_empty()),
            task_run_id: params.task_run_id,
            user_id: params.user_id,
            project_id: params.project_id,
            task_description: params.task_description,
            steps: params.steps,
            outcome: params.outcome,
            applied_instinct_ids: credit_ids,
            created_at: date_now(),
            processed: false,
            processing_metadata: None,
        };

        self.inner.storage.create_trajectory(trajectory.clone())?;
        // The trajectory must be in the database for what follows.
        self.inner.storage.flush()?;

        // A verdict names what it measured: a trajectory without steps earns none.
        if trajectory.outcome.success
            && !trajectory.outcome.had_errors
            && !trajectory.steps.is_empty()
        {
            self.auto_generate_verdict(&trajectory)?;
        }
        Ok(())
    }

    /// The participating instincts the per-tool-result path never credited: those relevant to
    /// no tool the run used.
    fn compute_trajectory_credit_ids(
        &self,
        participating: &[String],
        steps: &[TrajectoryStep],
    ) -> Result<Vec<String>> {
        let mut disjoint = Vec::new();
        let mut seen = HashSet::new();
        for instinct_id in participating {
            if !seen.insert(instinct_id.as_str()) {
                continue;
            }
            let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
                continue;
            };
            if steps
                .iter()
                .any(|step| is_instinct_relevant_to_tool(&instinct, &step.tool_name))
            {
                continue;
            }
            disjoint.push(instinct_id.clone());
        }
        Ok(disjoint)
    }

    pub(super) fn update_instincts_from_verdict(
        &self,
        trajectory_id: &str,
        score: f64,
    ) -> Result<()> {
        let Some(trajectory) = self.inner.storage.get_trajectory(trajectory_id)? else {
            return Ok(());
        };
        for instinct_id in &trajectory.applied_instinct_ids {
            let Some(instinct) = self.inner.storage.get_instinct(instinct_id)? else {
                continue;
            };
            let updated = self.inner.scorer.update_confidence(
                &instinct,
                score >= HIGH_VERDICT_SCORE,
                Some(score),
            );
            self.inner.storage.update_instinct(&updated)?;
        }
        Ok(())
    }

    fn auto_generate_verdict(&self, trajectory: &Trajectory) -> Result<()> {
        let dimensions = VerdictDimensions {
            efficiency: if trajectory.outcome.total_steps < 5.0 {
                0.9
            } else {
                0.7
            },
            correctness: PERFECT_VERDICT_SCORE,
            quality: 0.8,
            best_practices: 0.8,
            innovation: None,
            maintainability: None,
        };
        let score = (dimensions.efficiency
            + dimensions.correctness
            + dimensions.quality
            + dimensions.best_practices)
            / 4.0;

        self.submit_verdict(VerdictSubmission {
            trajectory_id: trajectory.id.clone(),
            judge_type: JudgeType::Automated,
            score,
            dimensions: PartialDimensions {
                efficiency: Some(dimensions.efficiency),
                correctness: Some(dimensions.correctness),
                quality: Some(dimensions.quality),
                best_practices: Some(dimensions.best_practices),
            },
            feedback: Some("Auto-generated verdict for clean successful trajectory".into()),
        })?;

        self.note_clean_success_verdict(trajectory, score)
    }

    /// Stores an explicit user teaching as a new instinct, and gives its id.
    pub fn teach_explicit(
        &self,
        content: &JsString,
        scope_type: ScopeType,
        user_id: Option<&str>,
    ) -> Result<String> {
        let instinct = self.create_instinct(NewInstinct {
            name: format!("teaching:explicit:{}", number_to_string(date_now())).into(),
            r#type: InstinctType::UserTeaching,
            status: InstinctStatus::Active,
            confidence: 0.7,
            trigger_pattern: sanitize_pattern(content),
            // Rendered into system prompts: a bounded summary.
            action: cap_learned_text(content, MAX_LEARNED_TEXT_CHARS),
            context_conditions: Vec::new(),
            scope_type: Some(scope_type),
            user_id: user_id.map(str::to_owned),
        })?;
        Ok(instinct.id)
    }

    /// Records a user correction and considers an instinct from it. The future is `async`:
    /// start it.
    pub fn record_correction(
        &self,
        record: CorrectionRecord,
    ) -> impl Future<Output = Result<()>> + 'static {
        let pipeline = self.clone();
        async move {
            // The correction becomes an action rendered into prompts: a bounded summary.
            let params = CorrectionRecord {
                original: cap_learned_text(&record.original, MAX_LEARNED_TEXT_CHARS),
                corrected: cap_learned_text(&record.corrected, MAX_LEARNED_TEXT_CHARS),
                ..record
            };
            // Recorded as feedback too: an unmeaningful trigger makes no instinct, and then
            // this row is the only trace.
            let Some(handler) = pipeline.inner.feedback_handler.get() else {
                return Ok(());
            };
            handler.handle_correction(&params)?;
            let mut consider = ConsiderInstinct::new(
                InstinctType::Correction,
                sanitize_pattern(&params.corrected),
                params.corrected,
            );
            consider.scope_type = Some(ScopeType::User);
            // Scoped to the person who made it.
            consider.user_id = params.user_id;
            consider.confidence = Some(CONFIDENCE_THRESHOLDS::MAX_INITIAL);
            call(pipeline.consider_instinct_creation(consider)).await?;
            Ok(())
        }
    }
}
