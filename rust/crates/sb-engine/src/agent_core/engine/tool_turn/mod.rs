//! `engine/tool-turn.ts`: the port's full tool turn.

pub mod execute;
pub mod history;
pub mod loop_gate;
pub mod projection;
pub mod recall;
pub mod review;

use std::rc::Rc;

use sb_config::config::config_types::ConsensusMode;
use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_turn::agents::orchestrator_consensus::Consulting;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions;
use sb_turn::agents::orchestrator_loop_shared::Estimating;

use super::setup::SetupDeps;

pub use execute::port_execute_tool_turn;
pub use projection::{is_plain_loop, summarize_plain_loop_batch};
pub use review::review_task_prompt;

/// One node of the plain loop's live step DAG.
pub struct PlainLoopStep {
    pub conversation_scope: String,
    pub monitor_scope: Option<String>,
    pub batch_index: f64,
    pub tool_label: String,
    /// Whether the batch this one supersedes ended with every call failing.
    pub prior_batch_failed: bool,
}

/// `ToolTurnDeps`: the three shell callbacks the turn delegates to, and what consensus reads.
pub trait ToolTurnDeps: SetupDeps {
    fn consensus_manager(&self) -> Option<Rc<dyn Consulting>>;
    /// `consensusManager.mode`.
    fn consensus_mode(&self) -> ConsensusMode;
    fn confidence_estimator(&self) -> Option<Rc<dyn Estimating>>;
    fn execute_tool_calls(
        &self,
        chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>>;
    fn emit_tool_result(
        &self,
        chat_id: &str,
        call: &ToolCall,
        result: &ToolResult,
        error_signature: Option<&sb_contracts::learning::error_signature::ErrorSignature>,
    ) -> Result<(), AppError>;
    fn build_tool_batch_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        tool_calls: &[ToolCall],
        language: ProgressLanguage,
    ) -> Result<TaskProgressSignal, AppError>;
    /// Wired to the monitor's step batch under the active episode root.
    fn emit_plain_loop_step(&self, step: PlainLoopStep) -> Result<(), AppError>;
}
