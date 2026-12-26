//! `agent-core/runner/agent-runner.ts`: the one entry a run has and what it returns.

use std::rc::Rc;

use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::supervisor::supervisor_types::{
    WorkerArtifactMetadata, WorkerReviewFinding, WorkerRunResult, WorkerRunStatus, WorkerToolTrace,
    WorkerVerificationResult,
};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_rt::{AbortSignal, CancelReason};

pub use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
pub use sb_kernel::agent_core::runner::agent_runner::{
    AgentRunEvent, AgentRunRequest, IOStrategy, RunnerMode, VisibleChunk,
};

/// What a run lends the tools it calls, so that a sub-agent a tool starts stays inside the run:
/// its cancel signal, its live Budget, a read-only view of its clock, its task-metric id and
/// whose user-scoped instincts its setup retrieved.
#[derive(Clone)]
pub struct ParentRunScope {
    pub signal: AbortSignal,
    pub budget: Rc<dyn Budget>,
    pub clock_view: Rc<dyn RunClockView>,
    pub metric_id: Option<String>,
    pub instinct_user_id: Option<String>,
}

impl ParentRun for ParentRunScope {
    fn signal(&self) -> AbortSignal {
        self.signal.clone()
    }
    fn budget(&self) -> Rc<dyn Budget> {
        self.budget.clone()
    }
    fn clock_view(&self) -> Rc<dyn RunClockView> {
        self.clock_view.clone()
    }
    fn metric_id(&self) -> Option<String> {
        self.metric_id.clone()
    }
    fn instinct_user_id(&self) -> Option<String> {
        self.instinct_user_id.clone()
    }
}

/// The structured return of a run.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentRunResult {
    pub status: TerminalStatus,
    /// The visible answer.
    pub final_text: JsString,
    pub final_summary: JsString,
    /// Why it failed or blocked, if it did.
    pub reason: Option<String>,
    /// The final provider assignment.
    pub provider: String,
    pub model: Option<String>,
    pub catalog_version: String,
    pub assignment_version: f64,
    pub workspace_id: Option<String>,
    pub touched_files: Vec<String>,
    pub tool_trace: Vec<WorkerToolTrace>,
    pub verification_results: Vec<WorkerVerificationResult>,
    pub review_findings: Vec<WorkerReviewFinding>,
    pub artifacts: Vec<WorkerArtifactMetadata>,
    pub usage: Option<TokenUsage>,
    pub terminal_state: Option<AgentState>,
    pub cancel_reason: Option<CancelReason>,
}

pub trait AgentRunner {
    fn run(
        &self,
        request: AgentRunRequest,
        io: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>>;

    /// The concrete type, for hosts that need it.
    fn as_any(&self) -> &dyn std::any::Any;
}

/// The worker's view of a result.
pub fn to_worker_run_result(result: &AgentRunResult) -> WorkerRunResult {
    WorkerRunResult {
        status: match result.status {
            TerminalStatus::Completed => WorkerRunStatus::Completed,
            TerminalStatus::Failed => WorkerRunStatus::Failed,
            TerminalStatus::Blocked => WorkerRunStatus::Blocked,
        },
        final_summary: result.final_summary.clone(),
        visible_response: result.final_text.clone(),
        provider: result.provider.clone(),
        model: result.model.clone(),
        catalog_version: result.catalog_version.clone(),
        assignment_version: result.assignment_version,
        workspace_id: result.workspace_id.clone(),
        touched_files: result.touched_files.clone(),
        tool_trace: result.tool_trace.clone(),
        verification_results: result.verification_results.clone(),
        review_findings: result.review_findings.clone(),
        artifacts: result.artifacts.clone(),
        reason: result.reason.as_deref().map(JsString::from),
    }
}
