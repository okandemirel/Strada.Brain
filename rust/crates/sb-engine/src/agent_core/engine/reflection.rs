//! `engine/reflection.ts`: the port's reflection, end-turn and plan-phase dispatch. The code is
//! in [`super::dispatch`]; this module declares the slice it reads and keeps the original's names.

use std::rc::Rc;

use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::tasks::types::{TaskProgressSignal, TaskUsageEvent};
use sb_contracts::traits::TaskControl;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_rt::AbortSignal;
use sb_security::security::dm_policy::AutonomousPreferences;
use sb_security::security::dm_policy::DMPolicy;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams, UsageHandler,
};
use sb_turn::agents::orchestrator_write_gate::ChatWork;

pub use super::dispatch::context::{
    build_bg_end_turn_context, build_bg_reflection_context, build_interactive_end_turn_context,
    build_reflection_core_context,
};
pub use super::dispatch::end_turn::port_dispatch_end_turn;
pub use super::dispatch::plan_phase::port_handle_plan_phase;
pub use super::dispatch::reflection::{port_dispatch_reflection, port_parse_reflection_decision};

use crate::agent_core::engine::render::RenderDeps;
use crate::agent_core::engine::review::ReviewDeps;

/// `getTaskExecutionContext()`'s two fields.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskContextView {
    pub identity_key: Option<String>,
    pub task_run_id: Option<String>,
}

/// What the plan-review gate asks of the DM policy.
pub trait AutonomyCheck {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool;
    /// The autonomous mode the run's prologue restores from the profile.
    fn init_from_profile(
        &self,
        chat_id: &str,
        preferences: AutonomousPreferences,
        user_id: Option<&str>,
    );
}

impl AutonomyCheck for DMPolicy {
    fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool {
        DMPolicy::is_autonomous_active(self, chat_id, user_id)
    }

    fn init_from_profile(
        &self,
        chat_id: &str,
        preferences: AutonomousPreferences,
        user_id: Option<&str>,
    ) {
        DMPolicy::init_from_profile(self, chat_id, preferences, user_id);
    }
}

/// `runProactiveGoalDecomposition`'s options.
pub struct ProactiveDecomposition {
    pub conversation_scope: String,
    pub user_message: JsString,
    pub chat_id: String,
    pub session: SessionRef,
    pub agent_state: AgentState,
    pub signal: Option<AbortSignal>,
    pub on_usage: Option<Rc<dyn Fn(TaskUsageEvent)>>,
}

/// `runReactiveGoalDecomposition`'s options.
pub struct ReactiveDecomposition {
    pub conversation_scope: String,
    pub chat_id: String,
    pub session: SessionRef,
    pub response_text: JsString,
    pub on_usage: Option<UsageHandler>,
}

/// `ReflectionDeps`.
pub trait ReflectionDeps: ReviewDeps + RenderDeps {
    fn progress_assessment_enabled(&self) -> bool;
    /// Set after construction.
    fn task_manager(&self) -> Option<Rc<dyn TaskControl>>;
    fn dm_policy(&self) -> Option<Rc<dyn AutonomyCheck>> {
        None
    }
    fn get_task_execution_context(&self) -> Option<TaskContextView>;
    /// `requested_by` is the identity key of who asked for the plan; only they approve it.
    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError>;
    fn build_intervention_deps(
        &self,
        system_prompt: Rc<dyn Fn() -> JsString>,
    ) -> Result<Rc<dyn InterventionDeps>, AppError>;
    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError>;
    fn get_clarification_context(&self) -> Result<ClarificationContext, AppError>;
    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>>;
    fn run_proactive_goal_decomposition(
        &self,
        opts: ProactiveDecomposition,
    ) -> LocalFuture<'static, Result<AgentState, AppError>>;
    fn run_reactive_goal_decomposition(
        &self,
        opts: ReactiveDecomposition,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    /// `chatWorkStore()`, which the write gate's hand-off calls read.
    fn chat_work(&self) -> ChatWork;
}
