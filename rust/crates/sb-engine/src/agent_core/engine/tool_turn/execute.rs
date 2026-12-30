//! The tool turn: run and track the batch, mark the loop tracker, consult on a critical step,
//! record the steps, push the answers, refresh memory and report.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    TaskClassification, TaskComplexity, TaskCriticality, TaskType,
};
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger_safe};
use sb_rt::start;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::ToolExecutionOptions;
use sb_turn::agents::orchestrator_loop_shared::{
    Classifying, ConsensusContext, ExecuteAndTrackToolsParams, TrackToolResults,
    execute_and_track_tools, run_consensus_if_available,
};
use sb_turn::agents::orchestrator_loop_utils::{
    build_tool_result_content_blocks, record_step_results_and_check_reflection,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::consensus::resolve_consensus_review_assignment;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};
use sb_turn::agents::orchestrator_tool_execution::{
    Conforming, Recovering, ToolTrackingParams, WorkerCollector, track_and_record_tool_results,
};
use sb_verify::agents::autonomy::error_recovery::ErrorRecoveryEngine;
use sb_verify::agents::autonomy::strada_conformance::StradaConformanceGuard;

use super::history::tool_turn_message;
use super::loop_gate::mark_tool_turn;
use super::projection::{is_plain_loop, summarize_plain_loop_batch, trace_rows};
use super::recall::refresh_after_tools;
use super::review::review_task_prompt;
use super::{PlainLoopStep, ToolTurnDeps};
use crate::agent_core::engine::accounting::{
    AccountingDeps, RecordExecutionTraceParams, RecordPhaseOutcomeParams, consensus_usage_sink,
    record_execution_trace, record_phase_outcome,
};
use crate::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use crate::agent_core::engine::review::EngineClassifier;
use crate::agent_core::runner::orchestrator_port::{ExecuteToolCallsParams, ToolTurnResult};

/// The reflection cadence of the agent-core route.
const REFLECT_INTERVAL: f64 = 3.0;

struct Conformance(Rc<StradaConformanceGuard>);
impl Conforming for Conformance {
    fn track_tool_call(
        &mut self,
        name: &str,
        input: &Object,
        is_error: bool,
        content: &JsString,
        metadata: Option<&Object>,
    ) -> Result<(), AppError> {
        self.0
            .track_tool_call(name, input, is_error, content, metadata)
            .map_err(|e| AppError::new(e.to_string()))
    }
}

struct Recovery(Rc<ErrorRecoveryEngine>);
impl Recovering for Recovery {
    fn analyze(
        &mut self,
        name: &str,
        result: &sb_contracts::agents::providers::provider_core_interface::ToolResult,
    ) -> Result<Option<sb_verify::agents::autonomy::error_recovery::ErrorAnalysis>, AppError> {
        self.0.analyze(name, result)
    }
}

struct Classifier(Rc<dyn EngineClassifier>);
impl Classifying for Classifier {
    fn classify(&self, prompt: &JsString) -> TaskClassification {
        self.0.classify(&prompt.to_string_lossy())
    }
    fn classify_tool_call(&self, name: &str, _input: &Object) -> TaskClassification {
        self.0.classify_tool_call(name)
    }
}

/// `trackAndRecordToolResults` with this run's trackers.
fn tracking(
    deps: Rc<dyn ToolTurnDeps>,
    run_ctx: Rc<EngineRunContext>,
    phase: sb_contracts::agents::agent_state::AgentPhase,
    provider_name: String,
    model_id: Option<String>,
) -> TrackToolResults {
    Box::new(move |chat_id, calls, results| {
        // The collector is one object to the handlers and the tracking: lend it its lists.
        let mut collector = run_ctx.worker_collector.as_ref().map(|held| {
            let mut held = held.borrow_mut();
            WorkerCollector {
                child_worker_results: std::mem::take(&mut held.child_worker_results),
                tool_trace: std::mem::take(&mut held.tool_trace),
            }
        });
        let sink = Rc::clone(&deps);
        let emit = move |chat: &str,
                    call: &ToolCall,
                    result: &sb_contracts::agents::providers::provider_core_interface::ToolResult,
                    signature: Option<
            &sb_contracts::learning::error_signature::ErrorSignature,
        >| sink.emit_tool_result(chat, call, result, signature);
        let outcome = track_and_record_tool_results(ToolTrackingParams {
            chat_id,
            tool_calls: calls,
            tool_results: results,
            task_planner: &mut *run_ctx.task_planner.borrow_mut(),
            self_verification: &mut *run_ctx.self_verification.borrow_mut(),
            strada_conformance: &mut Conformance(Rc::clone(&run_ctx.strada_conformance)),
            error_recovery: &mut Recovery(Rc::clone(&run_ctx.error_recovery)),
            execution_journal: &mut *run_ctx.execution_journal.borrow_mut(),
            agent_phase: phase,
            provider_name: &provider_name,
            model_id: model_id.as_deref(),
            emit_tool_result: &emit,
            worker_collector: collector.as_mut(),
            workspace_id: None,
        });
        if let (Some(lent), Some(held)) = (collector, &run_ctx.worker_collector) {
            let mut held = held.borrow_mut();
            held.child_worker_results = lent.child_worker_results;
            held.tool_trace = lent.tool_trace;
        }
        outcome
    })
}

fn cannot_read(key: &str) -> AppError {
    crate::error::js_error(sb_js::JsError {
        kind: sb_js::ErrorKind::TypeError,
        message: format!("Cannot read properties of undefined (reading '{key}')"),
    })
}

/// Fills the strategy's place where the run has none; its roles are never read.
fn stand_in_strategy(assignment: &SupervisorAssignment) -> SupervisorExecutionStrategy {
    SupervisorExecutionStrategy {
        task: TaskClassification {
            r#type: TaskType::Analysis,
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Low,
        },
        planner: assignment.clone(),
        executor: assignment.clone(),
        reviewer: assignment.clone(),
        synthesizer: assignment.clone(),
        uses_multiple_providers: false,
        provider_pinned: false,
    }
}

pub async fn port_execute_tool_turn(
    deps: Rc<dyn ToolTurnDeps>,
    params: ExecuteToolCallsParams,
    run_ctx: Rc<EngineRunContext>,
) -> Result<ToolTurnResult, AppError> {
    let ExecuteToolCallsParams {
        calls: _,
        session,
        state: agent_state,
        response_text,
        run_scope,
        split,
    } = params;
    // The calls that run: everything below reads them and their results only. A refused call is
    // in the assistant turn the model made and answered there.
    let tool_calls = split.runnable.clone();
    let chat_id = run_ctx.chat_id.clone();
    let assignment = run_ctx.last_assignment.borrow().clone();
    let strategy = run_ctx.execution_strategy.borrow().clone();
    // The run's request, pinned at setup.
    let request_text = run_ctx.request_text.clone();
    let task_description = agent_state.task_description.clone();
    let clean_verdicts_before = run_ctx.self_verification.borrow().get_clean_verdict_count();

    let interactive = run_ctx.tool_exec_mode == ToolExecutionMode::Interactive;
    let options = ToolExecutionOptions {
        mode: Some(run_ctx.tool_exec_mode),
        // Only the interactive route resolves the user's stored autonomy preferences.
        user_id: run_ctx.user_id.clone().filter(|_| interactive),
        // Memory search recalls for the run's person on every route.
        recall_user_id: run_ctx.user_id.clone(),
        task_prompt: Some(review_task_prompt(
            Some(&request_text),
            Some(&task_description),
        )),
        session_messages: Some(session.clone()),
        on_usage: run_ctx.on_usage.clone(),
        identity_key: Some(run_ctx.identity_key.clone()),
        strategy: strategy.clone(),
        agent_state: Some(agent_state.clone()),
        touched_files: Some(run_ctx.self_verification.borrow().get_state().touched_files),
        project_path_override: None,
        working_directory_override: None,
        workspace_lease: run_ctx.workspace_lease.clone(),
        signal: Some(run_scope.signal()),
        parent_run: Some(Rc::clone(&run_scope)),
        goal_context: run_ctx.goal_context.clone(),
    };
    let assignment = assignment.ok_or_else(|| cannot_read("providerName"))?;
    let executor = Rc::clone(&deps);
    let tool_results = start(execute_and_track_tools(ExecuteAndTrackToolsParams {
        chat_id: chat_id.clone(),
        response_text: response_text.clone(),
        tool_calls: tool_calls.clone(),
        split: Some(split.clone()),
        session: session.clone(),
        execute_tool_calls: Box::new(move |chat, calls| {
            executor.execute_tool_calls(chat, calls, options)
        }),
        track: tracking(
            Rc::clone(&deps),
            Rc::clone(&run_ctx),
            agent_state.phase,
            assignment.provider_name.clone(),
            assignment.model_id.clone(),
        ),
    }))
    .await?;

    // Gate text raised by this turn rides after the results, in the same user message.
    let mut turn_notes: Vec<JsString> = Vec::new();
    turn_notes.extend(mark_tool_turn(
        &run_ctx,
        &tool_calls,
        &tool_results,
        clean_verdicts_before,
        agent_state.iteration,
    )?);

    // A turn whose every call was refused did nothing to review.
    if let (Some(manager), Some(estimator), Some(_)) = (
        deps.consensus_manager(),
        deps.confidence_estimator(),
        deps.provider_router(),
    ) && !tool_calls.is_empty()
    {
        // The strategy is read only at its reviewer: without one the calls are still
        // classified, and the review fails there.
        let no_strategy = strategy.is_none();
        let strategy = strategy.unwrap_or_else(|| stand_in_strategy(&assignment));
        let accounting: Rc<dyn AccountingDeps> = deps.clone();
        let providers = deps.provider_manager();
        let resolver = Rc::clone(&deps);
        let tracer = Rc::clone(&deps);
        let recorder = Rc::clone(&deps);
        // What a record threw ends the review there: nothing more is recorded and no
        // verdict is acted on.
        let thrown: Rc<RefCell<Option<AppError>>> = Rc::default();
        let trace_thrown = Rc::clone(&thrown);
        let outcome_thrown = Rc::clone(&thrown);
        let capabilities = run_ctx.last_provider_capabilities.borrow().clone();
        let verdict = start(run_consensus_if_available(ConsensusContext {
            consensus_manager: Some(manager),
            consensus_mode: deps.consensus_mode(),
            confidence_estimator: Some(estimator),
            available_provider_count: Box::new(
                move || Ok(providers.list_available()?.len() as f64),
            ),
            task_classifier: Rc::new(Classifier(deps.task_classifier())),
            prompt: request_text.clone(),
            response_text: response_text.clone(),
            tool_calls: tool_calls.clone(),
            current_assignment: assignment,
            current_provider_capabilities: capabilities,
            agent_state: agent_state.clone(),
            execution_strategy: strategy,
            identity_key: run_ctx.identity_key.clone(),
            chat_id: chat_id.clone(),
            log_label: Some("agent-core".to_owned()),
            on_usage: Some(consensus_usage_sink(accounting, run_ctx.on_usage.clone())),
            resolve_consensus_review_assignment: Box::new(move |reviewer, current, key| {
                if no_strategy {
                    return Err(cannot_read("reviewer"));
                }
                resolve_consensus_review_assignment(
                    &resolver.get_supervisor_routing_context(),
                    reviewer,
                    current,
                    key,
                )
            }),
            record_execution_trace: Rc::new(move |call| {
                let written = record_execution_trace(
                    tracer.as_ref(),
                    &RecordExecutionTraceParams {
                        chat_id: call.chat_id.map(str::to_owned),
                        identity_key: call.identity_key.to_owned(),
                        assignment: call.assignment.clone(),
                        phase: call.phase,
                        source: Some(call.source),
                        task: call.task,
                        reason: Some(call.reason.to_owned()),
                        task_run_id: None,
                    },
                );
                if let Err(error) = written {
                    trace_thrown.borrow_mut().get_or_insert(error);
                }
            }),
            record_phase_outcome: Rc::new(move |call| {
                if outcome_thrown.borrow().is_some() {
                    return;
                }
                let written = record_phase_outcome(
                    recorder.as_ref(),
                    &RecordPhaseOutcomeParams {
                        chat_id: call.chat_id.map(str::to_owned),
                        identity_key: call.identity_key.to_owned(),
                        assignment: call.assignment.clone(),
                        phase: call.phase,
                        status: call.status,
                        task: call.task,
                        source: Some(call.source),
                        reason: Some(call.reason),
                        telemetry: None,
                        task_run_id: None,
                        awaits_owner: None,
                    },
                );
                if let Err(error) = written {
                    outcome_thrown.borrow_mut().get_or_insert(error);
                }
            }),
        }))
        .await;
        // The `.catch` on the review is one turn more than its value.
        sb_rt::yield_now().await;
        let failed = thrown.borrow_mut().take();
        if let Some(error) = &failed {
            let mut meta = Meta::new();
            meta.insert("error", Value::from(error.message.as_str()));
            let _ = get_logger_safe().warn("Consensus verification failed", Some(meta));
        }
        // The tools already ran, so the objection is put in front of the next iteration.
        if let Some(verdict) = verdict.filter(|v| !v.agreed && failed.is_none()) {
            let mut note = JsString::from(
                "[CONSENSUS REVIEWER OBJECTION] A second model reviewed the last critical step and disagreed: ",
            );
            let reasoning = verdict
                .reasoning
                .unwrap_or_else(|| "no reasoning returned".into());
            note.push(&reasoning.slice(0, Some(600)));
            note.push_str("\nAddress this objection explicitly before proceeding: re-verify the result, and correct course if the objection holds.");
            turn_notes.push(note);
        }
    }

    // A turn in which nothing ran took no step.
    let step_state = if tool_calls.is_empty() {
        agent_state.clone()
    } else {
        record_step_results_and_check_reflection(
            &agent_state,
            &tool_calls,
            &tool_results,
            REFLECT_INTERVAL,
        )
        .map_err(|e| AppError::new(e.to_string()))?
        .agent_state
    };

    // A monitor emit never fails the tool turn.
    if is_plain_loop(&run_ctx)
        && let Some(scope) = run_ctx.conversation_scope.clone().filter(|s| !s.is_empty())
    {
        let batch_index = run_ctx.plain_loop_step_index.get();
        run_ctx.plain_loop_step_index.set(batch_index + 1.0);
        let _ = deps.emit_plain_loop_step(PlainLoopStep {
            conversation_scope: scope,
            monitor_scope: run_ctx.worker_monitor_scope.clone(),
            batch_index,
            tool_label: summarize_plain_loop_batch(&tool_calls),
            // A batch in which every call failed did not succeed.
            prior_batch_failed: !tool_results.is_empty()
                && tool_results.iter().all(|r| r.is_error == Some(true)),
        });
    }

    let state_context = run_ctx.task_planner.borrow().get_state_injection();
    let health = run_ctx
        .iteration_health
        .build_health_summary()
        .map(|h| JsString::from(h.as_str()));
    // Every call the model made is answered, in its order.
    let mut ran = tool_results.iter();
    let answers: Vec<_> = split
        .as_made
        .iter()
        .filter_map(|call| split.refusal(&call.id).or_else(|| ran.next()).cloned())
        .collect();
    let blocks = build_tool_result_content_blocks(
        Some(&state_context),
        &step_state,
        &answers,
        health.as_ref(),
        &turn_notes,
    );
    session
        .borrow_mut()
        .messages
        .push(tool_turn_message(&blocks, &state_context));

    let memory = start(refresh_after_tools(
        Rc::clone(&deps),
        Rc::clone(&run_ctx),
        task_description.clone(),
        step_state,
    ))
    .await;
    if let Some(recalled) = memory.recalled.filter(|r| !r.is_empty()) {
        run_ctx
            .recall_ledger
            .borrow_mut()
            .add(&mut session.borrow_mut().messages, &recalled)
            .map_err(crate::error::js_error)?;
    }

    let trace = trace_rows(&tool_calls, &tool_results);
    // It names what the batch did; an error in it never fails the turn.
    let progress_signal = if tool_calls.is_empty() {
        None
    } else {
        let prompt = if task_description.is_empty() {
            &request_text
        } else {
            &task_description
        };
        deps.build_tool_batch_progress_signal(
            prompt,
            &run_ctx.progress_title,
            &tool_calls,
            run_ctx.progress_language,
        )
        .ok()
    };

    Ok(ToolTurnResult {
        trace,
        advanced_state: Some(memory.agent_state),
        progress_signal,
    })
}
