//! The unified loop: the prologue, the epochs of steps and the terminal.

use std::any::Any;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::events::agent_event::{EmittableEvent, HeartbeatSource};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::billed_call::{ServedUsage, ServedUsageSink};
use sb_contracts::agents::supervisor::supervisor_types::{ToolTraceRow, WorkerUsageEvent};
use sb_contracts::traits::ParentRun;
use sb_goals::goals::decomposition_usage::report_failed_attempt_usage;
use sb_js::json::{Value, stringify};
use sb_js::jsre::RegExp;
use sb_kernel::agent_core::control::failure_ledger::{FailureLedger, RunVerdict, VerdictInput};
use sb_kernel::agent_core::control::policy::RunBudgetPolicy;
use sb_kernel::agent_core::control::run_clock::{CallLimits, RunClock};
use sb_kernel::agent_core::control::verdict_loop_action::{
    AbortControl, LoopActionControl, map_verdict_to_loop_action,
};
use sb_kernel::agent_core::engine::phase_write_access::{PhaseCallSplit, split_calls_by_phase};
use sb_kernel::agent_core::events::event_bus::AgentRunEventBus;
use sb_kernel::agent_core::events::heartbeat_guard::guarded_sleep;
use sb_kernel::agent_core::model::model_gateway::ModelCallRequest;
use sb_log::{Meta, get_logger_safe};
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_rt::{Task, start};

use super::arbitration::{Waits, Yield, clock_budget_verdict, handle_plan_yield, handle_yield};
use super::checkpoints::trace_params;
use super::epoch::{budget_checkpoint, push_continuation, rolling_checkpoint};
use super::helpers::{
    is_interactive, merge_usage, phase_changed_event, stopped_status, to_result_usage,
};
use super::phases::execute::{advance_after_tools, execute_tools, finish_tools};
use super::run_lifecycle::V2RunnerDeps;
use super::waits::{intent_ack, keep_alive_while};
use crate::agent_core::runner::agent_runner::{
    AgentRunRequest, AgentRunResult, IOStrategy, ParentRunScope, RunnerMode, TerminalStatus,
};
use crate::agent_core::runner::assemble_step_context::{Step, assemble_step_context};
use crate::agent_core::runner::orchestrator_port::{
    DispatchEndTurnParams, DispatchReflectionParams, ExecuteToolCallsParams,
    GoalDecompositionParams, ParseReflectionDecisionParams, PlanPhaseParams, PlanPhaseYield,
    PreparedIteration, ReflectionDecision, ResultProjectionParams, RunSetup, Terminal,
    UnfinishedStatus,
};
use crate::agent_core::runner::setup_input::setup_input_of;

/// What a run holds. The fields the epilogue reads are its own, so that they are there on every
/// exit.
pub(super) struct Loop {
    pub deps: V2RunnerDeps,
    pub request: AgentRunRequest,
    pub io: Rc<dyn IOStrategy>,
    pub policy: RunBudgetPolicy,
    pub clock: Rc<dyn RunClock>,
    pub ledger: Rc<dyn FailureLedger>,
    pub budget: Rc<dyn Budget>,
    pub bus: Rc<dyn AgentRunEventBus>,
    pub state: AgentState,
    pub setup: Option<RunSetup>,
    pub terminal_reason: Option<String>,
    pub terminal_status: TerminalStatus,
    pub tool_trace: Vec<ToolTraceRow>,
    pub touched_files: Vec<String>,
    pub budget_stop_saved: bool,
}

/// How a step leaves the loop.
enum Next {
    /// The next step.
    Step,
    /// The run is over.
    End,
}

/// What lasts across the steps of one run.
struct Accumulators {
    last_provider: String,
    usage_total: Option<WorkerUsageEvent>,
    step_no: f64,
    /// Three truncated turns without tool calls in a row abort the run.
    consecutive_max_tokens: u32,
}

/// A run that asks because the providers are down is answered by waiting, not by a person.
fn blocked_reason(asked: &str) -> Result<&'static str, AppError> {
    let outage = RegExp::from_str("provider|cooldown|quota|unavailable|rate.?limit", "i")
        .and_then(|mut re| re.try_test(&asked.encode_utf16().collect::<Vec<_>>()))
        .map_err(|e| AppError::new(e.message))?;
    Ok(if outage {
        "blocked:provider_unavailable"
    } else {
        "blocked:ask_user"
    })
}

pub(super) async fn run_loop(run: &mut Loop) -> Result<AgentRunResult, AppError> {
    let port = run.deps.port.clone();
    let mode = run.io.mode();
    let input = setup_input_of(&run.request, mode);
    let setup = start(port.setup_run(input)).await?;
    run.setup = Some(setup.clone());
    // The prologue's learned insights reach the planning prompt through the state.
    if let Some(insights) = setup.learned_insights.as_ref().filter(|i| !i.is_empty()) {
        run.state.learned_insights = insights.clone();
    }

    run.emit(EmittableEvent::RunStarted {
        prompt: run.request.prompt.clone(),
        mode: mode.as_str().to_owned(),
    });
    intent_ack(run.bus.as_ref(), &run.request.prompt).await;

    let mut acc = Accumulators {
        last_provider: "unknown".to_owned(),
        usage_total: None,
        step_no: 0.0,
        consecutive_max_tokens: 0,
    };
    let mut epoch = 0.0;

    // What the run lends its tool turns. Tool calls are not raced against a cancel: a tool may
    // be writing into the lease the caller releases once the run returns.
    let run_scope: Rc<dyn ParentRun> = Rc::new(ParentRunScope {
        signal: run.clock.task_token().signal().clone(),
        budget: run.budget.clone(),
        clock_view: run.clock.view(),
        metric_id: Some(setup.metric_id.clone()).filter(|id| !id.is_empty()),
        instinct_user_id: setup.instinct_user_id.clone(),
    });

    loop {
        let iter_limit = if is_interactive(mode) {
            port.get_interactive_iteration_limit()?
        } else {
            port.get_background_epoch_iteration_limit()?
        };

        let mut iter = 0.0;
        let mut ended = false;
        while iter < iter_limit {
            if let Next::End = step(run, &mut acc, &setup, &run_scope).await? {
                ended = true;
                break;
            }
            iter += 1.0;
        }
        if ended {
            break;
        }

        // Epoch rollover.
        if is_interactive(mode) && !port.can_auto_continue_interactive_epoch(epoch + 1.0)? {
            // Stays "completed": the budget was reached, nothing failed.
            run.end("max-iterations".to_owned());
            break;
        }
        let cap_reached = run.request.max_epochs.is_some_and(|max| epoch + 1.0 >= max);
        // An interactive run that got here was let continue by the check above; the background
        // switch is not its to consult.
        if cap_reached
            || (!is_interactive(mode) && !port.can_auto_continue_background_epoch(epoch + 1.0)?)
        {
            // The end-of-epoch side effects run on the stop path too, once.
            start(port.on_epoch_rollover(false, epoch, run.state.clone())?).await?;
            run.terminal_status = TerminalStatus::Blocked;
            run.end("epoch-budget-exhausted".to_owned());
            break;
        }
        start(port.on_epoch_rollover(true, epoch, run.state.clone())?).await?;
        // A process death mid-epoch then loses at most one epoch.
        let checkpoint = rolling_checkpoint(&run.request, &run.state, epoch)
            .map_err(|e| AppError::new(e.message))?;
        start(port.save_rolling_checkpoint(checkpoint)).await?;
        acc.consecutive_max_tokens = 0;
        epoch += 1.0;
        start(guarded_sleep(
            run.bus.clone(),
            run.deps.clock.clone(),
            0.0,
            EmittableEvent::EpochRolled { epoch },
            None,
        ))
        .await;
    }

    terminal(run, acc)
}

/// The terminal ordering: the final text, `run.ended`, then the projection.
fn terminal(run: &mut Loop, acc: Accumulators) -> Result<AgentRunResult, AppError> {
    let port = run.deps.port.clone();
    let status = run.terminal_status;
    // A verdict stop leaves no visible answer behind, so the reason goes with the request.
    let last = port.synthesize_final(
        &run.state,
        run.io.mode(),
        Terminal {
            reason: run.terminal_reason.clone(),
            status,
        },
    )?;
    run.emit(EmittableEvent::RunEnded { status });

    let cancel_reason = run.clock.task_token().reason();
    let projection = port.build_result_projection(ResultProjectionParams {
        r#final: last.clone(),
        tool_trace: run.tool_trace.clone(),
        touched_files: run.touched_files.clone(),
    })?;

    Ok(AgentRunResult {
        status,
        final_text: last.text,
        final_summary: last.summary,
        reason: run.terminal_reason.clone(),
        provider: if projection.provider.is_empty() {
            acc.last_provider
        } else {
            projection.provider
        },
        model: projection.model,
        catalog_version: projection.catalog_version,
        assignment_version: projection.assignment_version,
        workspace_id: projection.workspace_id,
        touched_files: projection.touched_files,
        tool_trace: projection.tool_trace,
        verification_results: projection.verification_results,
        review_findings: projection.review_findings,
        artifacts: projection.artifacts,
        usage: to_result_usage(acc.usage_total.as_ref()),
        terminal_state: Some(run.state.clone()),
        cancel_reason,
    })
}

impl Loop {
    fn emit(&self, event: EmittableEvent) {
        self.bus.emit(event);
    }

    /// The reason the run ends with, and its `run.ending`.
    fn end(&mut self, reason: String) {
        self.terminal_reason = Some(reason.clone());
        self.emit(EmittableEvent::RunEnding { reason });
    }

    fn waits(&self) -> Waits {
        Waits {
            bus: self.bus.clone(),
            clock: self.deps.clock.clone(),
            mode: self.io.mode(),
        }
    }

    fn verdict_input(&self) -> VerdictInput {
        clock_budget_verdict(self.clock.as_ref(), self.budget.as_ref(), &self.state)
    }

    /// The budget-exceeded checkpoint, written from every budget stop and at most once.
    fn save_budget_stop(&mut self) -> Task<Result<(), AppError>> {
        if std::mem::replace(&mut self.budget_stop_saved, true) {
            return start(std::future::ready(Ok(())));
        }
        let params = budget_checkpoint(&self.request, &self.budget, &self.touched_files);
        let saved = start(self.deps.port.save_budget_exceeded_checkpoint(params));
        start(async move { saved.await })
    }

    /// A step that keeps the run going ends here.
    fn complete_step(&self, from: AgentPhase, step: f64) {
        if let Some(moved) = phase_changed_event(from, self.state.phase) {
            self.emit(moved);
        }
        self.step_completed(step);
    }

    fn step_completed(&self, step: f64) {
        self.emit(EmittableEvent::StepCompleted {
            step,
            phase: self.state.phase,
        });
    }

    /// The end a stop verdict gives the run at the gate or a reflection boundary.
    fn status_of(&mut self, verdict: &RunVerdict, current: TerminalStatus) -> Option<String> {
        let RunVerdict::Stop { reason, finalize } = verdict else {
            return None;
        };
        self.terminal_status = stopped_status(*finalize, self.io.mode(), current, reason);
        Some(reason.describe())
    }
}

/// One step: the gate, the one model call, and what its answer asks for.
async fn step(
    run: &mut Loop,
    acc: &mut Accumulators,
    setup: &RunSetup,
    run_scope: &Rc<dyn ParentRun>,
) -> Result<Next, AppError> {
    let port = run.deps.port.clone();
    let mode = run.io.mode();
    acc.step_no += 1.0;
    let step_no = acc.step_no;

    // The gate: the live budget is read again and a verdict comes before any step. It passes no
    // failure and no proposed completion, so the ledger can only stop it or let it through.
    let gate = run.ledger.verdict(&run.verdict_input());
    if let RunVerdict::Stop { reason, .. } = &gate {
        let resource = match reason {
            sb_rt::CancelReason::BudgetExhausted { resource } => Some(*resource),
            _ => None,
        };
        run.terminal_reason = run.status_of(&gate, TerminalStatus::Completed);
        if let Some(resource) = resource {
            run.save_budget_stop().await?;
            // The interactive token stop shows its own notice.
            if is_interactive(mode) && resource == sb_rt::TokenResource::Tokens {
                start(port.render_interactive_budget_exceeded()).await?;
            }
        }
        let reason = run.terminal_reason.clone().unwrap_or_default();
        run.emit(EmittableEvent::RunEnding { reason });
        return Ok(Next::End);
    }

    let call = run.clock.enter_call(CallLimits {
        first_response_ms: run.policy.call_first_response_ms,
        stall_ms: run.policy.call_stall_ms,
        hard_ms: run.policy.call_hard_ms,
    });

    let prepared = assemble_step_context(
        port.as_ref(),
        setup,
        &Step {
            prompt: &run.request.prompt,
            state: &run.state,
            mode,
        },
    )?;
    // Attributed by the assignment's name: the provider may be a chain with a synthetic one.
    let assigned = prepared.current_assignment.provider_name.clone();
    if !assigned.is_empty() {
        acc.last_provider = assigned.clone();
    }

    run.emit(EmittableEvent::StepStarted {
        step: step_no,
        phase: run.state.phase,
    });

    // The one model call. A pending call is bounded by its own ceilings; it beats meanwhile.
    let request = ModelCallRequest {
        chat_id: run.request.chat_id.clone(),
        system_prompt: prepared.active_prompt.clone(),
        turn_context: Some(prepared.turn_context.clone()),
        session: setup.session.clone() as Rc<dyn Any>,
        provider: prepared.current_provider.clone(),
        tool_definitions: prepared.current_tool_definitions.clone(),
        external_signal: Some(run.io.external_signal()),
        run_clock: Some(Rc::new(run.clock.clone()) as Rc<dyn Any>),
    };
    let (gateway, bus) = (run.deps.gateway.clone(), run.bus.clone());
    let pending = start(async move { gateway.call(request, bus).await });
    let beat = run.beat(HeartbeatSource::ModelPending);
    let outcome = start(keep_alive_while(run.deps.clock.clone(), pending, beat)).await;
    call.leave();

    // Usage and the execution trace.
    if let Ok(result) = &outcome {
        record_served(run, acc, setup, &prepared, result)?;
    }

    // A thrown or empty reply: the verdict gate arbitrates.
    if let Err(error) = &outcome {
        record_failed_usage(run, acc, &prepared, error)?;
    }
    let result = match outcome {
        Ok(result) if !result.empty => result,
        _ => return failed_step(run, &assigned, step_no).await,
    };

    port.record_health_success(&assigned)?;
    let response = result.response;

    // A turn cut off by max_tokens that carries no tool call is continued.
    if response.stop_reason
        == sb_contracts::agents::providers::provider_core_interface::StopReason::MaxTokens
        && response.tool_calls.is_empty()
    {
        acc.consecutive_max_tokens += 1;
        if acc.consecutive_max_tokens >= 3 {
            let mut meta = Meta::new();
            meta.insert("chatId", Value::String(run.request.chat_id.as_str().into()));
            let _ = get_logger_safe().error(
                "max_tokens on 3 consecutive calls — aborting to prevent runaway accumulation",
                Some(meta),
            );
            run.terminal_status = if is_interactive(mode) {
                TerminalStatus::Completed
            } else {
                TerminalStatus::Blocked
            };
            run.end("max-tokens-runaway".to_owned());
            return Ok(Next::End);
        }
        push_continuation(setup, &response.text);
        run.step_completed(step_no);
        return Ok(Next::Step);
    }
    acc.consecutive_max_tokens = 0;

    // The turn's calls, split once by the phase they were made in, before anything reads them.
    let calls = split_calls_by_phase(&response.tool_calls, run.state.phase, &|name, phase| {
        port.phase_refuses(name, phase)
    });
    log_refusals(run, &calls);

    // REPLANNING takes this branch too: the plan phase is the only way out of it.
    if matches!(
        run.state.phase,
        AgentPhase::Planning | AgentPhase::Replanning
    ) {
        return plan_step(run, setup, run_scope, &prepared, &response, calls, step_no).await;
    }
    if run.state.phase == AgentPhase::Reflecting {
        return reflect_step(run, setup, run_scope, &prepared, &response, step_no).await;
    }

    // EXECUTING with tool calls.
    if !calls.as_made.is_empty() {
        let previous = run.state.phase;
        let turn = tool_turn(run, setup, run_scope, &response, calls, run.state.clone()).await?;
        run.state = match turn {
            Some(advanced) => advanced,
            None => advance_after_tools(run.state.clone()),
        };
        run.complete_step(previous, step_no);
        return Ok(Next::Step);
    }

    // EXECUTING without tools: the end turn.
    let end = start(port.dispatch_end_turn(DispatchEndTurnParams {
        mode,
        agent_state: run.state.clone(),
        response_text: response.text.clone(),
        chat_id: run.request.chat_id.clone(),
        session: setup.session.clone(),
        run_scope: Some(run_scope.clone()),
    }))
    .await?;
    let previous = run.state.phase;
    run.state = end.agent_state;
    // The handler turned the end turn into a continuation.
    if end.continue_run {
        run.complete_step(previous, step_no);
        return Ok(Next::Step);
    }
    if let Some(status) = end.terminal_status {
        let (status, reason) = match status {
            UnfinishedStatus::Failed => (TerminalStatus::Failed, "terminal-failure"),
            UnfinishedStatus::Blocked if end.awaits_answer => {
                (TerminalStatus::Blocked, "blocked:question")
            }
            UnfinishedStatus::Blocked => (TerminalStatus::Blocked, "blocked"),
        };
        run.terminal_status = status;
        run.terminal_reason = Some(reason.to_owned());
    }
    run.step_completed(step_no);
    run.emit(EmittableEvent::RunEnding {
        reason: "end_turn".to_owned(),
    });
    Ok(Next::End)
}

impl Loop {
    fn beat(&self, source: HeartbeatSource) -> Rc<dyn Fn()> {
        let bus = self.bus.clone();
        Rc::new(move || {
            bus.emit(EmittableEvent::Heartbeat { source });
        })
    }
}

/// Bills and attributes the member that answered, then traces the step.
fn record_served(
    run: &mut Loop,
    acc: &mut Accumulators,
    setup: &RunSetup,
    prepared: &PreparedIteration,
    result: &sb_kernel::agent_core::model::model_gateway::ModelCallResult,
) -> Result<(), AppError> {
    let port = run.deps.port.clone();
    let response = &result.response;
    let assignment = &prepared.current_assignment;
    let served_by = response.served_by.as_ref();
    let (provider, model) = resolve_served_identity(
        &assignment.provider_name,
        assignment.model_id.as_deref(),
        served_by,
    );
    port.note_served_by(served_by)?;
    acc.usage_total = Some(merge_usage(
        acc.usage_total.as_ref(),
        &provider,
        response.usage.as_ref(),
    ));
    port.record_provider_usage(&provider, response.usage.as_ref(), model.as_deref())?;
    // The attempt the chain superseded on the way was consumed too.
    if let Some(lost) = &response.auxiliary_usage {
        acc.usage_total = Some(merge_usage(acc.usage_total.as_ref(), &provider, Some(lost)));
        port.record_provider_usage(&provider, Some(lost), model.as_deref())?;
    }
    // The provider's own count of what it received drives compaction.
    if let Some(usage) = response.usage.as_ref().filter(|u| u.input_tokens > 0.0) {
        setup.session.borrow_mut().last_input_tokens = Some(usage.input_tokens);
    }
    port.record_execution_trace(trace_params(
        &run.request,
        prepared,
        &run.state,
        setup,
        served_by,
    ))
}

/// What a call that threw had already spent, billed under the member that spent it.
fn record_failed_usage(
    run: &mut Loop,
    acc: &mut Accumulators,
    prepared: &PreparedIteration,
    error: &AppError,
) -> Result<(), AppError> {
    let assignment = &prepared.current_assignment;
    let failure: Rc<std::cell::RefCell<Option<AppError>>> = Rc::default();
    let total = Rc::new(std::cell::RefCell::new(acc.usage_total.take()));
    let sink: ServedUsageSink = {
        let (port, failure, total) = (run.deps.port.clone(), failure.clone(), total.clone());
        let assigned_model = assignment.model_id.clone();
        Rc::new(move |served: ServedUsage| {
            // A record that threw ends the reporting.
            if failure.borrow().is_some() {
                return;
            }
            let model = served.model.clone().or_else(|| assigned_model.clone());
            let merged = merge_usage(
                total.borrow().as_ref(),
                &served.provider,
                Some(&served.usage),
            );
            total.replace(Some(merged));
            if let Err(error) =
                port.record_provider_usage(&served.provider, Some(&served.usage), model.as_deref())
            {
                failure.replace(Some(error));
            }
        })
    };
    report_failed_attempt_usage(Some(&sink), error, &assignment.provider_name, None);
    acc.usage_total = total.take();
    match failure.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

async fn failed_step(run: &mut Loop, provider: &str, step_no: f64) -> Result<Next, AppError> {
    // A benign cancel is never a provider failure: nothing is recorded against its health.
    let task_reason = run.clock.task_token().reason();
    if let Some(reason) = task_reason.as_ref().filter(|r| r.is_benign()) {
        run.end(reason.describe());
        return Ok(Next::End);
    }
    let contribution = run.deps.port.classify_failure_for_verdict(provider)?;
    let verdict = run.ledger.verdict(&VerdictInput {
        task_cancel_reason: task_reason.or(contribution.task_cancel_reason),
        // The only verdict that may ask the user or back off on health.
        last_step_failed: true,
        ..run.verdict_input()
    });
    let action = map_verdict_to_loop_action(&verdict, AbortControl::Break);
    if action.control == LoopActionControl::Break {
        let current = run.terminal_status;
        let reason = run
            .status_of(&verdict, current)
            .unwrap_or_else(|| "provider-failure".to_owned());
        run.end(reason);
        return Ok(Next::End);
    }
    // One owner of the backoff; the task token wakes it early.
    let asked = match &verdict {
        RunVerdict::AskUser { reason, .. } => reason.clone(),
        _ => String::new(),
    };
    let token = run.clock.task_token();
    let yielded = start(handle_yield(run.waits(), verdict, action.backoff_ms, token)).await;
    if yielded == Yield::Blocked {
        run.terminal_status = TerminalStatus::Blocked;
        // An outage is not a question for a person.
        if run.terminal_reason.is_none() {
            run.terminal_reason = Some(blocked_reason(&asked)?.to_owned());
        }
        return Ok(Next::End);
    }
    run.step_completed(step_no);
    Ok(Next::Step)
}

fn log_refusals(run: &Loop, calls: &PhaseCallSplit) {
    if calls.refusals.is_empty() {
        return;
    }
    let tools = calls
        .as_made
        .iter()
        .filter(|call| calls.refusal(&call.id).is_some())
        .map(|call| Value::String(call.name.as_str().into()))
        .collect();
    let mut meta = Meta::new();
    meta.insert("chatId", Value::String(run.request.chat_id.as_str().into()));
    meta.insert("phase", Value::String(run.state.phase.as_str().into()));
    meta.insert("tools", Value::Array(tools));
    meta.insert("at", Value::String("spine".into()));
    let _ = get_logger_safe().info("Phase write refused", Some(meta));
}

/// Announces the calls that run, runs the turn in the phase `made_in` and takes its rows. The
/// state the port advanced to is the caller's to apply.
async fn tool_turn(
    run: &mut Loop,
    setup: &RunSetup,
    run_scope: &Rc<dyn ParentRun>,
    response: &sb_contracts::agents::providers::provider_core_interface::ProviderResponse,
    calls: PhaseCallSplit,
    made_in: AgentState,
) -> Result<Option<AgentState>, AppError> {
    for call in &calls.runnable {
        run.emit(EmittableEvent::ToolStarted {
            tool_name: call.name.clone(),
            tool_call_id: event_call_id(&call.id)?,
        });
    }
    let params = ExecuteToolCallsParams {
        calls: calls.runnable.clone(),
        session: setup.session.clone(),
        state: made_in,
        response_text: response.text.clone(),
        run_scope: run_scope.clone(),
        split: calls,
    };
    let beat = run.beat(HeartbeatSource::ToolRunning);
    let turn = start(execute_tools(
        run.deps.port.clone(),
        run.deps.clock.clone(),
        params,
        beat,
    ))
    .await?;
    finish_tools(
        &turn.trace,
        &mut run.tool_trace,
        &mut run.touched_files,
        run.bus.as_ref(),
    );
    if let Some(signal) = turn.progress_signal {
        run.emit(EmittableEvent::Narrative { signal });
    }
    Ok(turn.advanced_state)
}

/// PLANNING and REPLANNING: the plan transition, goal decomposition and the turn's reads.
async fn plan_step(
    run: &mut Loop,
    setup: &RunSetup,
    run_scope: &Rc<dyn ParentRun>,
    prepared: &PreparedIteration,
    response: &sb_contracts::agents::providers::provider_core_interface::ProviderResponse,
    calls: PhaseCallSplit,
    step_no: f64,
) -> Result<Next, AppError> {
    let port = run.deps.port.clone();
    let previous = run.state.phase;
    let plan = start(port.handle_plan_phase(PlanPhaseParams {
        mode: run.io.mode(),
        agent_state: run.state.clone(),
        response_text: response.text.clone(),
        provider_name: prepared.current_assignment.provider_name.clone(),
        model_id: prepared.current_assignment.model_id.clone(),
        chat_id: run.request.chat_id.clone(),
        tool_call_count: calls.runnable.len() as f64,
    }))
    .await?;
    run.state = plan.agent_state;
    if let Some(asked) = plan.r#yield {
        let handoff = matches!(asked, PlanPhaseYield::GoalHandoff { .. });
        let yielded = start(handle_plan_yield(run.waits(), asked)).await;
        if yielded == Yield::Blocked {
            run.terminal_status = TerminalStatus::Blocked;
            run.terminal_reason = Some("blocked:ask_user".to_owned());
            return Ok(Next::End);
        }
        // The run ends before decomposition, which would run a handed-off goal again inline.
        if yielded == Yield::Terminate {
            run.terminal_status = TerminalStatus::Completed;
            run.end(
                if handoff {
                    "goal-handoff"
                } else {
                    "plan-review"
                }
                .to_owned(),
            );
            return Ok(Next::End);
        }
    }
    run.state = start(port.decompose_goals_if_planning(GoalDecompositionParams {
        agent_state: run.state.clone(),
        response_text: response.text.clone(),
        chat_id: run.request.chat_id.clone(),
        signal: Some(run_scope.signal()),
    }))
    .await?;
    // The planning turn's calls run in the phase they were made in; the phase the transition
    // produced is kept.
    if !calls.as_made.is_empty() {
        let made_in = AgentState {
            phase: previous,
            ..run.state.clone()
        };
        if let Some(advanced) = tool_turn(run, setup, run_scope, response, calls, made_in).await? {
            run.state = AgentState {
                phase: run.state.phase,
                ..advanced
            };
        }
    }
    run.complete_step(previous, step_no);
    Ok(Next::Step)
}

/// REFLECTING: the model's decision, the boundary verdict and the dispatch.
async fn reflect_step(
    run: &mut Loop,
    setup: &RunSetup,
    run_scope: &Rc<dyn ParentRun>,
    prepared: &PreparedIteration,
    response: &sb_contracts::agents::providers::provider_core_interface::ProviderResponse,
    step_no: f64,
) -> Result<Next, AppError> {
    let port = run.deps.port.clone();
    let mode: RunnerMode = run.io.mode();
    let previous = run.state.phase;
    let parsed = start(
        port.parse_reflection_decision(ParseReflectionDecisionParams {
            agent_state: run.state.clone(),
            response_text: response.text.clone(),
            provider_name: prepared.current_assignment.provider_name.clone(),
            model_id: prepared.current_assignment.model_id.clone(),
        }),
    )
    .await?;
    if parsed.was_override {
        run.state.reflection_override_count += 1.0;
    }
    // Only a DONE decision proposes completion.
    let proposed_done = matches!(
        parsed.decision,
        ReflectionDecision::Done | ReflectionDecision::DoneWithSuggestions
    );
    let arbitrate = |run: &Loop, wants_extend: bool| {
        run.ledger.verdict(&VerdictInput {
            task_cancel_reason: run.clock.task_token().reason(),
            model_proposed_done: proposed_done,
            reflection_wants_extend: wants_extend,
            ..run.verdict_input()
        })
    };
    let verdict = arbitrate(run, false);
    if matches!(verdict, RunVerdict::Stop { .. }) {
        // Terminators win over the reflection.
        return stop_at_boundary(run, &verdict).await;
    }
    let reflection = start(port.dispatch_reflection(DispatchReflectionParams {
        mode,
        agent_state: run.state.clone(),
        decision: parsed.decision,
        response_text: response.text.clone(),
        chat_id: run.request.chat_id.clone(),
        session: setup.session.clone(),
        run_scope: Some(run_scope.clone()),
    }))
    .await?;
    run.state = reflection.agent_state;
    // A handler that extends past the model's DONE goes back through the ledger, so that its
    // other rules can still end the run.
    let after = if reflection.extend_requested {
        arbitrate(run, true)
    } else {
        verdict
    };
    if matches!(after, RunVerdict::Stop { .. }) {
        return stop_at_boundary(run, &after).await;
    }
    if reflection.terminal || after == RunVerdict::Done {
        let reason = if reflection.awaits_answer && !is_interactive(mode) {
            "blocked:question".to_owned()
        } else {
            reflection
                .reason
                .clone()
                .unwrap_or_else(|| "done".to_owned())
        };
        // An honest failure report is not a success.
        match reflection.reason.as_deref() {
            Some("failed") => run.terminal_status = TerminalStatus::Failed,
            Some("blocked" | "self-managed-write-rejected") if !is_interactive(mode) => {
                run.terminal_status = TerminalStatus::Blocked;
            }
            _ => {}
        }
        run.end(reason);
        return Ok(Next::End);
    }
    run.complete_step(previous, step_no);
    Ok(Next::Step)
}

async fn stop_at_boundary(run: &mut Loop, verdict: &RunVerdict) -> Result<Next, AppError> {
    let budget_stop = matches!(
        verdict,
        RunVerdict::Stop {
            reason: sb_rt::CancelReason::BudgetExhausted { .. },
            ..
        }
    );
    run.terminal_reason = run.status_of(verdict, TerminalStatus::Completed);
    if budget_stop {
        run.save_budget_stop().await?;
    }
    let reason = run.terminal_reason.clone().unwrap_or_default();
    run.emit(EmittableEvent::RunEnding { reason });
    Ok(Next::End)
}

/// The id of a call as the event carries it: a text as it is (which it is as a rule), any other
/// value as its JSON text, an absent one as empty.
fn event_call_id(id: &Value) -> Result<String, AppError> {
    match id {
        Value::String(text) => Ok(text.to_string_lossy()),
        Value::Undefined => Ok(String::new()),
        other => stringify(other).map_err(|e| AppError::new(e.message)),
    }
}
