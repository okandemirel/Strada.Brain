//! What one step is rebuilt from, before its model call.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::JsString;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

/// Which trim the history gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimMode {
    Interactive,
    Background,
}

impl TrimMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Background => "background",
        }
    }
}

/// Everything rebuilt for one step.
#[derive(Clone)]
pub struct PreparedIteration {
    pub execution_strategy: SupervisorExecutionStrategy,
    /// The system prompt: the same bytes on every step of a run.
    pub active_prompt: JsString,
    /// What the step rebuilt, sent at the end of the last user turn and never stored.
    pub turn_context: JsString,
    pub current_assignment: SupervisorAssignment,
    /// The provider the call goes to.
    pub current_provider: Rc<dyn IAIProvider>,
    pub current_tool_definitions: Vec<ToolDefinition>,
    pub current_tool_names: Vec<String>,
}

#[derive(Clone)]
pub struct PrepareIterationParams {
    pub prompt: JsString,
    pub identity_key: String,
    pub agent_state: AgentState,
    pub execution_journal: Rc<RefCell<ExecutionJournal>>,
    pub system_prompt: JsString,
    pub fallback_provider: Rc<dyn IAIProvider>,
    pub tool_turn_affinity: Option<SupervisorAssignment>,
    pub enable_goal_detection: bool,
    pub iteration_health: Rc<IterationHealthTracker>,
}

pub trait IterationPort {
    fn prepare_iteration(
        &self,
        params: PrepareIterationParams,
    ) -> Result<PreparedIteration, AppError>;

    /// Session compaction. `tool_chars` is the JSON length of the turn's tool schemas.
    fn maybe_compact_session(
        &self,
        session: &SessionRef,
        provider_name: &str,
        model_id: Option<&str>,
        system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError>;

    fn trim_context_window(&self, session: &SessionRef, mode: TrimMode) -> Result<(), AppError>;
}
