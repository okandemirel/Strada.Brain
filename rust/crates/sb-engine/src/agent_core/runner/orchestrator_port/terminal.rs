//! The final text, the durable record and the result projection.

use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::supervisor::supervisor_types::{
    ToolTraceRow, WorkerArtifactMetadata, WorkerReviewFinding, WorkerToolTrace,
    WorkerVerificationResult,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_rt::CancelReason;

use super::setup::RunSetup;

#[derive(Clone, Debug, PartialEq)]
pub struct SynthesizedFinal {
    pub text: JsString,
    pub summary: JsString,
}

/// Why and how the run ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Terminal {
    pub reason: Option<String>,
    pub status: TerminalStatus,
}

#[derive(Clone)]
pub struct PersistTerminalParams {
    pub state: AgentState,
    pub setup: RunSetup,
    /// The task token's reason.
    pub cancel_reason: Option<CancelReason>,
    /// "failed" when the run threw before it finished.
    pub terminal_status: TerminalStatus,
    pub terminal_reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ResultProjectionParams {
    pub r#final: SynthesizedFinal,
    pub tool_trace: Vec<ToolTraceRow>,
    pub touched_files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentRunResultProjection {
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
}

pub trait TerminalPort {
    /// The visible answer, read from the final state and the transcript.
    fn synthesize_final(
        &self,
        state: &AgentState,
        mode: RunnerMode,
        terminal: Terminal,
    ) -> Result<SynthesizedFinal, AppError>;

    /// Records the terminal state durably.
    fn persist_terminal(
        &self,
        params: PersistTerminalParams,
    ) -> LocalFuture<'static, Result<(), AppError>>;

    fn build_result_projection(
        &self,
        params: ResultProjectionParams,
    ) -> Result<AgentRunResultProjection, AppError>;
}
