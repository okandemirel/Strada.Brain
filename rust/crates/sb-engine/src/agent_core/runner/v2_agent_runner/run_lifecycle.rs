//! A run's prologue and its epilogue: what is opened once and closed on every exit.

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agents::agent_state::create_initial_state;
use sb_contracts::{AppError, LocalFuture};
use sb_js::json::Value;
use sb_js::number::to_radix_string;
use sb_kernel::agent_core::control::budget_scope::with_run_budget_async;
use sb_kernel::agent_core::control::policy::{RunBudgetPolicy, resolve_run_budget_policy};
use sb_kernel::agent_core::model::model_gateway::ModelGateway;
use sb_kernel::agent_core::runner::v2_agent_runner::{ControlPlane, OpenRunResult};
use sb_log::{Meta, get_logger_safe};
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::{CancelReason, date_now, start};

use super::helpers::{is_interactive, map_mode};
use super::step_loop::{Loop, run_loop};
use crate::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, AgentRunner, IOStrategy, RunnerMode, TerminalStatus,
};
use crate::agent_core::runner::orchestrator_port::{
    OrchestratorPort, PersistTerminalParams, Unsubscribe,
};
use crate::agent_core::runner::setup_input::setup_input_of;

/// What the runner is built over. `clock` is the time source of its waits.
#[derive(Clone)]
pub struct V2RunnerDeps {
    pub control_plane: Rc<dyn ControlPlane>,
    pub gateway: Rc<ModelGateway>,
    pub port: Rc<dyn OrchestratorPort>,
    pub clock: Rc<dyn Clock>,
}

/// The unified loop.
pub struct V2AgentRunner {
    deps: V2RunnerDeps,
}

impl V2AgentRunner {
    pub fn new(deps: V2RunnerDeps) -> Self {
        Self { deps }
    }
}

impl AgentRunner for V2AgentRunner {
    fn run(
        &self,
        request: AgentRunRequest,
        io: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        let deps = self.deps.clone();
        Box::pin(async move { run(deps, request, io).await })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

async fn run(
    deps: V2RunnerDeps,
    request: AgentRunRequest,
    io: Rc<dyn IOStrategy>,
) -> Result<AgentRunResult, AppError> {
    // The task-execution scope wraps the whole run, so that deep readers see it.
    let input = setup_input_of(&request, io.mode());
    let port = deps.port.clone();
    let opened_run = Rc::new(Cell::new(false));
    let prologue_done = Rc::clone(&opened_run);
    let body = Box::pin(async move {
        let (policy, opened) = open_run(&deps, &request, io.mode())?;
        prologue_done.set(true);
        // Every provider call the run records debits the Budget of this run.
        let budget = opened.budget.clone();
        with_run_budget_async(Some(budget), run_inner(deps, request, io, policy, opened)).await
    });
    let task = start(port.with_run_task_context(input, body));
    // A prologue that threw did so at the call: no await comes before its error.
    match task.peek() {
        Some(result) if !opened_run.get() => result,
        _ => task.await,
    }
}

/// The run's policy, and the clock, ledger and Budget the control plane opens for it.
fn open_run(
    deps: &V2RunnerDeps,
    request: &AgentRunRequest,
    mode: RunnerMode,
) -> Result<(RunBudgetPolicy, OpenRunResult), AppError> {
    let resolved = resolve_run_budget_policy(map_mode(mode), &deps.port.build_policy_seed()?);
    for warning in resolved.warnings {
        let mut meta = Meta::new();
        meta.insert("warning", Value::String(warning.as_str().into()));
        let _ = get_logger_safe().warn("[v2-run-budget-policy]", Some(meta));
    }
    let opened = deps.control_plane.open_run(
        resolved.policy.mode,
        request.parent_clock_view.clone(),
        request.child_budget.clone(),
    );
    Ok((resolved.policy, opened))
}

/// `run-<time>-<six random characters>`, both in base 36.
fn new_run_id() -> Result<String, AppError> {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let now = to_radix_string(date_now() as i64, 36).map_err(|e| AppError::new(e.message))?;
    let mut random = [0u8; 6];
    getrandom::fill(&mut random).map_err(|e| AppError::new(e.to_string()))?;
    let suffix: String = random
        .iter()
        .map(|byte| char::from(DIGITS[usize::from(*byte) % DIGITS.len()]))
        .collect();
    Ok(format!("run-{now}-{suffix}"))
}

/// The budget's cap follows a `/token` raise while an interactive run is live.
fn watch_budget_config(
    port: &Rc<dyn OrchestratorPort>,
    budget: &Rc<dyn Budget>,
    run_id: &str,
) -> Result<Unsubscribe, AppError> {
    let (live, budget, run_id) = (port.clone(), budget.clone(), run_id.to_owned());
    port.on_budget_config_changed(Rc::new(move || {
        if budget.raise_output_cap(live.get_live_output_token_cap()?) {
            let mut meta = Meta::new();
            meta.insert("runId", Value::String(run_id.as_str().into()));
            let _ = get_logger_safe().info(
                "[v2-token-raise] interactive run output-token cap raised mid-task",
                Some(meta),
            );
        }
        Ok(())
    }))
}

async fn run_inner(
    deps: V2RunnerDeps,
    request: AgentRunRequest,
    io: Rc<dyn IOStrategy>,
    policy: RunBudgetPolicy,
    opened: OpenRunResult,
) -> Result<AgentRunResult, AppError> {
    let OpenRunResult {
        clock,
        ledger,
        budget,
    } = opened;
    let run_id = match &request.task_run_id {
        Some(id) => id.clone(),
        None => new_run_id()?,
    };
    let mode = io.mode();
    let parent_run_id = request
        .parent_clock_view
        .is_some()
        .then_some(run_id.as_str());
    let bus = deps
        .control_plane
        .open_bus(&run_id, io.clone(), parent_run_id);

    // A /cancel on the caller's signal is stamped on the task token at once, so that the run
    // reads it as a cancel and not as a provider failure.
    let task_token = clock.task_token();
    let signal = io.external_signal();
    let token = task_token.clone();
    let listener = signal.add_listener(move |_| {
        token.cancel(CancelReason::UserCancel);
        Ok(())
    });
    // A signal aborted before the run opened never fires again.
    if signal.aborted() {
        task_token.cancel(CancelReason::UserCancel);
    }

    let unsubscribe = if is_interactive(mode) {
        Some(watch_budget_config(&deps.port, &budget, &run_id)?)
    } else {
        None
    };

    // The loop is the only writer of the state; every mode starts in PLANNING.
    let state = create_initial_state(request.prompt.clone());
    let mut run = Loop {
        deps,
        request,
        io,
        policy,
        clock,
        ledger,
        budget,
        bus,
        state,
        setup: None,
        terminal_reason: None,
        terminal_status: TerminalStatus::Completed,
        tool_trace: Vec::new(),
        touched_files: Vec::new(),
        budget_stop_saved: false,
    };
    let outcome = run_loop(&mut run).await;

    // Every exit: the subscription and the listener go, the terminal state is recorded, the
    // clock and the bus close.
    if let Some(unsubscribe) = unsubscribe {
        unsubscribe();
    }
    signal.remove_listener(listener);
    if let Some(setup) = run.setup.take() {
        // The token's reason is read before `dispose` stamps a wind-down on a live token.
        let persisted = start(run.deps.port.persist_terminal(PersistTerminalParams {
            state: run.state.clone(),
            setup,
            cancel_reason: run.clock.task_token().reason(),
            // A run that threw never finalized its status.
            terminal_status: if outcome.is_ok() {
                run.terminal_status
            } else {
                TerminalStatus::Failed
            },
            terminal_reason: run.terminal_reason.clone(),
        }))
        .await;
        if let Err(error) = persisted {
            let mut meta = Meta::new();
            meta.insert("error", Value::String(error.message.as_str().into()));
            let _ = get_logger_safe().warn("[v2-runner] terminal persist failed", Some(meta));
        }
    }
    run.clock.dispose();
    run.bus.close().await;
    outcome
}
