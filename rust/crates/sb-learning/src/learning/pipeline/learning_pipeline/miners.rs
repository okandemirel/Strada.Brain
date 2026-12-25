//! What is learned without being told: inline detection over a session's recent results, the
//! batch over unprocessed rows, and the repair that followed a failure.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;

use sb_contracts::learning::error_signature::{error_signature_message, to_error_signature};
use sb_contracts::learning::types::{
    ContextConditionType, ErrorDetails, Instinct, InstinctType, Observation, ObservationType,
    Trajectory, TrajectoryStep, TrajectoryStepResult,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::creation::{condition, extract_trigger_pattern};
use super::facade::{LearningPipeline, Result};
use super::repair::RepairTarget;
use super::{ConsiderInstinct, DetectionRun as Run};
use crate::host::{call, date_now, random_uuid};
use crate::learning::storage::json_records::error_details_value;

/// Inline-detection windows kept; the least recently touched session goes first.
const MAX_INLINE_WINDOWS: usize = 256;

/// What the detection batch did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DetectionRun {
    pub instincts_created: f64,
    pub patterns_detected: f64,
}

/// One result of a session, as inline detection reads it.
pub(super) struct Observed {
    tool_name: String,
    error_pattern: Option<String>,
}

pub(super) type Window = Rc<RefCell<Vec<Observed>>>;

/// A failure waiting for its repair.
#[derive(Clone)]
pub(super) struct PendingResolution {
    pub(super) error_observation: Observation,
    pub(super) timestamp: f64,
    /// What the failing call acted on; only a success on the same thing repairs it.
    pub(super) target: Option<RepairTarget>,
}

/// What `detectPatternInline` is given.
pub(super) struct InlineResult {
    pub(super) session_id: String,
    pub(super) tool_name: String,
    pub(super) success: bool,
    pub(super) error_details: Option<ErrorDetails>,
}

pub(super) fn observation_id() -> String {
    format!("obs_{}", random_uuid())
}

/// `JSON.stringify({ description })`.
fn described(description: JsString) -> Result<JsString> {
    let mut object = Object::new();
    object.insert(JsString::from("description"), Value::String(description));
    Ok(json::stringify(&Value::Object(object))?.into())
}

/// The names of the calls in `calls`, joined by `->`.
fn sequence(calls: &[Observed]) -> String {
    calls
        .iter()
        .map(|o| o.tool_name.as_str())
        .collect::<Vec<_>>()
        .join("->")
}

impl LearningPipeline {
    /// Processes what previous sessions left unprocessed. The future is `async`: start it.
    pub fn run_detection_batch(&self) -> impl Future<Output = Result<Run>> + 'static {
        let pipeline = self.clone();
        async move { pipeline.detection_batch().await }
    }

    async fn detection_batch(self) -> Result<Run> {
        let mut run = Run::default();
        let inner = &self.inner;
        if !inner.config.enabled {
            return Ok(run);
        }

        let observations = inner
            .storage
            .get_unprocessed_observations(Some(inner.config.batch_size))?;
        for observation in &observations {
            if call(self.process_observation(observation.clone())).await? {
                run.patterns_detected += 1.0;
            }
        }
        let ids: Vec<String> = observations.into_iter().map(|o| o.id).collect();
        inner.storage.mark_observations_processed(&ids)?;

        let trajectories = inner
            .storage
            .get_unprocessed_trajectories(Some(inner.config.batch_size))?;
        for trajectory in &trajectories {
            if let Some(instinct) =
                call(self.extract_instinct_from_trajectory(trajectory.clone())).await?
            {
                self.check_scope_promotion(&instinct);
                self.enqueue_embedding(&instinct);
                run.instincts_created += 1.0;
            }
        }
        let ids: Vec<String> = trajectories.into_iter().map(|t| t.id).collect();
        inner.storage.mark_trajectories_processed(&ids)?;

        Ok(run)
    }

    pub(super) fn detect_pattern_inline(
        &self,
        result: InlineResult,
    ) -> impl Future<Output = Result<()>> + 'static {
        let pipeline = self.clone();
        async move { pipeline.detect(result).await }
    }

    async fn detect(self, result: InlineResult) -> Result<()> {
        let batch = self.inner.config.batch_size;
        let window_size = if batch != 0.0 && !batch.is_nan() {
            batch * 2.0
        } else {
            20.0
        };
        // A recurring error is identified by its structured signature alone, and only one with
        // a diagnostic code.
        let signature = if result.success {
            None
        } else {
            result
                .error_details
                .as_ref()
                .and_then(|d| to_error_signature(&error_details_value(d), None))
        };
        let error_pattern = signature
            .filter(|s| s.code.as_deref().is_some_and(|c| !c.is_empty()))
            .map(|s| error_signature_message(&s));

        let window = {
            let mut windows = self.inner.recent_observations.borrow_mut();
            let window = windows.remove(&result.session_id).unwrap_or_default();
            windows.insert(result.session_id.clone(), window.clone());
            if windows.len() > MAX_INLINE_WINDOWS {
                windows.pop_front();
            }
            window
        };

        {
            let mut entries = window.borrow_mut();
            entries.push(Observed {
                tool_name: result.tool_name.clone(),
                error_pattern: error_pattern.clone(),
            });
            let len = entries.len() as f64;
            if len > window_size {
                // `splice(0, length - windowSize)`.
                let excess = (len - window_size).trunc().clamp(0.0, len) as usize;
                entries.drain(..excess);
            }
        }

        let min_observations = self.inner.config.min_observations_before_learning;
        if (window.borrow().len() as f64) < min_observations {
            return Ok(());
        }

        // The same error pattern three times.
        if let Some(pattern) = &error_pattern {
            let count = window
                .borrow()
                .iter()
                .filter(|o| o.error_pattern.as_ref() == Some(pattern))
                .count();
            if count >= 3 {
                let mut params = ConsiderInstinct::new(
                    InstinctType::ErrorPattern,
                    pattern.as_str(),
                    described(format!("Recurring error: {pattern}").into())?,
                );
                params.tool_name = Some(result.tool_name.clone());
                call(self.create_inline_instinct(params)).await;
            }
        }

        // The same sequence of three tools three times.
        let workflow = {
            let entries = window.borrow();
            if entries.len() >= 9 {
                let recent = sequence(&entries[entries.len() - 3..]);
                let seen = entries.windows(3).filter(|w| sequence(w) == recent).count();
                (seen >= 3).then_some(recent)
            } else {
                None
            }
        };
        if let Some(recent) = workflow {
            let params = ConsiderInstinct::new(
                InstinctType::WorkflowPattern,
                recent.as_str(),
                described(format!("Common workflow: {recent}").into())?,
            );
            call(self.create_inline_instinct(params)).await;
        }
        Ok(())
    }

    /// Inline detection is best-effort: a failed creation does not fail the event.
    fn create_inline_instinct(
        &self,
        params: ConsiderInstinct,
    ) -> impl Future<Output = ()> + 'static {
        let pipeline = self.clone();
        async move {
            let r#type = params.r#type.clone();
            if let Err(error) = call(pipeline.consider_instinct_creation(params)).await {
                let mut meta = Meta::new();
                meta.insert("type", r#type.as_str());
                meta.insert("error", error.to_string());
                let _ = get_logger_safe().debug("inline instinct creation failed", Some(meta));
            }
        }
    }

    pub(super) fn process_observation(
        &self,
        observation: Observation,
    ) -> impl Future<Output = Result<bool>> + 'static {
        let pipeline = self.clone();
        async move {
            match observation.r#type {
                ObservationType::Error => {
                    if let Some(details) = &observation.error_details {
                        pipeline.record_error_pattern(details)?;
                    }
                    Ok(true)
                }
                ObservationType::Correction => {
                    if let Some(correction) =
                        observation.correction.clone().filter(|c| !c.is_empty())
                    {
                        let output = observation.output.clone().unwrap_or_default();
                        let mut params = ConsiderInstinct::new(
                            InstinctType::Correction,
                            extract_trigger_pattern(&output),
                            correction,
                        );
                        params.tool_name = observation.tool_name.clone();
                        call(pipeline.consider_instinct_creation(params)).await?;
                    }
                    Ok(true)
                }
                _ => Ok(false),
            }
        }
    }

    /// The first failed step that a successful one follows, as an error_fix instinct.
    pub(super) fn extract_instinct_from_trajectory(
        &self,
        trajectory: Trajectory,
    ) -> impl Future<Output = Result<Option<Instinct>>> + 'static {
        let pipeline = self.clone();
        async move {
            if !trajectory.outcome.success {
                return Ok(None);
            }
            for pair in trajectory.steps.windows(2) {
                let [step, next] = pair else {
                    continue;
                };
                let TrajectoryStepResult::Error { error } = &step.result else {
                    continue;
                };
                if next.result.kind() != Some("success") {
                    continue;
                }
                let mut params = ConsiderInstinct::new(
                    InstinctType::ErrorFix,
                    error.message.clone(),
                    step_to_action(next)?,
                );
                params.tool_name = Some(step.tool_name.clone());
                params.context_conditions = Some(vec![
                    condition(
                        ContextConditionType::ErrorCode,
                        error.code.as_deref().unwrap_or("unknown"),
                    ),
                    condition(ContextConditionType::ToolName, step.tool_name.as_str()),
                ]);
                return call(pipeline.consider_instinct_creation(params)).await;
            }
            Ok(None)
        }
    }

    /// A tool succeeded after a prior failure on the same target: an observation of the
    /// correction, and an instinct considered from the pair.
    pub(super) fn record_auto_resolution(
        &self,
        error: Observation,
        success: Observation,
        tool_name: String,
        target: Option<RepairTarget>,
    ) -> impl Future<Output = Result<()>> + 'static {
        let pipeline = self.clone();
        async move {
            let error_output = error.output.unwrap_or_default();
            let mut correction =
                JsString::from(format!("Auto-resolved: {tool_name} failed with \"").as_str());
            correction.push(&error_output.slice(0, Some(100)));
            correction.push_str("\" then succeeded with \"");
            correction.push(
                &success
                    .output
                    .clone()
                    .unwrap_or_default()
                    .slice(0, Some(100)),
            );
            correction.push_str("\"");

            let resolution = Observation {
                id: observation_id(),
                r#type: ObservationType::Correction,
                session_id: success.session_id,
                chat_id: None,
                tool_name: success.tool_name,
                input: success.input,
                output: success.output,
                success: None,
                error_details: None,
                correction: Some(correction),
                feedback: None,
                timestamp: date_now(),
                // The instinct is considered inline below.
                processed: true,
                trajectory_id: None,
            };
            pipeline.inner.storage.record_observation(resolution)?;
            pipeline.inner.storage.flush()?;

            let pattern = extract_trigger_pattern(&error_output);
            if pattern.is_empty() {
                return Ok(());
            }
            // The action names the operation that repaired the failure; a file body is never an
            // instruction.
            let raw = match &target {
                Some(RepairTarget::Command(command)) => {
                    let mut text = JsString::from("re-run `");
                    text.push(&command.slice(0, Some(200)));
                    text.push_str("`");
                    text
                }
                Some(RepairTarget::Path(path)) => {
                    let mut text = JsString::from(format!("re-run {tool_name} on ").as_str());
                    text.push(&path.slice(0, Some(200)));
                    text.push_str(" once the cause is removed");
                    text
                }
                None => "retry with corrected input".into(),
            };
            let mut action = JsString::from(
                format!("When {tool_name} fails with this pattern, the resolution was to ")
                    .as_str(),
            );
            action.push(&sanitize_prompt_injection(raw.slice(0, Some(300)))?);
            let mut params = ConsiderInstinct::new(InstinctType::ErrorFix, pattern, action);
            params.tool_name = Some(tool_name);
            call(pipeline.consider_instinct_creation(params)).await?;
            Ok(())
        }
    }
}

fn step_to_action(step: &TrajectoryStep) -> Result<JsString> {
    let output = match &step.result {
        TrajectoryStepResult::Success { output, .. } => output.clone(),
        _ => JsString::default(),
    };
    let mut object = Object::new();
    object.insert(
        JsString::from("tool"),
        Value::String(step.tool_name.as_str().into()),
    );
    object.insert(JsString::from("input"), Value::Object(step.input.clone()));
    object.insert(JsString::from("output"), Value::String(output));
    Ok(json::stringify(&Value::Object(object))?.into())
}
