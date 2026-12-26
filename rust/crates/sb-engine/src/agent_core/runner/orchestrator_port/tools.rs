//! The tool turn and the phase rule it is split by.

use std::rc::Rc;

use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::supervisor::supervisor_types::ToolTraceRow;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_kernel::agent_core::engine::phase_write_access::PhaseCallSplit;
use sb_session::agents::orchestrator_session_manager::SessionRef;

/// One tool call of a turn, as the port reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolTurnRow {
    pub row: ToolTraceRow,
    pub error_category: Option<String>,
    pub touched_files: Option<Vec<String>>,
}

/// What a tool turn hands back. A port that only reports the trace leaves the rest out, and one
/// that reports nothing answers the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolTurnResult {
    pub trace: Vec<ToolTurnRow>,
    /// The state the turn's results advanced to.
    pub advanced_state: Option<AgentState>,
    /// The turn's localized progress signal.
    pub progress_signal: Option<TaskProgressSignal>,
}

/// The arguments of the tool turn, in the original's order.
#[derive(Clone)]
pub struct ExecuteToolCallsParams {
    /// The calls that run.
    pub calls: Vec<ToolCall>,
    pub session: SessionRef,
    /// The state the calls were made in.
    pub state: AgentState,
    /// Pushed onto the session before the tool results.
    pub response_text: JsString,
    pub run_scope: Rc<dyn ParentRun>,
    /// The turn's calls as made, with the refused ones' answers.
    pub split: PhaseCallSplit,
}

pub trait ToolPort {
    fn execute_tool_calls(
        &self,
        params: ExecuteToolCallsParams,
    ) -> LocalFuture<'static, Result<ToolTurnResult, AppError>>;

    /// Whether a call of `tool_name` made in `phase` is refused.
    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool;
}
