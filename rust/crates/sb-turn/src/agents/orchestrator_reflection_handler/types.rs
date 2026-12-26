//! What the handlers are handed and what they answer. The reflection and end-turn contexts share
//! these; each keeps its own field set.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeTelemetry;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::tasks::types::{TaskProgressSignal, TaskProgressUpdate};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_verify::agents::autonomy::control_loop_tracker::ControlLoopTracker;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::StradaConformanceGuard;
use sb_verify::agents::autonomy::visibility_boundary::InteractionBoundaryDecision;

use crate::agents::orchestrator_clarification::ClarificationContext;
use crate::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams, UsageHandler,
};
use crate::agents::orchestrator_intervention_pipeline::{InterventionError, WorkerRunCollector};
use crate::agents::orchestrator_loop_shared::{
    BuildPhaseOutcomeTelemetryParams, RecordPhaseOutcomeParams,
};
use crate::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionStatus {
    Blocked,
    Completed,
    Failed,
}

impl ActionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocked => "blocked",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

/// What the loop does next. `None` is a key the original's object did not hold.
#[derive(Clone, Debug)]
pub enum LoopAction {
    Continue {
        new_state: AgentState,
    },
    Done {
        visible_text: JsString,
        new_state: AgentState,
        status: Option<ActionStatus>,
        /// The block is a question (or a plan) only a person can answer.
        awaits_answer: Option<bool>,
    },
    Blocked {
        visible_text: JsString,
        status: Option<ActionStatus>,
        awaits_answer: Option<bool>,
    },
}

pub type ReflectionLoopAction = LoopAction;

pub type RecordPhaseOutcome = Rc<dyn Fn(RecordPhaseOutcomeParams) -> Result<(), AppError>>;
pub type BuildPhaseOutcomeTelemetry = Rc<
    dyn Fn(BuildPhaseOutcomeTelemetryParams<'_>) -> Result<Option<PhaseOutcomeTelemetry>, AppError>,
>;
pub type BuildStructuredProgressSignal = Rc<
    dyn Fn(
        &JsString,
        &JsString,
        TaskProgressSignal,
        Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError>,
>;

/// What every handler is handed.
#[derive(Clone)]
pub struct HandlerCore {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub response_text: Option<JsString>,
    pub response_usage: Option<TokenUsage>,
    pub execution_strategy: Rc<SupervisorExecutionStrategy>,
    pub execution_journal: Rc<RefCell<ExecutionJournal>>,
    pub self_verification: Rc<RefCell<SelfVerification>>,
    pub strada_conformance: Rc<StradaConformanceGuard>,
    pub task_started_at_ms: f64,
    pub current_tool_names: Vec<String>,
    pub current_assignment: SupervisorAssignment,
    pub intervention_deps: Rc<dyn InterventionDeps>,
    pub session: SessionRef,
    pub record_phase_outcome: RecordPhaseOutcome,
    pub build_phase_outcome_telemetry: BuildPhaseOutcomeTelemetry,
    pub usage_handler: Option<UsageHandler>,
    /// The calling run's scope, lent to a loop-recovery delegate.
    pub parent_run: Option<Rc<dyn ParentRun>>,
}

/// What a background handler is handed besides.
#[derive(Clone)]
#[allow(clippy::type_complexity)]
pub struct BgHandlerContext {
    pub progress_assessment_enabled: Option<bool>,
    pub control_loop_tracker: Rc<RefCell<ControlLoopTracker>>,
    pub worker_collector: Option<Rc<RefCell<WorkerRunCollector>>>,
    pub progress_title: JsString,
    pub progress_language: ProgressLanguage,
    pub iteration: f64,
    pub workspace_lease: Option<Rc<dyn WorkspaceLease>>,
    pub system_prompt: JsString,
    pub emit_progress: Rc<dyn Fn(TaskProgressUpdate) -> Result<(), AppError>>,
    pub build_structured_progress_signal: BuildStructuredProgressSignal,
    pub get_clarification_context: Rc<dyn Fn() -> Result<ClarificationContext, AppError>>,
    pub format_boundary_visible_text:
        Rc<dyn Fn(&InteractionBoundaryDecision) -> Result<Option<JsString>, AppError>>,
    pub append_visible_assistant_message:
        Rc<dyn Fn(&SessionRef, &JsString) -> Result<(), AppError>>,
    pub synthesize_user_facing_response:
        Rc<dyn Fn(SynthesisParams) -> LocalFuture<'static, Result<JsString, AppError>>>,
    pub persist_session_to_memory:
        Rc<dyn Fn(String, Vec<Message>, bool) -> LocalFuture<'static, Result<(), AppError>>>,
    pub get_visible_transcript: Rc<dyn Fn(&SessionRef) -> Result<Vec<Message>, AppError>>,
}

/// What an interactive handler is handed besides.
#[derive(Clone)]
pub struct InteractiveHandlerContext {
    pub system_prompt: JsString,
    pub progress_assessment_enabled: Option<bool>,
    pub control_loop_tracker: Option<Rc<RefCell<ControlLoopTracker>>>,
}

#[derive(Clone)]
pub struct BgReflectionContext {
    pub core: HandlerCore,
    pub bg: BgHandlerContext,
}

#[derive(Clone)]
pub struct InteractiveReflectionContext {
    pub core: HandlerCore,
    pub interactive: InteractiveHandlerContext,
}

pub(crate) type HandlerResult = Result<LoopAction, InterventionError>;
