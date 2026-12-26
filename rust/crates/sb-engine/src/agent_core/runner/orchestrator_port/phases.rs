//! The reflection, end-turn and plan handlers the spine dispatches to.

use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_kernel::agent_core::runner::agent_runner::RunnerMode;
use sb_rt::AbortSignal;
use sb_session::agents::orchestrator_session_manager::SessionRef;

/// A reflection turn's decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReflectionDecision {
    Continue,
    Replan,
    Done,
    DoneWithSuggestions,
}

impl ReflectionDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "CONTINUE",
            Self::Replan => "REPLAN",
            Self::Done => "DONE",
            Self::DoneWithSuggestions => "DONE_WITH_SUGGESTIONS",
        }
    }
}

#[derive(Clone)]
pub struct ParseReflectionDecisionParams {
    pub agent_state: AgentState,
    pub response_text: JsString,
    pub provider_name: String,
    pub model_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParsedReflectionDecision {
    pub decision: ReflectionDecision,
    /// A heuristic overrode the model's stated decision.
    pub was_override: bool,
}

#[derive(Clone)]
pub struct DispatchReflectionParams {
    pub mode: RunnerMode,
    pub agent_state: AgentState,
    pub decision: ReflectionDecision,
    pub response_text: JsString,
    pub chat_id: String,
    pub session: SessionRef,
    /// Lent to a sub-agent the handler starts.
    pub run_scope: Option<Rc<dyn ParentRun>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReflectionDispatchResult {
    pub agent_state: AgentState,
    pub terminal: bool,
    pub reason: Option<String>,
    /// The blocked turn asked something only a person can answer.
    pub awaits_answer: bool,
    /// The handler turned the model's DONE into a continuation.
    pub extend_requested: bool,
}

#[derive(Clone)]
pub struct DispatchEndTurnParams {
    pub mode: RunnerMode,
    pub agent_state: AgentState,
    pub response_text: JsString,
    pub chat_id: String,
    pub session: SessionRef,
    pub run_scope: Option<Rc<dyn ParentRun>>,
}

/// What a turn settled as when it was not a clean completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnfinishedStatus {
    Failed,
    Blocked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EndTurnDispatchResult {
    pub agent_state: AgentState,
    pub final_text: JsString,
    /// The handler pushed a continuation gate: keep going.
    pub continue_run: bool,
    pub terminal_status: Option<UnfinishedStatus>,
    pub awaits_answer: bool,
}

#[derive(Clone)]
pub struct PlanPhaseParams {
    pub mode: RunnerMode,
    pub agent_state: AgentState,
    pub response_text: JsString,
    pub provider_name: String,
    pub model_id: Option<String>,
    pub chat_id: String,
    /// How many of the response's tool calls run.
    pub tool_call_count: f64,
}

/// What the plan phase asks the spine to do with its text.
#[derive(Clone, Debug, PartialEq)]
pub enum PlanPhaseYield {
    ShowPlan {
        visible_text: JsString,
    },
    AskUser {
        question: JsString,
        visible_text: JsString,
    },
    /// The plan is shown and the run ends; the user approves on the next message.
    PlanReview {
        visible_text: JsString,
    },
    /// The goal went to the background: the acknowledgement is shown and the run ends.
    GoalHandoff {
        visible_text: JsString,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanPhaseResult {
    pub agent_state: AgentState,
    pub r#yield: Option<PlanPhaseYield>,
}

#[derive(Clone)]
pub struct GoalDecompositionParams {
    pub agent_state: AgentState,
    pub response_text: JsString,
    pub chat_id: String,
    pub signal: Option<AbortSignal>,
}

pub trait PhasePort {
    fn parse_reflection_decision(
        &self,
        params: ParseReflectionDecisionParams,
    ) -> LocalFuture<'static, Result<ParsedReflectionDecision, AppError>>;

    fn dispatch_reflection(
        &self,
        params: DispatchReflectionParams,
    ) -> LocalFuture<'static, Result<ReflectionDispatchResult, AppError>>;

    fn dispatch_end_turn(
        &self,
        params: DispatchEndTurnParams,
    ) -> LocalFuture<'static, Result<EndTurnDispatchResult, AppError>>;

    fn handle_plan_phase(
        &self,
        params: PlanPhaseParams,
    ) -> LocalFuture<'static, Result<PlanPhaseResult, AppError>>;

    fn decompose_goals_if_planning(
        &self,
        params: GoalDecompositionParams,
    ) -> LocalFuture<'static, Result<AgentState, AppError>>;
}
