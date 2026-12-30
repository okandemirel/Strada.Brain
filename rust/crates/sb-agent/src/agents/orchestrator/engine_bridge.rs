//! The calls the class hands to `AgentEngine` (`agent-core/engine`).

use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTraceSource, PhaseOutcomeStatus, PhaseOutcomeTelemetry,
    TaskClassification,
};
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_engine::agent_core::engine::budget::{
    BudgetDeps, BudgetManagerSource, BudgetManagerView, get_live_interactive_token_budget,
};
use sb_js::JsString;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment;

use super::Orchestrator;

#[cfg(any(test, feature = "test-hooks"))]
pub type ProviderUsageHook =
    Rc<dyn Fn(&str, Option<&TokenUsage>, Option<&UsageHandler>, Option<&str>)>;
#[cfg(any(test, feature = "test-hooks"))]
pub type ExecutionTraceHook = Rc<dyn Fn(&TraceParams)>;
#[cfg(any(test, feature = "test-hooks"))]
pub type PhaseOutcomeHook = Rc<dyn Fn(&OutcomeParams)>;

/// `recordExecutionTrace`'s parameters.
#[derive(Clone)]
pub struct TraceParams {
    pub chat_id: Option<String>,
    pub identity_key: String,
    pub assignment: SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub source: Option<ExecutionTraceSource>,
    pub task: TaskClassification,
    pub reason: Option<String>,
    pub task_run_id: Option<String>,
}

/// `recordPhaseOutcome`'s parameters.
#[derive(Clone)]
pub struct OutcomeParams {
    pub chat_id: Option<String>,
    pub identity_key: String,
    pub assignment: SupervisorAssignment,
    pub phase: ExecutionPhase,
    pub status: PhaseOutcomeStatus,
    pub task: TaskClassification,
    pub source: Option<ExecutionTraceSource>,
    pub reason: Option<JsString>,
    pub telemetry: Option<PhaseOutcomeTelemetry>,
    pub task_run_id: Option<String>,
    pub awaits_owner: Option<bool>,
}

/// Waits for W7-ENG2 to be merged.
fn not_wired(name: &str) -> ! {
    panic!("W8-AG1: Orchestrator.{name} waits for the engine of W7-ENG2")
}

impl Orchestrator {
    /// The unified budget manager as it is at the time of each read.
    pub(crate) fn budget_manager_source(self: &Rc<Self>) -> BudgetManagerSource {
        let this: Weak<Self> = Rc::downgrade(self);
        Rc::new(move || {
            let this = this.upgrade()?;
            let wiring = this.unified_budget_manager.borrow();
            let manager = wiring.as_ref()?.manager.clone();
            Some(manager as Rc<dyn BudgetManagerView>)
        })
    }

    pub(crate) fn budget_deps(self: &Rc<Self>) -> BudgetDeps {
        BudgetDeps {
            unified_budget_manager: self.budget_manager_source(),
            task_config: self.task_config.clone(),
            max_iterations: self.max_iterations,
            stream_initial_timeout_ms: self.stream_initial_timeout_ms,
            stream_stall_timeout_ms: self.stream_stall_timeout_ms,
        }
    }

    pub fn get_live_interactive_token_budget(self: &Rc<Self>) -> Result<f64, AppError> {
        get_live_interactive_token_budget(&self.budget_deps())
    }

    pub(crate) fn record_provider_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        on_usage: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_provider_usage.clone() {
            hook(provider_name, usage, on_usage, model_id);
            return Ok(());
        }
        let _ = (provider_name, usage, on_usage, model_id);
        not_wired("recordProviderUsage")
    }

    pub(crate) fn record_execution_trace(&self, params: &TraceParams) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_execution_trace.clone() {
            hook(params);
            return Ok(());
        }
        let _ = params;
        not_wired("recordExecutionTrace")
    }

    pub(crate) fn record_phase_outcome(&self, params: &OutcomeParams) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_phase_outcome.clone() {
            hook(params);
            return Ok(());
        }
        let _ = params;
        not_wired("recordPhaseOutcome")
    }
}
