//! The class's own forwards into the engine: budget reads, usage and phase records, the
//! resilience events and the epoch rollover.

use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::AgentEvent;
use sb_contracts::agent_core::routing::routing_types::PhaseOutcomeStatus;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_engine::agent_core::engine::accounting::{
    self, RecordExecutionTraceParams, RecordPhaseOutcomeParams,
};
use sb_engine::agent_core::engine::budget::{
    BudgetDeps, BudgetManagerSource, BudgetManagerView, get_live_interactive_token_budget,
};
use sb_engine::agent_core::engine::engine_deps::EngineRunContext;
use sb_engine::agent_core::engine::render::render_interactive_resilience_event;
use sb_js::JsString;
use sb_log::Meta;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_turn::agents::orchestrator_phase_telemetry::{
    PhaseTelemetryParams, build_phase_outcome_telemetry, to_execution_phase,
};

use super::Orchestrator;

#[cfg(any(test, feature = "test-hooks"))]
pub type ProviderUsageHook =
    Rc<dyn Fn(&str, Option<&TokenUsage>, Option<&UsageHandler>, Option<&str>)>;
#[cfg(any(test, feature = "test-hooks"))]
pub type ExecutionTraceHook = Rc<dyn Fn(&RecordExecutionTraceParams)>;
#[cfg(any(test, feature = "test-hooks"))]
pub type PhaseOutcomeHook = Rc<dyn Fn(&RecordPhaseOutcomeParams)>;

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
        accounting::record_provider_usage(
            self,
            provider_name,
            usage,
            on_usage.map(|sink| &**sink),
            model_id,
        )
    }

    pub(crate) fn record_execution_trace(
        &self,
        params: &RecordExecutionTraceParams,
    ) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_execution_trace.clone() {
            hook(params);
            return Ok(());
        }
        accounting::record_execution_trace(self, params)
    }

    pub(crate) fn record_phase_outcome(
        &self,
        params: &RecordPhaseOutcomeParams,
    ) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_phase_outcome.clone() {
            hook(params);
            return Ok(());
        }
        accounting::record_phase_outcome(self, params)
    }

    /// The spine's resilience events, for the interactive channel.
    pub(crate) fn render_interactive_resilience_event(
        &self,
        event: &AgentEvent,
        language: &str,
        enqueue: &mut dyn FnMut(JsString, bool),
    ) -> Result<(), AppError> {
        render_interactive_resilience_event(event, language, enqueue)
    }

    /// What a background epoch boundary writes: the phase outcome, the journal, and on a
    /// continue the planner's new window and the loop detector's amnesty.
    pub(crate) fn port_on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        agent_state: &AgentState,
        run_ctx: &EngineRunContext,
    ) -> Result<(), AppError> {
        let strategy = run_ctx.execution_strategy.borrow().clone();
        if let Some(strategy) = strategy {
            let reason = if continued {
                "Background execution window reached its iteration budget and rolled into a new autonomous epoch."
            } else {
                "Background execution stopped after reaching the configured iteration budget."
            };
            let telemetry = build_phase_outcome_telemetry(PhaseTelemetryParams {
                state: Some(agent_state),
                usage: None,
                verifier_decision: None,
                failure_reason: None,
                project_world_fingerprint: run_ctx.project_world_fingerprint.as_deref(),
            });
            self.record_phase_outcome(&RecordPhaseOutcomeParams {
                chat_id: Some(run_ctx.chat_id.clone()),
                identity_key: run_ctx.identity_key.clone(),
                assignment: strategy.executor,
                phase: to_execution_phase(agent_state.phase),
                status: if continued {
                    PhaseOutcomeStatus::Continued
                } else {
                    PhaseOutcomeStatus::Blocked
                },
                task: strategy.task,
                source: None,
                reason: Some(JsString::from(reason)),
                telemetry,
                task_run_id: None,
                awaits_owner: None,
            })?;
        }
        let journal = run_ctx.execution_journal.borrow();
        self.session_manager
            .persist_execution_memory(&run_ctx.identity_key, &journal)
            .map_err(|e| AppError::new(e.to_string()))?;
        drop(journal);

        if !continued {
            return Ok(());
        }
        run_ctx.task_planner.borrow_mut().reset_budget_window();
        // Only an epoch that changed something earns the loop detector's amnesty.
        let tracker = run_ctx.control_loop_tracker.as_ref();
        match tracker {
            Some(tracker) if tracker.borrow().had_mutations_since_last_reset() => {
                tracker
                    .borrow_mut()
                    .mark_verification_clean(agent_state.iteration);
            }
            _ => {
                let mut meta = Meta::new();
                meta.insert("chatId", run_ctx.chat_id.as_str());
                meta.insert("epoch", epoch);
                if let Some(tracker) = tracker {
                    meta.insert(
                        "readOnlyToolCalls",
                        f64::from(tracker.borrow().get_consecutive_read_only_tool_calls()),
                    );
                }
                sb_log::get_logger()
                    .map_err(|e| AppError::new(e.to_string()))?
                    .warn(
                        "Epoch rolled without mutations — preserving loop detection state",
                        Some(meta),
                    )
                    .map_err(|e| AppError::new(e.message))?;
            }
        }
        Ok(())
    }
}

/// `randomUUID()`.
pub(crate) fn random_uuid() -> String {
    let mut bytes = [0_u8; 16];
    // Without a random source Node does not start.
    #[allow(clippy::expect_used)]
    getrandom::fill(&mut bytes).expect("the system gives no random bytes");
    sb_js::uuid_v4(bytes)
}
