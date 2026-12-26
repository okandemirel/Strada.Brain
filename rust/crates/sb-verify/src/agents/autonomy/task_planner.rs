//! `agents/autonomy/task-planner.ts`: the state a task injects into the prompt, and the
//! trajectory it records.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_contracts::learning::types::{
    ErrorCategory, ErrorDetails, TrajectoryOutcome, TrajectoryPhaseReplay, TrajectoryReplayContext,
    TrajectoryStep, TrajectoryStepResult,
};
use sb_contracts::traits::{LearningSink, LearningSinkRecordTrajectoryParams};
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_js::{JsString, trim};

use super::constants::{MUTATION_TOOLS, is_verification_tool_name};
use super::executed_tools::expand_executed_tool_calls;
use super::review_text::{join, js, trim as trim_js};

const MAX_ERROR_HISTORY: usize = 10;
const VERIFY_THRESHOLD: u32 = 2;
const STALL_THRESHOLD: u32 = 3;
const DEFAULT_ITERATION_BUDGET: f64 = 50.0;
const BUDGET_WARNING_RATIO: f64 = 0.8;
/// Compiles headlessly, needs no Editor and no solution file.
const DEFAULT_BUILD_TOOL: &str = "unity_verify_change";

#[derive(Clone, Debug, PartialEq)]
pub struct TaskState {
    pub mutations_since_verify: u32,
    pub consecutive_errors: u32,
    pub build_verified: bool,
    pub iterations_used: u32,
    pub budget_window_iterations_used: u32,
    pub error_history: Vec<JsString>,
    pub session_id: String,
    pub task_description: JsString,
}

#[derive(Default)]
pub struct TaskPlannerOptions {
    pub iteration_budget: Option<f64>,
    /// Which tool the verify checkpoint names.
    pub build_tool_name: Option<String>,
}

pub struct StartTaskParams {
    pub session_id: String,
    pub chat_id: Option<String>,
    pub user_id: Option<String>,
    pub project_id: Option<String>,
    pub task_description: JsString,
    pub learning_pipeline: Option<Rc<dyn LearningSink>>,
}

#[derive(Default)]
pub struct EndTaskParams {
    pub success: bool,
    pub final_output: Option<JsString>,
    pub had_errors: bool,
    pub error_count: f64,
    pub applied_instinct_ids: Option<Vec<String>>,
    pub suppress_trajectory_record: bool,
}

#[derive(Default)]
struct Owner {
    user_id: Option<String>,
    project_id: Option<String>,
}

pub struct TaskPlanner {
    mutations_since_verify: u32,
    consecutive_errors: u32,
    build_verified: bool,
    build_tool_name: String,
    iterations_used: u32,
    budget_window_iterations_used: u32,
    error_history: Vec<JsString>,
    session_id: String,
    chat_id: Option<String>,
    owner: Owner,
    task_description: JsString,
    task_run_id: String,
    is_task_active: bool,
    /// Kept across `reset`, and across a `start_task` that names none.
    learning_pipeline: Option<Rc<dyn LearningSink>>,
    trajectory_steps: Vec<TrajectoryStep>,
    trajectory_start_time: f64,
    trajectory_replay_context: Option<TrajectoryReplayContext>,
    iteration_budget: f64,
    budget_warning_threshold: f64,
}

impl Default for TaskPlanner {
    fn default() -> Self {
        Self::new(TaskPlannerOptions::default())
    }
}

/// `Math.max(1, n)`: NaN stays.
fn at_least_one(n: f64) -> f64 {
    if n.is_nan() { n } else { n.max(1.0) }
}

/// `crypto.randomUUID()`.
fn random_uuid() -> Result<String, AppError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| AppError::new(e.to_string()))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let part = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32)
    ))
}

/// The members of `input` that JSON can carry.
fn to_json_object(input: &Object) -> Object {
    input
        .iter()
        .filter(|(_, v)| !matches!(v, Value::Undefined))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

impl TaskPlanner {
    pub fn new(options: TaskPlannerOptions) -> Self {
        let iteration_budget =
            at_least_one(options.iteration_budget.unwrap_or(DEFAULT_ITERATION_BUDGET));
        let warning = (iteration_budget * BUDGET_WARNING_RATIO).ceil();
        let budget_warning_threshold = at_least_one(if warning.is_nan() {
            warning
        } else {
            iteration_budget.min(warning)
        });
        Self {
            mutations_since_verify: 0,
            consecutive_errors: 0,
            build_verified: false,
            build_tool_name: options
                .build_tool_name
                .unwrap_or_else(|| DEFAULT_BUILD_TOOL.to_owned()),
            iterations_used: 0,
            budget_window_iterations_used: 0,
            error_history: Vec::new(),
            session_id: String::new(),
            chat_id: None,
            owner: Owner::default(),
            task_description: JsString::new(),
            task_run_id: String::new(),
            is_task_active: false,
            learning_pipeline: None,
            trajectory_steps: Vec::new(),
            trajectory_start_time: 0.0,
            trajectory_replay_context: None,
            iteration_budget,
            budget_warning_threshold,
        }
    }

    /// Reset for a new task.
    pub fn reset(&mut self) {
        self.mutations_since_verify = 0;
        self.consecutive_errors = 0;
        self.build_verified = false;
        self.iterations_used = 0;
        self.budget_window_iterations_used = 0;
        self.error_history.clear();
        self.session_id.clear();
        self.chat_id = None;
        self.owner = Owner::default();
        self.task_description = JsString::new();
        self.task_run_id.clear();
        self.is_task_active = false;
        self.trajectory_steps.clear();
        self.trajectory_start_time = 0.0;
        self.trajectory_replay_context = None;
    }

    pub fn start_task(&mut self, params: StartTaskParams) -> Result<(), AppError> {
        self.reset();
        self.session_id = params.session_id;
        self.chat_id = params.chat_id;
        self.owner = Owner {
            user_id: params.user_id,
            project_id: params.project_id,
        };
        self.task_description = params.task_description;
        self.task_run_id = format!("taskrun_{}", random_uuid()?);
        self.is_task_active = true;
        self.trajectory_start_time = sb_rt::date_now();
        if let Some(pipeline) = params.learning_pipeline {
            self.learning_pipeline = Some(pipeline);
        }
        Ok(())
    }

    /// End the current task and record its trajectory. A sink that fails leaves the task active.
    pub fn end_task(&mut self, params: EndTaskParams) -> Result<(), AppError> {
        if !self.is_task_active {
            return Ok(());
        }
        let ratio = f64::from(self.budget_window_iterations_used) / self.iteration_budget;
        let completion_rate = if ratio.is_nan() {
            ratio
        } else {
            ratio.min(1.0)
        };
        let outcome = TrajectoryOutcome {
            success: params.success,
            final_output: params.final_output,
            total_steps: f64::from(self.iterations_used),
            had_errors: params.had_errors,
            error_count: params.error_count,
            duration_ms: sb_rt::date_now() - self.trajectory_start_time,
            completion_rate,
            replay_context: self.trajectory_replay_context.clone(),
            read_from: Object::new(),
        };
        if let Some(pipeline) = &self.learning_pipeline
            && !params.suppress_trajectory_record
        {
            pipeline.record_trajectory(LearningSinkRecordTrajectoryParams {
                session_id: self.session_id.clone(),
                chat_id: self.chat_id.clone(),
                task_run_id: Some(self.task_run_id.clone()).filter(|id| !id.is_empty()),
                user_id: self.owner.user_id.clone(),
                project_id: self.owner.project_id.clone(),
                // The sink's description is UTF-8 text.
                task_description: self.task_description.to_string_lossy(),
                steps: self.trajectory_steps.clone(),
                outcome,
                applied_instinct_ids: params.applied_instinct_ids,
            })?;
        }
        self.is_task_active = false;
        Ok(())
    }

    pub fn get_task_started_at(&self) -> Option<f64> {
        Some(self.trajectory_start_time).filter(|t| *t != 0.0)
    }

    pub fn get_task_run_id(&self) -> Option<&str> {
        Some(self.task_run_id.as_str()).filter(|id| !id.is_empty())
    }

    /// Attach the context the trajectory is recorded with when the task ends.
    pub fn attach_replay_context(&mut self, context: Option<&TrajectoryReplayContext>) {
        let Some(context) = context else {
            self.trajectory_replay_context = None;
            return;
        };
        let filled = |t: &Option<String>| {
            t.as_deref()
                .map(|t| trim(t).to_owned())
                .filter(|t| !t.is_empty())
        };
        let filled_js = |t: &Option<JsString>| t.as_ref().map(trim_js).filter(|t| !t.is_empty());
        let learned_insights: Vec<JsString> = context
            .learned_insights
            .iter()
            .flatten()
            .map(trim_js)
            .filter(|t| !t.is_empty())
            .take(4)
            .collect();
        let at_least_zero = |n: Option<f64>| n.map(|n| if n.is_nan() { n } else { n.max(0.0) });
        let phase_telemetry: Vec<TrajectoryPhaseReplay> = context
            .phase_telemetry
            .iter()
            .flatten()
            .filter_map(|phase| {
                let provider = trim(&phase.provider);
                (!provider.is_empty()).then(|| TrajectoryPhaseReplay {
                    provider: provider.to_owned(),
                    model: filled(&phase.model),
                    retry_count: at_least_zero(phase.retry_count),
                    rollback_depth: at_least_zero(phase.rollback_depth),
                    read_from: Object::new(),
                    ..phase.clone()
                })
            })
            .take(12)
            .collect();
        self.trajectory_replay_context = Some(TrajectoryReplayContext {
            project_world_fingerprint: filled(&context.project_world_fingerprint),
            project_world_summary: filled_js(&context.project_world_summary),
            branch_summary: filled_js(&context.branch_summary),
            verifier_summary: filled_js(&context.verifier_summary),
            learned_insights: Some(learned_insights),
            phase_telemetry: Some(phase_telemetry),
            read_from: Object::new(),
        });
    }

    /// Track a completed tool call.
    pub fn track_tool_call(
        &mut self,
        tool_name: &str,
        is_error: bool,
        input: Option<&Object>,
        output: Option<&JsString>,
        metadata: Option<&Object>,
    ) {
        let empty = Object::new();
        let result = ToolResult {
            tool_call_id: "planner-track".into(),
            content: output.cloned().unwrap_or_default(),
            is_error: Some(is_error),
            metadata: metadata.cloned(),
        };
        for executed in expand_executed_tool_calls(tool_name, input.unwrap_or(&empty), &result) {
            self.iterations_used += 1;
            self.budget_window_iterations_used += 1;
            if MUTATION_TOOLS.contains(&executed.tool_name.as_str()) {
                self.mutations_since_verify += 1;
                self.build_verified = false;
            }
            let verification = is_verification_tool_name(&executed.tool_name);
            if verification && !executed.is_error {
                self.mutations_since_verify = 0;
                self.build_verified = true;
                self.consecutive_errors = 0;
            }
            if executed.is_error {
                self.consecutive_errors += 1;
            } else if !verification {
                self.consecutive_errors = 0;
            }
        }

        if !self.is_task_active {
            return;
        }
        let result = if is_error {
            TrajectoryStepResult::Error {
                error: Box::new(ErrorDetails {
                    code: None,
                    category: ErrorCategory::Unknown,
                    message: output.cloned().unwrap_or_else(|| "Unknown error".into()),
                    file: None,
                    line: None,
                    stack_trace: None,
                    suggested_fixes: None,
                    read_from: Object::new(),
                }),
            }
        } else {
            TrajectoryStepResult::Success {
                output: output.cloned().unwrap_or_default(),
                data: None,
            }
        };
        self.trajectory_steps.push(TrajectoryStep {
            step_number: f64::from(self.iterations_used),
            tool_name: tool_name.to_owned(),
            input: input.map(to_json_object).unwrap_or_default(),
            result,
            timestamp: sb_rt::date_now(),
            duration_ms: 0.0,
            applied_instinct_id: None,
            context: None,
            read_from: Object::new(),
        });
    }

    /// Record an error summary for stall detection.
    pub fn record_error(&mut self, summary: JsString) {
        if self.error_history.len() >= MAX_ERROR_HISTORY {
            self.error_history.remove(0);
        }
        self.error_history.push(summary);
    }

    /// Start a new budget window without losing the task's history.
    pub fn reset_budget_window(&mut self) {
        self.budget_window_iterations_used = 0;
    }

    /// Empty when no intervention is needed.
    pub fn get_state_injection(&self) -> JsString {
        let used = f64::from(self.budget_window_iterations_used);
        if self.mutations_since_verify < VERIFY_THRESHOLD
            && self.consecutive_errors < STALL_THRESHOLD
            && used < self.budget_warning_threshold
        {
            return JsString::new();
        }
        let mut parts: Vec<JsString> = Vec::new();
        if self.mutations_since_verify >= VERIFY_THRESHOLD && !self.build_verified {
            parts.push(js!(
                "[VERIFY] ",
                self.mutations_since_verify,
                " files modified without build check. Run ",
                self.build_tool_name,
                " before continuing."
            ));
        }
        if self.consecutive_errors >= STALL_THRESHOLD {
            let from = self.error_history.len().saturating_sub(3);
            let recent = join(self.error_history.get(from..).unwrap_or_default(), " | ");
            parts.push(js!(
                "[STALL] ",
                self.consecutive_errors,
                " consecutive errors. Consider a different approach. Recent: ",
                recent
            ));
        }
        if used >= self.budget_warning_threshold {
            parts.push(js!(
                "[BUDGET] ",
                self.budget_window_iterations_used,
                "/",
                number_to_string(self.iteration_budget),
                " iterations used in the current execution window. Wrap up and verify."
            ));
        }
        if parts.is_empty() {
            JsString::new()
        } else {
            js!("\n", join(&parts, "\n"))
        }
    }

    pub fn get_state(&self) -> TaskState {
        TaskState {
            mutations_since_verify: self.mutations_since_verify,
            consecutive_errors: self.consecutive_errors,
            build_verified: self.build_verified,
            iterations_used: self.iterations_used,
            budget_window_iterations_used: self.budget_window_iterations_used,
            error_history: self.error_history.clone(),
            session_id: self.session_id.clone(),
            task_description: self.task_description.clone(),
        }
    }

    pub fn get_trajectory_steps(&self) -> &[TrajectoryStep] {
        &self.trajectory_steps
    }

    pub fn is_active(&self) -> bool {
        self.is_task_active
    }
}
