//! The durable record of a run's end and the result projection.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agent_core::runner::agent_runner::TerminalStatus;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::engine::instinct_scope::instinct_scope_key;
use sb_log::{Meta, get_logger_safe};
use sb_providers::agents::providers::selection::model_verdicts::note_run_result;
use sb_rt::{start, yield_now};
use sb_values::agents::autonomy::terminal_key::TerminalKey;
use sb_values::agents::autonomy::terminal_outcome::{RunStatus, terminal_key_of};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournalSnapshot;
use sb_verify::agents::providers::selection::run_evidence::{TraceCall, run_evidence};

use super::accounting::{RecordMetricEndResult, record_metric_end};
use super::engine_deps::EngineRunContext;
use super::port::{EnginePort, PortDeps, TrajectoryCredit};
use super::synthesis::build_result_projection;
use crate::agent_core::runner::agent_runner::RunnerMode;
use crate::agent_core::runner::orchestrator_port::{
    AgentRunResultProjection, PersistTerminalParams, ResultProjectionParams, SynthesizedFinal,
    Terminal, TerminalPort,
};

fn warn(message: &str, meta: Meta) -> Result<(), AppError> {
    get_logger_safe()
        .warn(message, Some(meta))
        .map_err(|e| AppError::new(e.message))
}

/// `String(error)`.
fn string_of(error: &AppError) -> String {
    if error.message.is_empty() {
        error.name.clone()
    } else {
        format!("{}: {}", error.name, error.message)
    }
}

/// The snapshot as the session holds it.
fn snapshot_value(snapshot: &ExecutionJournalSnapshot) -> Value {
    let text = |t: &Option<JsString>| t.clone().map_or(Value::Undefined, Value::String);
    let mut object = Object::new();
    object.insert("branchSummary", text(&snapshot.branch_summary));
    object.insert("verifierSummary", text(&snapshot.verifier_summary));
    object.insert(
        "learnedInsights",
        Value::Array(
            snapshot
                .learned_insights
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    Value::Object(object)
}

async fn persist(
    deps: Rc<dyn PortDeps>,
    run_ctx: Rc<EngineRunContext>,
    params: PersistTerminalParams,
    rolled_checkpoint_id: Option<String>,
) -> Result<(), AppError> {
    let c = &run_ctx;
    let state = &params.state;
    let reason = params.terminal_reason.as_deref();
    // A benign cancel is not a completion.
    let cancelled = params.cancel_reason.as_ref().is_some_and(|r| r.is_benign());
    let failed_verdict = matches!(
        params.terminal_status,
        TerminalStatus::Failed | TerminalStatus::Blocked
    );
    let terminated_by_iteration_budget =
        matches!(reason, Some("max-iterations" | "epoch-budget-exhausted"));
    // "completed" also covers runs an arbiter cut short: the reason decides.
    let status = match params.terminal_status {
        TerminalStatus::Completed => RunStatus::Completed,
        TerminalStatus::Failed => RunStatus::Failed,
        TerminalStatus::Blocked => RunStatus::Blocked,
    };
    let ended_done = terminal_key_of(reason, Some(status), None) == TerminalKey::Done;
    // One value feeds the metric, the trajectory and the instinct credit.
    let run_succeeded = !cancelled && !failed_verdict && ended_done;

    // A rolled-over run that finished has nothing left to replay.
    if run_succeeded && let Some(id) = rolled_checkpoint_id {
        match deps.clear_run_checkpoint(id) {
            Some(cleared) => {
                if let Err(error) = start(cleared).await {
                    let mut meta = Meta::new();
                    meta.insert("chatId", Value::from(c.chat_id.as_str()));
                    meta.insert("error", Value::from(string_of(&error).as_str()));
                    warn("Checkpoint of a finished run could not be cleared", meta)?;
                }
                yield_now().await;
            }
            // `await undefined`.
            None => yield_now().await,
        }
    }
    record_metric_end(
        deps.as_ref(),
        c.metric_id.as_deref(),
        RecordMetricEndResult {
            agent_phase: if run_succeeded {
                AgentPhase::Complete
            } else {
                AgentPhase::Failed
            },
            iterations: state.iteration,
            tool_call_count: state.step_results.len() as f64,
            hit_max_iterations: Some(terminated_by_iteration_budget),
            terminated_by_iteration_budget: Some(terminated_by_iteration_budget),
        },
    )?;
    // The next turn's prologue reads this snapshot back.
    let sessions = deps.session_manager();
    sessions
        .persist_execution_memory(&c.identity_key, &c.execution_journal.borrow())
        .map_err(|e| AppError::new(e.to_string()))?;
    let snapshot = snapshot_value(&c.execution_journal.borrow().snapshot());
    c.session.borrow_mut().last_journal_snapshot = Some(snapshot);
    let transcript = sessions.get_visible_transcript(&c.session);
    sessions
        .persist_session_to_memory(
            &c.chat_id,
            &transcript,
            true,
            None,
            Some(c.memory_owner_id.clone()),
        )
        .map_err(|e| AppError::new(e.to_string()))?
        .await
        .map_err(|e| AppError::new(e.to_string()))?;
    // A benign cancel never reached an outcome of its own, so it is not recorded. A learning
    // write that throws does not skip the teardown.
    if !cancelled
        && let Err(error) = deps.record_in_run_trajectory_credit(TrajectoryCredit {
            chat_id: c.chat_id.clone(),
            session_id: c.chat_id.clone(),
            task_description: state.task_description.clone(),
            success: run_succeeded,
            step_results: state.step_results.clone(),
        })
    {
        let mut meta = Meta::new();
        meta.insert("chatId", Value::from(c.chat_id.as_str()));
        meta.insert("error", Value::from(error.to_string().as_str()));
        warn("In-run trajectory record failed", meta)?;
    }
    if c.goals_decomposed.get() {
        deps.settle_goal_tree(
            c.conversation_scope.as_deref().unwrap_or(&c.chat_id),
            if cancelled {
                TerminalStatus::Failed
            } else {
                params.terminal_status
            },
        )?;
    }
    // A background run's answer is staged while the run's instinct set is still here.
    deps.settle_run_response(&c.chat_id, c.tool_exec_mode)?;
    // This run's set, not the chat's: siblings are still attributed to theirs.
    let task_run_id = || {
        deps.get_task_execution_context()
            .and_then(|t| t.task_run_id)
    };
    let key = instinct_scope_key(&c.chat_id, task_run_id().as_deref());
    deps.current_session_instinct_ids()
        .borrow_mut()
        .remove(&key);
    deps.clear_run_instinct_credits(&c.chat_id, Some(run_succeeded), task_run_id().as_deref())
}

impl TerminalPort for EnginePort {
    fn synthesize_final(
        &self,
        _state: &sb_contracts::agents::agent_state::AgentState,
        _mode: RunnerMode,
        terminal: Terminal,
    ) -> Result<SynthesizedFinal, AppError> {
        self.read_final(terminal.reason.as_deref(), terminal.status)
    }

    fn persist_terminal(
        &self,
        params: PersistTerminalParams,
    ) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        let ctx = self.ctx();
        let deps = self.deps.clone();
        let rolled = self.rolled_checkpoint_id.borrow().clone();
        Box::pin(async move {
            let c = ctx?;
            let cancelled = params.cancel_reason.as_ref().is_some_and(|r| r.is_benign());
            let failed = matches!(
                params.terminal_status,
                TerminalStatus::Failed | TerminalStatus::Blocked
            );
            let outcome = persist(Rc::clone(&deps), Rc::clone(&c), params, rolled).await;
            // A run that is over has no current build state.
            c.self_verification.borrow().dispose();
            // The joined worker card settles; the parent's episode stays open.
            if c.joins_parent_episode
                && let Some(scope) = c.conversation_scope.clone().filter(|s| !s.is_empty())
                && let Some(monitor) = deps.monitor_lifecycle()
            {
                monitor.join_episode_end(
                    scope,
                    Some(cancelled || failed),
                    c.worker_monitor_scope.clone(),
                )?;
            }
            outcome
        })
    }

    fn build_result_projection(
        &self,
        params: ResultProjectionParams,
    ) -> Result<AgentRunResultProjection, AppError> {
        let c = self.ctx()?;
        let projection = build_result_projection(self.deps.as_ref(), &params, &c)?;
        if let Some(run) = self
            .deps
            .get_task_execution_context()
            .and_then(|t| t.task_run_id)
            .filter(|run| !run.is_empty())
        {
            let trace: Vec<TraceCall> = projection
                .tool_trace
                .iter()
                .map(|t| TraceCall {
                    success: t.success,
                    tool_name: t.tool_name.clone(),
                })
                .collect();
            let touched: Vec<JsString> = projection
                .touched_files
                .iter()
                .map(|f| f.as_str().into())
                .collect();
            let evidence = run_evidence(&params.r#final.text, &trace, &touched)
                .map_err(crate::error::js_error)?;
            note_run_result(&run, evidence);
        }
        Ok(projection)
    }
}
