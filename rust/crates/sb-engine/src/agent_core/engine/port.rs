//! `engine/port.ts`: the orchestrator port the spine drives, over the engine's functions and the
//! shell residue [`PortDeps`] injects. The facade of `agent-engine.ts` is these functions.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use sb_contracts::agent_core::routing::routing_types::{ExecutionPhase, TaskClassification};
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::{ProviderServedBy, TokenUsage};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_kernel::agent_core::control::budget_scope::run_budget;
use sb_kernel::agent_core::control::failure_ledger::HealthCore;
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::model::model_gateway::ModelGateway;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_providers::agents::providers::selection::task_aware_provider::TaskAwareOptions;
use sb_rt::{start, yield_now};
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_values::agents::resilience_messages::MessageKey;

use super::accounting::{
    RecordExecutionTraceParams as TraceRecord, classify_agent_core_failure, record_execution_trace,
    record_provider_usage,
};
use super::budget::{
    build_policy_seed, can_auto_continue_background_epoch, can_auto_continue_interactive_epoch,
    get_background_epoch_iteration_limit, get_interactive_iteration_limit,
    get_live_interactive_token_budget, resolve_live_output_token_cap,
};
use super::dispatch::end_turn::port_dispatch_end_turn;
use super::dispatch::plan_phase::port_handle_plan_phase;
use super::dispatch::reflection::{port_dispatch_reflection, port_parse_reflection_decision};
use super::engine_deps::EngineRunContext;
use super::prepare_iteration::PrepareIterationDeps;
use super::render::port_render_interactive_budget_exceeded;
use super::tool_turn::{ToolTurnDeps, port_execute_tool_turn};
use crate::agent_core::runner::agent_runner::AgentRunResult;
use crate::agent_core::runner::orchestrator_port::*;
use crate::agent_core::runner::runner_factory::AgentCorePort;

/// What the task-execution scope is opened with.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskExecutionContext {
    pub chat_id: String,
    pub conversation_id: Option<String>,
    pub user_id: Option<String>,
    pub identity_key: String,
    pub task_run_id: String,
    pub delegated: Option<bool>,
}

/// The run's trajectory and instinct credit.
pub struct TrajectoryCredit {
    pub chat_id: String,
    pub session_id: String,
    pub task_description: JsString,
    pub success: bool,
    pub step_results: Vec<StepResult>,
}

/// The shell residue the port injects.
pub trait PortDeps: ToolTurnDeps + PrepareIterationDeps {
    /// Settles the goal tree this run decomposed.
    fn settle_goal_tree(
        &self,
        conversation_scope: &str,
        status: TerminalStatus,
    ) -> Result<(), AppError>;
    fn build_task_aware_provider(
        &self,
        primary_name: &str,
        task: &TaskClassification,
        phase: AgentPhase,
        options: TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError>;
    fn maybe_compact_session(
        &self,
        session: &SessionRef,
        provider_name: &str,
        model_id: Option<&str>,
        system_prompt: &JsString,
        tool_chars: f64,
    ) -> Result<(), AppError>;
    fn save_budget_exceeded_checkpoint(
        &self,
        params: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    fn save_rolling_checkpoint(
        &self,
        params: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    /// Drops the checkpoint a finished run saved; `None` without a checkpoint store.
    fn clear_run_checkpoint(
        &self,
        _task_id: String,
    ) -> Option<LocalFuture<'static, Result<(), AppError>>> {
        None
    }
    /// The task-execution scope. It owes the awaits of the original's `async` scope.
    fn with_task_execution_context(
        &self,
        context: TaskExecutionContext,
        run: LocalFuture<'static, Result<AgentRunResult, AppError>>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>>;
    fn port_on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        agent_state: &AgentState,
        run_ctx: &EngineRunContext,
    ) -> Result<(), AppError>;
    fn record_in_run_trajectory_credit(&self, credit: TrajectoryCredit) -> Result<(), AppError>;
    fn map_terminal_reason_to_message_key(
        &self,
        reason: Option<&str>,
        status: TerminalStatus,
    ) -> Option<MessageKey>;
    fn create_gateway(&self) -> Rc<ModelGateway>;
    /// `randomUUID`.
    fn random_uuid(&self) -> String;
    /// The tool-call gate's phase rule.
    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool;
}

/// The port of one run. One run is one port and one health tracker.
pub struct EnginePort {
    pub(super) deps: Rc<dyn PortDeps>,
    /// Filled by `setup_run`, before the first per-iteration call.
    pub(super) cell: Rc<RefCell<Option<Rc<EngineRunContext>>>>,
    pub(super) rolled_checkpoint_id: RefCell<Option<String>>,
    /// The same tracker behind the ledger's health core and the run's context.
    pub(super) run_health: Rc<IterationHealthTracker>,
    pub(super) run_health_adapter: Rc<IterationHealthCoreAdapter>,
    /// The run whose narrowed node offer has been logged.
    pub(super) node_offer_logged: RefCell<Weak<EngineRunContext>>,
}

impl EnginePort {
    pub fn new(deps: Rc<dyn PortDeps>) -> Rc<Self> {
        let run_health = Rc::new(IterationHealthTracker::new());
        let run_health_adapter =
            Rc::new(IterationHealthCoreAdapter::new(Rc::clone(&run_health), ""));
        Rc::new(Self {
            deps,
            cell: Rc::new(RefCell::new(None)),
            rolled_checkpoint_id: RefCell::new(None),
            run_health,
            run_health_adapter,
            node_offer_logged: RefCell::new(Weak::new()),
        })
    }

    pub(super) fn cell_handle(&self) -> Rc<RefCell<Option<Rc<EngineRunContext>>>> {
        Rc::clone(&self.cell)
    }

    pub(super) fn ctx(&self) -> Result<Rc<EngineRunContext>, AppError> {
        self.cell
            .borrow()
            .clone()
            .ok_or_else(|| AppError::new("AgentCorePort: setupRun must run before this method"))
    }

    /// The run context this port closes over: none before `setup_run`. A test's seam.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn debug_run_context(&self) -> Option<Rc<EngineRunContext>> {
        self.cell.borrow().clone()
    }
}

/// `createAgentCorePort`.
pub fn create_agent_core_port(deps: Rc<dyn PortDeps>) -> Result<AgentCorePort, AppError> {
    let port = EnginePort::new(Rc::clone(&deps));
    let gateway = deps.create_gateway();
    let seed = build_policy_seed(&deps.budget_deps())?;
    let adapter = Rc::clone(&port.run_health_adapter);
    Ok(AgentCorePort {
        port,
        gateway,
        seed,
        create_health_core: Box::new(move || Rc::clone(&adapter) as Rc<dyn HealthCore>),
    })
}

/// A look at the run context of a port, for a test.
#[cfg(any(test, feature = "test-hooks"))]
pub type RunContextProbe = Box<dyn Fn() -> Option<Rc<EngineRunContext>>>;

/// [`create_agent_core_port`] with a look at the run context behind the port (`debugRunContext`).
#[cfg(any(test, feature = "test-hooks"))]
pub fn create_observed_agent_core_port(
    deps: Rc<dyn PortDeps>,
) -> Result<(AgentCorePort, RunContextProbe), AppError> {
    let port = EnginePort::new(Rc::clone(&deps));
    let gateway = deps.create_gateway();
    let seed = build_policy_seed(&deps.budget_deps())?;
    let adapter = Rc::clone(&port.run_health_adapter);
    let observed = Rc::clone(&port);
    let built = AgentCorePort {
        port,
        gateway,
        seed,
        create_health_core: Box::new(move || Rc::clone(&adapter) as Rc<dyn HealthCore>),
    };
    Ok((built, Box::new(move || observed.debug_run_context())))
}

fn thrown<T: 'static>(error: AppError) -> LocalFuture<'static, Result<T, AppError>> {
    Box::pin(std::future::ready(Err(error)))
}

impl AccountingPort for EnginePort {
    fn record_execution_trace(&self, params: RecordExecutionTraceParams) -> Result<(), AppError> {
        record_execution_trace(
            self.deps.as_ref(),
            &TraceRecord {
                chat_id: params.chat_id,
                identity_key: params.identity_key,
                assignment: params.assignment,
                // The spine names one of the four loop phases.
                phase: ExecutionPhase::parse(params.phase).ok_or_else(|| {
                    AppError::new(format!("unknown execution phase {}", params.phase))
                })?,
                source: None,
                task: params.task,
                reason: None,
                task_run_id: params.task_run_id,
            },
        )
    }

    fn record_provider_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        let c = self.ctx()?;
        record_provider_usage(
            self.deps.as_ref(),
            provider_name,
            usage,
            c.on_usage.as_deref(),
            model_id,
        )?;
        // The interactive budget gate counts output only.
        c.cumulative_output_tokens
            .set(c.cumulative_output_tokens.get() + usage.map_or(0.0, |u| u.output_tokens));
        Ok(())
    }

    fn note_served_by(&self, served_by: Option<&ProviderServedBy>) -> Result<(), AppError> {
        // Phase outcomes are attributed to the member that served the turn.
        if let Some(last) = self.ctx()?.last_assignment.borrow_mut().as_mut() {
            last.served_by = served_by.cloned();
        }
        Ok(())
    }

    fn classify_failure_for_verdict(
        &self,
        provider: &str,
    ) -> Result<FailureVerdictContribution, AppError> {
        Ok(classify_agent_core_failure(provider, self.ctx()?.as_ref()))
    }

    fn record_health_success(&self, _provider: &str) -> Result<(), AppError> {
        // Through the adapter, which also resets the backoff it replays.
        self.ctx()?.health_adapter.record_success();
        Ok(())
    }
}

impl CheckpointPort for EnginePort {
    fn save_budget_exceeded_checkpoint(
        &self,
        params: BudgetCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        self.deps.save_budget_exceeded_checkpoint(params)
    }

    fn save_rolling_checkpoint(
        &self,
        params: EpochCheckpointParams,
    ) -> LocalFuture<'static, Result<(), AppError>> {
        *self.rolled_checkpoint_id.borrow_mut() = Some(params.task_id.clone());
        self.deps.save_rolling_checkpoint(params)
    }
}

impl PhasePort for EnginePort {
    fn parse_reflection_decision(
        &self,
        params: ParseReflectionDecisionParams,
    ) -> LocalFuture<'static, Result<ParsedReflectionDecision, AppError>> {
        match self.ctx() {
            Ok(c) => Box::pin(port_parse_reflection_decision(params, c)),
            Err(error) => thrown(error),
        }
    }

    fn dispatch_reflection(
        &self,
        params: DispatchReflectionParams,
    ) -> LocalFuture<'static, Result<ReflectionDispatchResult, AppError>> {
        match self.ctx() {
            Ok(c) => Box::pin(port_dispatch_reflection(self.deps.clone(), params, c)),
            Err(error) => thrown(error),
        }
    }

    fn dispatch_end_turn(
        &self,
        params: DispatchEndTurnParams,
    ) -> LocalFuture<'static, Result<EndTurnDispatchResult, AppError>> {
        match self.ctx() {
            Ok(c) => Box::pin(port_dispatch_end_turn(self.deps.clone(), params, c)),
            Err(error) => thrown(error),
        }
    }

    fn handle_plan_phase(
        &self,
        params: PlanPhaseParams,
    ) -> LocalFuture<'static, Result<PlanPhaseResult, AppError>> {
        match self.ctx() {
            Ok(c) => Box::pin(port_handle_plan_phase(self.deps.clone(), params, c)),
            Err(error) => thrown(error),
        }
    }

    fn decompose_goals_if_planning(
        &self,
        params: GoalDecompositionParams,
    ) -> LocalFuture<'static, Result<AgentState, AppError>> {
        match self.ctx() {
            Ok(c) => Box::pin(super::decompose::decompose_goals_if_planning(
                self.deps.clone(),
                params,
                c,
            )),
            Err(error) => thrown(error),
        }
    }
}

impl ToolPort for EnginePort {
    fn execute_tool_calls(
        &self,
        params: ExecuteToolCallsParams,
    ) -> LocalFuture<'static, Result<ToolTurnResult, AppError>> {
        let ctx = self.ctx();
        let deps = self.deps.clone();
        // An `async` arrow that returns the turn's promise.
        Box::pin(async move {
            let turn = start(port_execute_tool_turn(deps, params, ctx?));
            yield_now().await;
            turn.await
        })
    }

    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        self.deps.phase_refuses(tool_name, phase)
    }
}

impl LimitPort for EnginePort {
    fn get_interactive_iteration_limit(&self) -> Result<f64, AppError> {
        Ok(get_interactive_iteration_limit(&self.deps.budget_deps()))
    }

    fn get_background_epoch_iteration_limit(&self) -> Result<f64, AppError> {
        Ok(get_background_epoch_iteration_limit(
            &self.deps.budget_deps(),
        ))
    }

    fn can_auto_continue_background_epoch(&self, completed: f64) -> Result<bool, AppError> {
        Ok(can_auto_continue_background_epoch(
            &self.deps.budget_deps(),
            completed,
        ))
    }

    fn can_auto_continue_interactive_epoch(&self, completed: f64) -> Result<bool, AppError> {
        Ok(can_auto_continue_interactive_epoch(
            &self.deps.budget_deps(),
            completed,
        ))
    }

    fn on_epoch_rollover(
        &self,
        continued: bool,
        epoch: f64,
        agent_state: AgentState,
    ) -> Result<LocalFuture<'static, Result<(), AppError>>, AppError> {
        let c = self.ctx()?;
        self.deps
            .port_on_epoch_rollover(continued, epoch, &agent_state, &c)?;
        Ok(Box::pin(std::future::ready(Ok(()))))
    }

    fn get_live_interactive_token_budget(&self) -> Result<f64, AppError> {
        get_live_interactive_token_budget(&self.deps.budget_deps())
    }

    fn get_live_output_token_cap(&self) -> Result<f64, AppError> {
        resolve_live_output_token_cap(&self.deps.budget_deps())
    }

    fn render_interactive_budget_exceeded(&self) -> LocalFuture<'static, Result<(), AppError>> {
        let c = match self.ctx() {
            Ok(c) => c,
            Err(error) => return thrown(error),
        };
        // The gate stopped on the run's Budget, which every call of the run debits.
        if let Some(budget) = run_budget() {
            c.cumulative_output_tokens.set(budget.spent_output_tokens());
        }
        Box::pin(port_render_interactive_budget_exceeded(
            self.deps.clone(),
            c,
        ))
    }

    fn on_budget_config_changed(&self, listener: BudgetListener) -> Result<Unsubscribe, AppError> {
        match (self.deps.budget_deps().unified_budget_manager)() {
            Some(manager) => manager.subscribe_config(listener),
            None => Ok(Box::new(|| {})),
        }
    }
}
