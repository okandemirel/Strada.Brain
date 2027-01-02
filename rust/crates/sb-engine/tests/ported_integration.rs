//! `agent-core/runner/v2-agent-runner.integration.test.ts`: the cases the runner decides, over a
//! scripted port. What the real port did in the original (handlers, tools, metrics, the
//! transcript) is not asserted here; `deliverFinal` is not ported (W7-17).

#![allow(clippy::unwrap_used)]

mod ported_integration_support;

use std::rc::Rc;

use ported_integration_support::*;
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::EmittableEvent;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_engine::agent_core::runner::agent_runner::{RunnerMode, TerminalStatus};
use sb_js::json::Value;
use sb_kernel::agent_core::engine::phase_write_access::phase_write_refusal;
use sb_rt::CancelReason;

use AgentPhase::{Executing, Planning, Reflecting, Replanning};
use RunnerMode::{Background, Interactive, Worker};
use TerminalStatus::{Blocked, Completed, Failed};

const WRITE: &str = "file_write";
const READ: &str = "file_read";

fn boom()
-> Result<sb_contracts::agents::providers::provider_core_interface::ProviderResponse, AppError> {
    Err(AppError::new("boom"))
}

fn phases(world: &World) -> Vec<AgentPhase> {
    world.seen.borrow().sent.iter().map(|s| s.phase).collect()
}

/// The ids of the calls each tool turn ran.
fn ran(world: &World) -> Vec<Vec<String>> {
    let seen = world.seen.borrow();
    let ids = seen.tool_turns.iter().map(|t| {
        t.calls
            .iter()
            .map(|c| c.id.as_str().unwrap().to_string_lossy())
            .collect()
    });
    ids.collect()
}

fn started(world: &World) -> Vec<String> {
    let seen = world.seen.borrow();
    let ids = seen.events.iter().filter_map(|e| match e {
        EmittableEvent::ToolStarted { tool_call_id, .. } => {
            Some(tool_call_id.as_str().unwrap().to_string_lossy())
        }
        _ => None,
    });
    ids.collect()
}

fn finished(world: &World) -> Vec<String> {
    let seen = world.seen.borrow();
    let ids = seen.events.iter().filter_map(|e| match e {
        EmittableEvent::ToolFinished { tool_call_id, .. } => {
            Some(tool_call_id.as_str().unwrap().to_string_lossy())
        }
        _ => None,
    });
    ids.collect()
}

fn ending_reasons(world: &World) -> Vec<String> {
    let seen = world.seen.borrow();
    let reasons = seen.events.iter().filter_map(|e| match e {
        EmittableEvent::RunEnding { reason } => Some(reason.clone()),
        _ => None,
    });
    reasons.collect()
}

/// The one persisted terminal: status, reason and cancel reason.
fn persisted(world: &World) -> (TerminalStatus, Option<String>, Option<CancelReason>) {
    let seen = world.seen.borrow();
    assert_eq!(seen.persisted.len(), 1);
    let p = &seen.persisted[0];
    (
        p.terminal_status,
        p.terminal_reason.clone(),
        p.cancel_reason.clone(),
    )
}

/// The refused call's id and text, the phase the turn ran in and the calls it ran.
fn assert_refused(world: &World, turn: usize, id: &str, phase: AgentPhase) {
    let seen = world.seen.borrow();
    let turn = &seen.tool_turns[turn];
    assert_eq!(turn.state.phase, phase);
    let refusal = turn
        .split
        .refusal(&id.into())
        .expect("the write was not refused");
    assert_eq!(
        refusal.content.to_string_lossy(),
        phase_write_refusal(phase)
    );
    assert!(turn.calls.iter().all(|c| c.id != Value::from(id)));
}

#[test]
fn a_clean_single_step_run() {
    let script = answers(vec![reply("here is the plan"), reply("all done")]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(result.status, Completed);
    assert!(!result.final_text.units().is_empty());
    assert!(result.terminal_state.is_some());
    assert!(!world.seen.borrow().sent.is_empty());
    assert!(!result.catalog_version.is_empty());
}

#[test]
fn b_multi_step_with_a_tool() {
    let script = answers(vec![
        reply("plan"),
        tools("", &[("tc-1", WRITE)]),
        reply("reflected, done"),
    ]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(result.status, Completed);
    assert_eq!(ran(&world), [["tc-1"]]);
    assert!(result.tool_trace.iter().any(|t| t.tool_name == WRITE));
    assert!(result.terminal_state.unwrap().iteration > 0.0);
    let moved = world
        .seen
        .borrow()
        .events
        .iter()
        .any(|e| matches!(e, EmittableEvent::PhaseChanged { .. }));
    assert!(moved);
}

#[test]
fn b2_a_planning_call_is_executed() {
    let script = answers(vec![
        tools("before planning I need to look", &[("tc-plan-read", READ)]),
        reply("all done"),
    ]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(ran(&world), [["tc-plan-read"]]);
    assert!(result.tool_trace.iter().any(|t| t.tool_name == READ));
}

#[test]
fn b3_one_tool_list_in_every_phase() {
    let script = answers(vec![
        reply("Plan: write a.cs, b.cs and c.cs"),
        tools("", &[("tc-1", WRITE), ("tc-2", WRITE), ("tc-3", WRITE)]),
        tools("wrong approach **REPLAN**", &[("tc-reflect-write", WRITE)]),
        reply("New plan: rewrite a.cs"),
        reply("all done"),
    ]);
    let (_, world) = Case::new(Worker, script).run();

    assert_eq!(
        phases(&world)[..5],
        [Planning, Executing, Reflecting, Replanning, Executing]
    );
    let seen = world.seen.borrow();
    assert!(seen.sent[0].tools.iter().any(|t| t == WRITE));
    for sent in &seen.sent {
        assert_eq!(sent.tools, seen.sent[0].tools);
    }
    drop(seen);
    // The reflecting turn's write did not run.
    assert_eq!(ran(&world), [["tc-1", "tc-2", "tc-3"]]);
}

#[test]
fn b4_a_planning_write_is_refused() {
    let script = answers(vec![
        tools(
            "Plan: read a.cs, write it",
            &[("tc-plan-write", WRITE), ("tc-plan-read", READ)],
        ),
        reply("all done"),
    ]);
    let (_, world) = Case::new(Worker, script).run();

    assert_eq!(ran(&world), [["tc-plan-read"]]);
    assert_eq!(phases(&world)[0], Planning);
    assert_refused(&world, 0, "tc-plan-write", Planning);
}

#[test]
fn b5_a_refused_write_leaves_nothing_behind() {
    let script = answers(vec![
        tools(
            "Plan",
            &[("tc-p1", WRITE), ("tc-p2", WRITE), ("tc-p3", WRITE)],
        ),
        tools("", &[("tc-1", WRITE)]),
        reply("Wrote notes/a.txt."),
    ]);
    let (result, world) = Case::new(Worker, script).run();

    for (turn, id) in [(0, "tc-p1"), (0, "tc-p2"), (0, "tc-p3")] {
        assert_refused(&world, turn, id, Planning);
    }
    assert_eq!(ran(&world), [vec![], vec!["tc-1".to_owned()]]);
    assert_eq!(phases(&world), [Planning, Executing, Executing]);
    assert_eq!(result.status, Completed);
    let steps = result.terminal_state.unwrap().step_results;
    assert_eq!(
        steps.iter().map(|s| &s.tool_name).collect::<Vec<_>>(),
        [WRITE]
    );
    let trace: Vec<_> = result
        .tool_trace
        .iter()
        .map(|t| {
            let id = t.tool_call_id.as_ref().and_then(Value::as_str).unwrap();
            (id.to_string_lossy(), t.success)
        })
        .collect();
    assert_eq!(trace, [("tc-1".to_owned(), true)]);
    assert_eq!(finished(&world), started(&world));
    assert_eq!(started(&world), ["tc-1"]);
}

#[test]
fn b6_a_replanning_write_is_refused() {
    let script = answers(vec![
        reply("Plan"),
        tools("", &[("tc-1", WRITE), ("tc-2", WRITE), ("tc-3", WRITE)]),
        reply("The approach is wrong. **REPLAN**"),
        tools(
            "New plan",
            &[("tc-replan-write", WRITE), ("tc-replan-read", READ)],
        ),
        reply("all done"),
    ]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(
        phases(&world)[..5],
        [Planning, Executing, Reflecting, Replanning, Executing]
    );
    assert_eq!(
        ran(&world),
        [vec!["tc-1", "tc-2", "tc-3"], vec!["tc-replan-read"]]
    );
    assert_refused(&world, 1, "tc-replan-write", Replanning);
    let ids: Vec<_> = result
        .tool_trace
        .iter()
        .map(|t| t.tool_call_id.clone().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["tc-1", "tc-2", "tc-3", "tc-replan-read"].map(Value::from)
    );
    let steps = result.terminal_state.unwrap().step_results;
    assert_eq!(
        steps.iter().map(|s| &s.tool_name).collect::<Vec<_>>(),
        [WRITE, WRITE, WRITE, READ]
    );
    assert_eq!(started(&world), ["tc-1", "tc-2", "tc-3", "tc-replan-read"]);
}

#[test]
fn b7_planning_calls_are_recorded_as_planning() {
    let script = answers(vec![
        tools("Plan", &[("tc-read-a", READ), ("tc-read-b", READ)]),
        reply("all done"),
    ]);
    let mut case = Case::new(Worker, script);
    case.failing_tools = true;
    let (result, world) = case.run();

    assert_eq!(ran(&world), [["tc-read-a", "tc-read-b"]]);
    assert_eq!(world.seen.borrow().tool_turns[0].state.phase, Planning);
    let steps = result.terminal_state.unwrap().step_results;
    let rows: Vec<_> = steps
        .iter()
        .map(|s| (s.tool_name.as_str(), s.success))
        .collect();
    assert_eq!(rows, [(READ, false), (READ, false)]);
    assert_eq!(phases(&world)[1], Executing);
}

#[test]
fn c_interactive_returns_the_visible_answer() {
    let script = answers(vec![reply("plan"), reply("final visible answer")]);
    let (result, _) = Case::new(Interactive, script).run();

    assert_eq!(result.status, Completed);
    assert!(
        result
            .final_text
            .to_string_lossy()
            .contains("final visible answer")
    );
}

#[test]
fn d_a_provider_failure_is_retried() {
    let script = script(vec![
        Ok(reply("plan")),
        boom(),
        Ok(reply("recovered, done")),
    ]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(result.status, Completed);
    assert_eq!(world.seen.borrow().sent.len(), 3);
    assert_eq!(world.seen.borrow().classified, ["mock"]);
}

#[test]
fn d2_persistent_failure_aborts() {
    let script = script(vec![
        Ok(reply("the plan")),
        Err(AppError::new("API error 401: Insufficient balance")),
    ]);
    let mut case = Case::new(Background, script);
    case.task_config.background_epoch_max_iterations = 8.0;
    case.task_config.background_max_epochs = 2.0;
    let (result, world) = case.run();

    assert!(matches!(result.status, Failed | Blocked));
    assert!(world.seen.borrow().sent.len() < 10);
}

#[test]
fn d3_a_stalled_call_backs_off_and_recovers() {
    // The stalled call and its fallback come back empty (`silentStream` is not ported).
    let script = answers(vec![reply("the plan"), reply(""), reply("recovered, done")]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(result.status, Completed);
    assert_eq!(world.seen.borrow().sent.len(), 3);
    let backoffs: Vec<String> = world
        .seen
        .borrow()
        .events
        .iter()
        .filter_map(|e| match e {
            EmittableEvent::Backoff { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(backoffs, ["Previous step failed; retrying with backoff."]);
}

#[test]
fn input_tokens_reach_the_next_compaction_check() {
    let script = answers(vec![reply("first"), reply("second")]);
    let (_, world) = Case::new(Worker, script).run();

    let seen = world.seen.borrow();
    assert!(seen.compactions.len() >= 2);
    assert_eq!(seen.compactions[0].0, None);
    assert_eq!(seen.compactions[1].0, Some(5.0));
    assert!(seen.compactions.iter().all(|c| c.1 > 0.0));
}

fn working() -> sb_contracts::agents::providers::provider_core_interface::ProviderResponse {
    tools("working", &[("tc-1", WRITE)])
}

#[test]
fn gap3_the_epoch_boundary_reaches_the_port() {
    let (result, world) = Case::new(Background, answers(vec![working()]))
        .epochs(2.0)
        .run();

    assert!(matches!(result.status, Completed | Blocked));
    assert!(ending_reasons(&world).contains(&"epoch-budget-exhausted".to_owned()));
    // Continued once, then stopped: the port's side effects hang on these.
    assert_eq!(world.seen.borrow().rollovers, [(true, 0.0), (false, 1.0)]);
}

fn rolled(max_epochs: f64, script: Script) -> Rc<World> {
    let mut case = Case::new(Background, script).epochs(max_epochs);
    case.request.task_run_id = Some("task-run-9".into());
    case.run().1
}

#[test]
fn a_finished_run_reports_completion_for_its_rolling_checkpoint() {
    let script = answers(vec![reply("plan"), working(), reply("all done")]);
    let world = rolled(5.0, script);

    let seen = world.seen.borrow();
    assert!(!seen.checkpoints.is_empty());
    assert!(seen.checkpoints.iter().all(|c| c.task_id == "task-run-9"));
    drop(seen);
    // What the port drops the checkpoint on.
    let (status, reason, _) = persisted(&world);
    assert_eq!(status, Completed);
    assert_eq!(reason, None);
}

#[test]
fn a_run_out_of_epochs_reports_it_for_its_rolling_checkpoint() {
    let world = rolled(2.0, answers(vec![reply("plan"), working()]));

    assert!(!world.seen.borrow().checkpoints.is_empty());
    // What the port keeps the checkpoint on.
    let (status, reason, _) = persisted(&world);
    assert_eq!(status, Blocked);
    assert_eq!(reason.as_deref(), Some("epoch-budget-exhausted"));
}

#[test]
fn the_rolling_checkpoint_records_the_owners_channel() {
    let mut case = Case::new(Background, answers(vec![working()])).epochs(2.0);
    case.request.chat_id = "conn-5b1d".into();
    case.request.user_id = Some("profile-7".into());
    case.request.conversation_id = Some("profile-7".into());
    let (_, world) = case.run();

    let seen = world.seen.borrow();
    let saved = &seen.checkpoints[0];
    assert_eq!(saved.chat_id, "conn-5b1d");
    assert_eq!(saved.user_id.as_deref(), Some("profile-7"));
    assert_eq!(saved.channel_type.as_deref(), Some("web"));
    assert_eq!(saved.conversation_id.as_deref(), Some("profile-7"));
}

#[test]
fn e_the_reflecting_boundary_drives_termination() {
    let script = answers(vec![
        reply("the plan"),
        tools(
            "doing the work",
            &[("tc-1", READ), ("tc-2", READ), ("tc-3", WRITE)],
        ),
        reply("All requirements met. **DONE**"),
        reply("finished"),
    ]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(result.status, Completed);
    assert!(world.seen.borrow().sent.len() >= 3);
    assert_eq!(phases(&world)[2], Reflecting);
    assert_eq!(ran(&world), [["tc-1", "tc-2", "tc-3"]]);
}

#[test]
fn metric_an_exhausted_epoch_budget_is_persisted_as_such() {
    let (result, world) = Case::new(Background, answers(vec![working()]))
        .epochs(2.0)
        .run();

    assert_eq!(result.reason.as_deref(), Some("epoch-budget-exhausted"));
    assert_eq!(result.status, Blocked);
    let (status, reason, _) = persisted(&world);
    assert_eq!(status, Blocked);
    assert_eq!(reason.as_deref(), Some("epoch-budget-exhausted"));
}

fn runaway(
    mode: RunnerMode,
) -> (
    sb_engine::agent_core::runner::agent_runner::AgentRunResult,
    Rc<World>,
) {
    Case::new(mode, answers(vec![reply("the plan"), truncated()])).run()
}

#[test]
fn metric_a_blocked_runaway_is_persisted_blocked() {
    let (result, world) = runaway(Worker);

    assert_eq!(result.status, Blocked);
    let (status, reason, _) = persisted(&world);
    assert_eq!(status, Blocked);
    assert_eq!(reason.as_deref(), Some("max-tokens-runaway"));
}

#[test]
fn metric_an_interactive_runaway_keeps_its_reason() {
    let (result, world) = runaway(Interactive);

    assert_eq!(result.reason.as_deref(), Some("max-tokens-runaway"));
    assert_eq!(result.status, Completed);
    let (status, reason, _) = persisted(&world);
    assert_eq!(status, Completed);
    assert_eq!(reason.as_deref(), Some("max-tokens-runaway"));
}

#[test]
fn metric_a_clean_run_is_persisted_completed() {
    let script = answers(vec![reply("the plan"), reply("all done")]);
    let (result, world) = Case::new(Interactive, script).run();

    assert_eq!(result.status, Completed);
    let (status, reason, cancel) = persisted(&world);
    assert_eq!((status, cancel), (Completed, None));
    assert_eq!(reason, None);
}

#[test]
fn e_three_truncated_turns_abort() {
    let (result, world) = runaway(Worker);

    assert_eq!(result.status, Blocked);
    assert_eq!(result.reason.as_deref(), Some("max-tokens-runaway"));
    assert_eq!(world.seen.borrow().sent.len(), 4);
}

#[test]
fn gap4_a_verdict_stop_hands_its_reason_to_the_final_text() {
    let (result, world) = runaway(Worker);

    assert_eq!(result.status, Blocked);
    assert_eq!(result.reason.as_deref(), Some("max-tokens-runaway"));
    let seen = world.seen.borrow();
    assert_eq!(seen.terminals.len(), 1);
    assert_eq!(seen.terminals[0].status, Blocked);
    assert_eq!(
        seen.terminals[0].reason.as_deref(),
        Some("max-tokens-runaway")
    );
    // The port's text is returned as it is.
    assert_eq!(result.final_text, "synthesized");
    assert_eq!(result.final_summary, "synthesized");
}

#[test]
fn gap4_a_clean_end_turn_returns_the_answer() {
    let script = answers(vec![reply("plan"), reply("the real worker answer")]);
    let (result, world) = Case::new(Worker, script).run();

    assert_eq!(result.status, Completed);
    assert_eq!(result.final_text, "the real worker answer");
    assert_eq!(world.seen.borrow().terminals[0].reason, None);
}

struct Lease;

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "ws-1".into()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::GitWorktree
    }
    fn source_root(&self) -> String {
        "/tmp/test-project".into()
    }
    fn lease_root(&self) -> String {
        "/tmp".into()
    }
    fn path(&self) -> String {
        "/tmp/worktree-ws-1".into()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Err(AppError::new("the runner does not commit"))
    }
    async fn release(&self) -> Result<(), AppError> {
        panic!("the runner released the caller's lease")
    }
}

#[test]
fn f_the_workspace_lease_reaches_the_prologue() {
    let script = answers(vec![
        reply("plan"),
        tools("editing", &[("tc-1", WRITE)]),
        reply("done"),
    ]);
    let mut case = Case::new(Worker, script);
    case.request.workspace_lease = Some(Rc::new(Lease));
    let (result, world) = case.run();

    assert_eq!(result.status, Completed);
    assert_eq!(ran(&world), [["tc-1"]]);
    let seen = world.seen.borrow();
    let lease = seen.setups[0].workspace_lease.as_ref().unwrap();
    assert_eq!(lease.path(), "/tmp/worktree-ws-1");
}

#[test]
fn cancel_a_mid_run_cancel_is_benign() {
    let mut case = Case::new(Worker, answers(vec![reply("unset")]));
    let abort = case.abort.clone();
    case.script = Rc::new(move |k| {
        if k == 0 {
            return Ok(reply("the plan"));
        }
        abort.abort(sb_rt::AbortReason::Aborted);
        Err(AppError::new("This operation was aborted"))
    });
    let (result, world) = case.run();

    assert_eq!(world.seen.borrow().sent.len(), 2);
    assert_eq!(result.cancel_reason, Some(CancelReason::UserCancel));
    assert_eq!(result.reason.as_deref(), Some("user-cancel"));
    assert!(world.seen.borrow().classified.is_empty());
    let (status, reason, cancel) = persisted(&world);
    assert_eq!(cancel, Some(CancelReason::UserCancel));
    assert_eq!(reason.as_deref(), Some("user-cancel"));
    assert_ne!(status, Failed);
    assert_ne!(result.status, Failed);
}

#[test]
fn health_a_recovering_background_run_is_not_blocked() {
    let script = script(vec![
        boom(),
        boom(),
        Ok(reply("the plan")),
        boom(),
        Ok(tools("", &[("tc-1", READ)])),
        Ok(reply("all done")),
    ]);
    let (result, world) = Case::new(Background, script).run();

    assert_eq!(world.tracker.get_total_failures(), 3.0);
    assert_ne!(result.status, Blocked);
    assert!(!result.reason.unwrap_or_default().starts_with("blocked"));
    assert!(world.seen.borrow().sent.len() >= 6);
}

#[test]
fn g2_a_blocked_end_turn_blocks_the_run() {
    let script = answers(vec![
        reply("plan"),
        tools("", &[("b1", READ)]),
        reply("done"),
    ]);
    let mut case = Case::new(Worker, script);
    case.end_turn_blocked = true;
    let (result, _) = case.run();

    assert_eq!(result.status, Blocked);
    assert_eq!(result.reason.as_deref(), Some("blocked"));
}

#[test]
fn gap1_the_whole_run_is_inside_the_task_context() {
    let mut case = Case::new(Worker, answers(vec![reply("done")]));
    case.request.user_id = Some("user-42".into());
    case.request.task_run_id = Some("run-7".into());
    let (_, world) = case.run();

    let seen = world.seen.borrow();
    assert_eq!(seen.contexts.len(), 1);
    let input = &seen.contexts[0];
    assert_eq!(input.chat_id, "chat-1");
    assert_eq!(input.user_id.as_deref(), Some("user-42"));
    assert_eq!(input.task_run_id.as_deref(), Some("run-7"));
    assert_eq!(
        seen.order,
        [
            "context_enter",
            "setup_run",
            "persist_terminal",
            "context_exit"
        ]
    );
}
