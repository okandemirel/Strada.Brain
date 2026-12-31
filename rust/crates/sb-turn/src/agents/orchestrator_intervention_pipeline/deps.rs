//! The orchestrator capabilities the chain calls (`InterventionDeps`).

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    PhaseOutcomeStatus, PhaseOutcomeTelemetry, TaskClassification, VerifierDecision,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::{TokenUsage, ToolCall, ToolResult};
use sb_contracts::tasks::types::{GoalContext, TaskProgressSignal, TaskUsageEvent};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_log::LogEntry;
use sb_rt::AbortSignal;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineEvidence;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::ToolsRoot;
use sb_verify::agents::autonomy::visibility_review::VisibilityReviewDecision;

use crate::agents::orchestrator_clarification::ClarificationContext;
use crate::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};

/// `onUsage`.
pub type UsageHandler = Rc<dyn Fn(TaskUsageEvent) -> Result<(), AppError>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolExecutionMode {
    Interactive,
    Background,
    Delegated,
}

/// What `executeToolCalls` is handed beside the calls.
#[derive(Clone, Default)]
pub struct ToolExecutionOptions {
    pub mode: Option<ToolExecutionMode>,
    pub user_id: Option<String>,
    pub recall_user_id: Option<String>,
    pub task_prompt: Option<JsString>,
    /// The live session whose messages are `sessionMessages`.
    pub session_messages: Option<SessionRef>,
    pub on_usage: Option<UsageHandler>,
    pub identity_key: Option<String>,
    pub strategy: Option<SupervisorExecutionStrategy>,
    pub agent_state: Option<AgentState>,
    pub touched_files: Option<Vec<String>>,
    pub project_path_override: Option<String>,
    pub working_directory_override: Option<String>,
    pub workspace_lease: Option<std::rc::Rc<dyn WorkspaceLease>>,
    pub signal: Option<AbortSignal>,
    pub parent_run: Option<Rc<dyn ParentRun>>,
    /// Supervisor-tree linkage for delegated child tasks.
    pub goal_context: Option<GoalContext>,
}

pub struct ExecutionTraceRecord<'a> {
    pub chat_id: &'a str,
    pub identity_key: &'a str,
    pub assignment: &'a SupervisorAssignment,
    pub phase: &'a str,
    pub source: &'a str,
    pub task: TaskClassification,
}

pub struct PhaseOutcomeCallParams<'a> {
    pub chat_id: &'a str,
    pub identity_key: &'a str,
    pub assignment: &'a SupervisorAssignment,
    pub phase: &'a str,
    pub source: &'a str,
    pub status: PhaseOutcomeStatus,
    pub task: TaskClassification,
    pub reason: JsString,
    pub telemetry: Option<PhaseOutcomeTelemetry>,
}

#[derive(Clone, Copy, Default)]
pub struct PhaseTelemetryRequest<'a> {
    pub state: Option<&'a AgentState>,
    pub usage: Option<&'a TokenUsage>,
    pub verifier_decision: Option<VerifierDecision>,
    pub failure_reason: Option<&'a JsString>,
    pub project_world_fingerprint: Option<&'a str>,
}

pub struct RuntimeArtifactEvaluation<'a> {
    pub chat_id: &'a str,
    pub task_run_id: Option<String>,
    pub decision: &'a str,
    pub summary: JsString,
    pub failure_reason: Option<JsString>,
}

/// `synthesizeUserFacingResponse`'s parameters.
pub struct SynthesisParams {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub draft: JsString,
    pub agent_state: AgentState,
    pub strategy: SupervisorExecutionStrategy,
    pub system_prompt: JsString,
    pub usage_handler: Option<UsageHandler>,
}

pub struct VisibilityReviewParams {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub draft: JsString,
    pub evidence: VerifierPipelineEvidence,
    pub task: TaskClassification,
    pub strategy: SupervisorExecutionStrategy,
    pub can_inspect_locally: bool,
    pub usage_handler: Option<UsageHandler>,
}

#[derive(Clone)]
pub struct VisibilityReviewResult {
    pub decision: Option<VisibilityReviewDecision>,
    pub usage: Option<TokenUsage>,
}

/// Shared by every intervention function; made once per loop invocation.
pub trait InterventionDeps {
    /// `toolsRoot` of `ToolsRootDeps`.
    fn tools_root(&self) -> Option<ToolsRoot>;

    fn get_reviewer_assignment(
        &self,
        identity_key: &str,
        strategy: Option<&SupervisorExecutionStrategy>,
    ) -> Result<SupervisorAssignment, AppError>;
    fn classify_task(&self, prompt: &JsString) -> Result<TaskClassification, AppError>;
    fn build_supervisor_role_prompt(
        &self,
        strategy: &SupervisorExecutionStrategy,
        assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError>;
    fn system_prompt(&self) -> JsString;
    fn project_path(&self) -> Option<String>;

    fn clarification_context(&self) -> ClarificationContext;
    fn strip_internal_decision_markers(&self, text: &JsString) -> JsString;
    /// `requested_by` is the identity key of who asked for the plan; only they approve it.
    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError>;
    /// Whether autonomous mode is on for a chat; off where the orchestrator has no answer.
    fn is_autonomous_active(&self, _chat_id: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    fn format_plan_review_message(&self, draft: &JsString) -> JsString;

    fn record_execution_trace(&self, record: &ExecutionTraceRecord<'_>) -> Result<(), AppError>;
    fn record_auxiliary_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError>;
    fn record_phase_outcome(&self, params: &PhaseOutcomeCallParams<'_>) -> Result<(), AppError>;
    fn build_phase_outcome_telemetry(
        &self,
        params: &PhaseTelemetryRequest<'_>,
    ) -> Result<Option<PhaseOutcomeTelemetry>, AppError>;
    fn record_runtime_artifact_evaluation(
        &self,
        params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError>;
    fn get_task_run_id(&self) -> Option<String>;

    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>>;
    fn run_visibility_review(
        &self,
        params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>>;
    fn execute_tool_calls(
        &self,
        chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>>;
    /// The gate's phase rule: whether `execute_tool_calls` refuses a call of `tool_name` handed a
    /// state in `phase`.
    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool;
    fn get_log_ring_buffer(&self) -> Vec<LogEntry>;
    /// `crypto.randomUUID()`.
    fn random_uuid(&self) -> String;

    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError>;
}
