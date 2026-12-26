#![allow(clippy::unwrap_used)]
//! `agent-core/runner/v2-agent-runner{,.run-budget,.text-consensus}.test.ts`.
//!
//! The port does not call `deliverFinal` and has no intent-ack race: where the original asserts
//! either, the case asserts the rest.

mod ported_support;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use ported_support::*;
use sb_contracts::agent_core::control::budget::{Budget, BudgetSlice, ChildBudget};
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::events::agent_event::EmittableEvent;
use sb_contracts::agent_core::routing::routing_types::TaskCriticality;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::ProviderResponse;
use sb_contracts::tasks::types::TaskWorkspacePolicy;
use sb_contracts::{AppError, CarriedUsage, LostUsagePart};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, RunnerMode, TerminalStatus};
use sb_engine::agent_core::runner::orchestrator_port::{
    ReflectionDecision, ReflectionDispatchResult, UnfinishedStatus,
};
use sb_engine::agent_core::runner::v2_agent_runner::stopped_status;
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::control::control_plane::{ControlPlaneDeps, create_control_plane};
use sb_kernel::agent_core::control::failure_ledger::{Finalize, HealthCore};
use sb_kernel::agent_core::control::policy::{PolicySeed, RunMode, resolve_run_budget_policy};
use sb_kernel::agent_core::control::run_clock::{CallLimits, RunClock};
use sb_kernel::agent_core::model::model_gateway::SilentStreamPort;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_kernel::agent_core::runner::v2_agent_runner::{ControlPlane, OpenRunResult};
use sb_rt::agent_core::control::clock::{Clock, FakeClock};
use sb_rt::{AbortController, AbortReason, CancelReason, ScopeLevel, TokenResource};

fn run<F: Future<Output = ()> + 'static>(test: F) {
    sb_rt::run(test).unwrap();
}

fn spent(input: f64, output: f64) -> CarriedUsage {
    CarriedUsage {
        usage: Some(usage(input, output)),
        usage_by: Vec::new(),
    }
}

fn failure(message: &str, carried: CarriedUsage) -> AppError {
    let mut error = AppError::new(message);
    error.spend = Some(Box::new(carried));
    error
}

fn spent_by_member(input: f64, output: f64) -> AppError {
    failure(
        "all failed",
        CarriedUsage {
            usage_by: vec![LostUsagePart {
                provider: "deepseek".into(),
                model: Some("spender-model".into()),
                usage: usage(input, output),
            }],
            ..spent(input, output)
        },
    )
}

fn boom() -> Scripted {
    Err(AppError::new("boom"))
}

/// Records each classified failure in the health the ledger reads.
fn counting_failures(port: &Port, plane: &Plane) {
    let health = plane.health.clone();
    *port.on_classify.borrow_mut() = Some(Box::new(move || health.record_failure()));
}

fn clearing_on_success(port: &Port, plane: &Plane) {
    let health = plane.health.clone();
    *port.on_success.borrow_mut() = Some(Box::new(move || health.record_success()));
}

// ── a superseded attempt's tokens are charged ───────────────────────────────

#[test]
fn a_thrown_provider_error_that_carries_usage_is_still_debited() {
    run(async {
        let plane = plane();
        let error = failure(
            "Provider \"p\" returned an empty response (no text or tool calls)",
            spent(7000.0, 0.0),
        );
        let stream = scripted(vec![Err(error), Ok(say("done"))]);
        let port = Rc::new(Port::new());
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(result.usage.unwrap().input_tokens, 7020.0);
    });
}

#[test]
fn a_thrown_errors_usage_by_is_billed_under_the_member_that_spent_it() {
    run(async {
        let plane = plane();
        let stream = scripted(vec![Err(spent_by_member(7000.0, 0.0)), Ok(say("done"))]);
        let port = Rc::new(Port::new());
        drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert!(port.usage.borrow().iter().any(|r| {
            r.provider == "deepseek"
                && r.usage.as_ref().is_some_and(|u| u.input_tokens == 7000.0)
                && r.model.as_deref() == Some("spender-model")
        }));
    });
}

#[test]
fn a_thrown_errors_spend_is_debited_from_the_budget_once() {
    run(async {
        let plane = plane();
        let stream = scripted(vec![Err(spent_by_member(7000.0, 30.0)), Ok(say("done"))]);
        let port = Rc::new(Port::new());
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(
            plane.budget().spent_output_tokens(),
            40.0,
            "the failed attempt's spend was debited twice, or not at all"
        );
        assert_eq!(result.usage.unwrap().output_tokens, 40.0);
    });
}

#[test]
fn auxiliary_usage_on_the_served_response_is_debited_and_reported() {
    run(async {
        let plane = plane();
        let stream = answers(vec![
            say("plan"),
            ProviderResponse {
                auxiliary_usage: Some(usage(5000.0, 0.0)),
                ..say("all done")
            },
        ]);
        let port = Rc::new(Port::new());
        let result = drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(result.usage.unwrap().input_tokens, 5020.0);
    });
}

// ── clean run ───────────────────────────────────────────────────────────────

#[test]
fn end_turn_terminal_completes_the_run() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        let stream = answers(vec![say("all done")]);
        let result = drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;

        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(result.final_text, "final-answer");
        assert_eq!(result.terminal_state.unwrap().phase, AgentPhase::Complete);
        assert_eq!(port.synthesized.get(), 1);
        assert_eq!(port.end_turns.borrow().len(), 1);
        assert_eq!(port.persisted.get(), 1);
        assert!(port.successes.borrow().iter().any(|p| p == "mock"));
        let types = plane.types();
        for kind in [
            "run.started",
            "intent.ack",
            "step.started",
            "run.ending",
            "run.ended",
            "model.call.started",
            "model.call.finished",
        ] {
            assert!(types.contains(&kind), "{kind}");
        }
    });
}

#[test]
fn budget_exhausted_stop_persists_the_real_spend_the_cap_and_the_touched_files() {
    run(async {
        let seed = PolicySeed {
            output_token_cap: 12.0,
            ..SEED
        };
        let plane = plane_with(Health::default(), seed);
        let turn = tool_use("editing", "tc-1", "edit_file");
        let stream = answers(vec![say("the plan"), turn.clone(), turn]);
        let port = Rc::new(Port::new().tool("edit_file", "tc-1", &["a.cs"]));
        let mut asked = request();
        asked.task_run_id = Some("task-42".into());
        asked.user_id = Some("u-1".into());
        asked.channel_type = "discord".into();
        asked.conversation_id = Some("conv-9".into());

        let result = drive(&plane, stream, &port, asked, io(RunnerMode::Interactive)).await;

        assert_eq!(result.reason.as_deref(), Some("budget-exhausted:tokens"));
        let saved = port.checkpoints.borrow();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].used, 15.0);
        assert_eq!(saved[0].budget, 12.0);
        assert!(saved[0].touched_files.iter().any(|f| f == "a.cs"));
        assert_eq!(saved[0].user_id.as_deref(), Some("u-1"));
        assert_eq!(saved[0].channel_type.as_deref(), Some("discord"));
        assert_eq!(saved[0].conversation_id.as_deref(), Some("conv-9"));
    });
}

#[test]
fn a_running_tool_is_not_silence() {
    run(async {
        let plane = plane();
        let stream = answers(vec![
            say("the plan"),
            tool_use("generating", "tc-1", "unity_generate_sprite"),
            say("done"),
        ]);
        let port = Rc::new(Port::new());
        let clock = plane.clock.clone();
        *port.on_tools.borrow_mut() = Some(Box::new(move |_| {
            let done = sleep(&clock, 100_000.0);
            Box::pin(async move {
                done.await;
                Ok(Port::rows(&[("unity_generate_sprite", "tc-1", vec![])]))
            })
        }));
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Worker)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert!(plane.beats("tool-running") >= 3);
    });
}

#[test]
fn a_pending_model_call_is_not_silence() {
    run(async {
        let plane = plane();
        let clock = plane.clock.clone();
        let first = Cell::new(true);
        let stream: SilentStreamPort = Rc::new(move |_| {
            let wait = first.replace(false).then(|| sleep(&clock, 100_000.0));
            sb_rt::start(async move {
                if let Some(wait) = wait {
                    wait.await;
                }
                Ok(say("all done"))
            })
        });
        let port = Rc::new(Port::new());
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Worker)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert!(plane.beats("model-pending") >= 3);
    });
}

#[test]
fn the_spine_never_re_emits_model_call_events() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        let stream = answers(vec![response()]);
        drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert_eq!(plane.count("model.call.finished"), 2);
        assert_eq!(plane.count("model.call.started"), 2);
    });
}

// ── replanning, tool calls, reflection ──────────────────────────────────────

#[test]
fn hands_a_replanning_turn_to_the_plan_port() {
    run(async {
        let plane = plane();
        let stream = answers(vec![
            say("here is a plan"),
            say("revised plan"),
            say("done"),
        ]);
        let mut port = Port::new();
        port.plan_to = AgentPhase::Replanning;
        let port = Rc::new(port);
        drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        let handled = port.plan_phases.borrow();
        assert!(handled.contains(&AgentPhase::Planning));
        assert!(handled.contains(&AgentPhase::Replanning));
    });
}

#[test]
fn planning_executing_reflecting_done_projects_the_tool_trace() {
    run(async {
        let plane = plane();
        let stream = answers(vec![
            say("here is the plan"),
            tool_use("", "tc-1", "edit_file"),
            say("reflected: done"),
        ]);
        let port = Rc::new(Port::new().tool("edit_file", "tc-1", &["a.cs"]));
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(port.tool_turns.borrow().len(), 1);
        assert_eq!(port.reflections.borrow().len(), 1);
        let names: Vec<_> = result.tool_trace.iter().map(|t| &*t.tool_name).collect();
        assert_eq!(names, ["edit_file"]);
        assert!(result.touched_files.iter().any(|f| f == "a.cs"));
        assert!(plane.types().contains(&"tool.started"));
        assert!(plane.types().contains(&"tool.finished"));
        assert!(plane.count("phase.changed") >= 2);
    });
}

/// plan → tool turn → the reflection's reply.
fn reflecting(pre_tool: &str, reflected: &str) -> Vec<ProviderResponse> {
    vec![
        say("plan"),
        tool_use(pre_tool, "tc-1", "edit_file"),
        say(reflected),
    ]
}

fn editing_port(decision: ReflectionDecision) -> Port {
    let mut port = Port::new().tool("edit_file", "tc-1", &[]);
    port.decision = decision;
    port
}

async fn drive_reflecting(mode: RunnerMode, port: Port) -> (AgentRunResult, Rc<Port>) {
    let plane = plane();
    let port = Rc::new(port);
    let stream = answers(reflecting("", "DONE"));
    let result = drive(&plane, stream, &port, request(), io(mode)).await;
    (result, port)
}

#[test]
fn d1_a_parsed_done_reflection_terminates_and_is_dispatched() {
    run(async {
        let (result, port) = drive_reflecting(
            RunnerMode::Background,
            editing_port(ReflectionDecision::Done),
        )
        .await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(port.parses.get(), 1);
        assert_eq!(
            port.reflections.borrow()[0].decision,
            ReflectionDecision::Done
        );
    });
}

#[test]
fn hands_the_reflection_dispatch_the_same_run_scope() {
    run(async {
        let (_, port) = drive_reflecting(
            RunnerMode::Background,
            editing_port(ReflectionDecision::Done),
        )
        .await;
        let turns = port.tool_turns.borrow();
        let reflections = port.reflections.borrow();
        let tool_scope = &turns[0].run_scope;
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(reflections[0].run_scope.as_ref().unwrap()),
            Rc::as_ptr(tool_scope)
        ));
    });
}

#[test]
fn hands_the_end_turn_dispatch_the_runs_scope() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        let stream = answers(vec![say("plan"), say("All done.")]);
        drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        let turns = port.end_turns.borrow();
        assert!(!turns.is_empty());
        let scope = turns[0].run_scope.as_ref().unwrap();
        // The signal of the run's own token (wound down once the run is over), and its Budget.
        assert!(scope.signal().aborted());
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&scope.budget()),
            Rc::as_ptr(&plane.budget())
        ));
    });
}

fn settled(reason: &str, awaits_answer: bool) -> ReflectionDispatchResult {
    ReflectionDispatchResult {
        agent_state: create_initial_state("".into()),
        terminal: true,
        reason: Some(reason.into()),
        awaits_answer,
        extend_requested: false,
    }
}

async fn blocked_reflection(mode: RunnerMode, reason: &str) -> AgentRunResult {
    let mut port = editing_port(ReflectionDecision::Done);
    port.reflection = Some(settled(reason, false));
    drive_reflecting(mode, port).await.0
}

#[test]
fn a_reflection_settled_as_blocked_ends_a_background_run_blocked() {
    run(async {
        let result = blocked_reflection(RunnerMode::Background, "blocked").await;
        assert_eq!(result.status, TerminalStatus::Blocked);
    });
}

#[test]
fn a_write_rejected_at_the_reflecting_boundary_ends_the_run_blocked() {
    run(async {
        let result =
            blocked_reflection(RunnerMode::Background, "self-managed-write-rejected").await;
        assert_eq!(result.status, TerminalStatus::Blocked);
    });
}

#[test]
fn an_interactive_run_settled_as_blocked_keeps_completed() {
    run(async {
        let result = blocked_reflection(RunnerMode::Interactive, "blocked").await;
        assert_eq!(result.status, TerminalStatus::Completed);
    });
}

async fn blocked_end_turn(text: &'static str, awaits: bool) -> AgentRunResult {
    let plane = plane();
    let port = Rc::new(Port::new());
    port.end_turn
        .set(Some((text, UnfinishedStatus::Blocked, awaits)));
    let stream = answers(vec![say(text)]);
    drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await
}

#[test]
fn an_end_turn_that_carries_terminal_status_blocked_ends_the_run_blocked() {
    run(async {
        let result = blocked_end_turn("NOT DELIVERED", false).await;
        assert_eq!(result.status, TerminalStatus::Blocked);
    });
}

#[test]
fn a_blocked_end_turn_that_asked_a_question_says_so() {
    run(async {
        let result = blocked_end_turn("Which palette?", true).await;
        assert_eq!(result.status, TerminalStatus::Blocked);
        assert_eq!(result.reason.as_deref(), Some("blocked:question"));
    });
}

async fn question_at_reflecting(mode: RunnerMode, expected: &str, status: TerminalStatus) {
    let mut port = editing_port(ReflectionDecision::Done);
    port.reflection = Some(settled("blocked", true));
    let (result, _) = drive_reflecting(mode, port).await;
    assert_eq!(result.reason.as_deref(), Some(expected));
    assert_eq!(result.status, status);
}

#[test]
fn a_question_at_reflecting_names_the_background_reason() {
    run(question_at_reflecting(
        RunnerMode::Background,
        "blocked:question",
        TerminalStatus::Blocked,
    ));
}

#[test]
fn a_question_at_reflecting_names_the_interactive_reason() {
    run(question_at_reflecting(
        RunnerMode::Interactive,
        "blocked",
        TerminalStatus::Completed,
    ));
}

#[test]
fn d1_a_parsed_continue_reflection_continues_the_loop() {
    run(async {
        let plane = plane();
        let mut stream = reflecting("", "CONTINUE");
        stream.push(say("now actually done"));
        let mut port = editing_port(ReflectionDecision::Continue);
        port.reflection = Some(ReflectionDispatchResult {
            agent_state: AgentState {
                phase: AgentPhase::Executing,
                ..create_initial_state("do the thing".into())
            },
            terminal: false,
            reason: None,
            awaits_answer: false,
            extend_requested: false,
        });
        let port = Rc::new(port);
        let result = drive(
            &plane,
            answers(stream),
            &port,
            request(),
            io(RunnerMode::Background),
        )
        .await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(
            port.reflections.borrow()[0].decision,
            ReflectionDecision::Continue
        );
        assert_eq!(port.end_turns.borrow().len(), 1);
    });
}

#[test]
fn d2_the_assistant_pre_tool_text_is_threaded_to_execute_tool_calls() {
    run(async {
        let plane = plane();
        let port = Rc::new(editing_port(ReflectionDecision::Done));
        let stream = answers(reflecting("thinking before the tools", "DONE"));
        drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        let turns = port.tool_turns.borrow();
        let turn = &turns[0];
        assert!(turn.calls.iter().any(|c| c.name == "edit_file"));
        assert_eq!(turn.response_text, "thinking before the tools");
        assert!(turn.run_scope.signal().aborted(), "not the run's signal");
        let runnable: Vec<_> = turn
            .split
            .runnable
            .iter()
            .map(|c| c.id.as_str().unwrap().to_string_lossy())
            .collect();
        assert_eq!(runnable, ["tc-1"]);
        assert!(turn.split.refusals.is_empty());
    });
}

// ── retry ───────────────────────────────────────────────────────────────────

#[test]
fn a_provider_throw_backs_off_and_recovers() {
    run(async {
        let health = Health {
            backoff: 2000.0,
            ..Health::default()
        };
        let plane = plane_with(health, SEED);
        let port = Rc::new(Port::new());
        counting_failures(&port, &plane);
        let stream = scripted(vec![boom(), Ok(response())]);
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(port.classified.get(), 1);
        assert!(plane.count("backoff") >= 1);
        assert_eq!(port.end_turns.borrow().len(), 1);
        assert!(!port.successes.borrow().is_empty());
    });
}

#[test]
fn one_failure_is_backed_off_once() {
    run(async {
        let health = Health {
            backoff: 10_000.0,
            ..Health::default()
        };
        let plane = plane_with(health, SEED);
        let port = Rc::new(Port::new());
        counting_failures(&port, &plane);
        clearing_on_success(&port, &plane);
        let stream = scripted(vec![boom(), Ok(response()), Ok(response())]);
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(plane.count("backoff"), 1);
        let starts: Vec<_> = plane
            .events()
            .into_iter()
            .filter(|e| e.body.event_type() == "model.call.started")
            .collect();
        assert!(starts.len() >= 2);
        let waited = starts[1].base.ts - plane.first("backoff").unwrap().base.ts;
        assert!((10_000.0..20_000.0).contains(&waited), "{waited}");
    });
}

// ── budgets, epochs ─────────────────────────────────────────────────────────

#[test]
fn the_interactive_token_budget_does_not_cap_non_interactive_runs() {
    run(async {
        for mode in [
            RunnerMode::Background,
            RunnerMode::Worker,
            RunnerMode::SupervisorNode,
        ] {
            let seed = PolicySeed {
                output_token_cap: 100.0,
                ..SEED
            };
            let plane = plane_with(Health::default(), seed);
            let turn = ProviderResponse {
                usage: Some(usage(10.0, 200.0)),
                ..tool_use("", "t1", "file_read")
            };
            let done = ProviderResponse {
                usage: Some(usage(10.0, 200.0)),
                ..say("done")
            };
            let mut port = Port::new();
            port.reflection = Some(ReflectionDispatchResult {
                agent_state: AgentState {
                    phase: AgentPhase::Executing,
                    ..create_initial_state("x".into())
                },
                terminal: false,
                reason: None,
                awaits_answer: false,
                extend_requested: false,
            });
            let port = Rc::new(port);
            let stream = answers(vec![turn.clone(), turn, done]);
            let result = drive(&plane, stream, &port, request(), io(mode)).await;
            assert!(
                !result
                    .reason
                    .as_deref()
                    .unwrap_or("")
                    .contains("budget-exhausted"),
                "{mode:?}"
            );
            assert_eq!(port.end_turns.borrow().len(), 1, "{mode:?}");
        }
    });
}

#[test]
fn rolls_the_interactive_run_into_a_second_epoch() {
    run(async {
        let plane = plane();
        let stream = answers(vec![tool_use("", "t1", "file_read"), say("done")]);
        let mut port = Port::new();
        port.iteration_limit = 1.0;
        port.continue_interactive = |n| n < 3.0;
        let port = Rc::new(port);
        let result = drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert!(plane.count("epoch.rolled") >= 1);
        assert_ne!(result.reason.as_deref(), Some("epoch-budget-exhausted"));
        assert_eq!(port.end_turns.borrow().len(), 1);
    });
}

#[test]
fn a_delegated_run_capped_at_one_epoch_takes_its_iteration_limit_of_steps() {
    run(async {
        let plane = plane();
        let stream = answers(vec![tool_use("", "t1", "file_read")]);
        let mut port = Port::new();
        port.bg_epoch_limit = Some(2.0);
        port.continue_background = |n| n < 3.0;
        port.reflection = Some(ReflectionDispatchResult {
            agent_state: create_initial_state("x".into()),
            terminal: false,
            reason: None,
            awaits_answer: false,
            extend_requested: false,
        });
        let port = Rc::new(port);
        let mut asked = request();
        asked.max_epochs = Some(1.0);
        let result = drive(&plane, stream, &port, asked, io(RunnerMode::SupervisorNode)).await;
        assert_eq!(plane.count("step.started"), 2);
        assert_eq!(result.reason.as_deref(), Some("epoch-budget-exhausted"));
    });
}

// ── cancel ──────────────────────────────────────────────────────────────────

#[test]
fn a_signal_already_aborted_is_a_user_cancel() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        counting_failures(&port, &plane);
        let controller = AbortController::new();
        controller.abort(AbortReason::Aborted);
        let cancelled = Io {
            mode: RunnerMode::Background,
            signal: controller.signal().clone(),
        };
        let stream = answers(vec![response()]);
        let result = drive(&plane, stream, &port, request(), cancelled).await;
        assert_eq!(result.cancel_reason, Some(CancelReason::UserCancel));
        assert_eq!(port.classified.get(), 0);
        assert_eq!(plane.count("model.call.started"), 0);
        assert_ne!(result.status, TerminalStatus::Blocked);
    });
}

#[test]
fn a_cancel_during_a_provider_backoff_ends_the_run_at_once() {
    run(async {
        let health = Health {
            backoff: 60_000.0,
            ..Health::default()
        };
        let plane = plane_with(health, SEED);
        let controller = AbortController::new();
        let port = Rc::new(Port::new());
        let (health, clock, cancel) = (
            plane.health.clone(),
            plane.clock.clone(),
            controller.clone(),
        );
        *port.on_classify.borrow_mut() = Some(Box::new(move || {
            health.record_failure();
            let cancel = cancel.clone();
            clock.set_timer(1000.0, Box::new(move || cancel.abort(AbortReason::Aborted)));
        }));
        let watched = Io {
            mode: RunnerMode::Background,
            signal: controller.signal().clone(),
        };
        let stream = scripted(vec![boom(), Ok(response())]);
        let result = drive(&plane, stream, &port, request(), watched).await;
        assert_eq!(result.cancel_reason, Some(CancelReason::UserCancel));
        let backoff = plane.first("backoff").unwrap();
        let ended = plane.first("run.ended").unwrap();
        assert!(ended.base.ts - backoff.base.ts <= 15_000.0);
        assert_eq!(plane.count("model.call.started"), 1);
    });
}

#[test]
fn removes_its_abort_listener_when_the_run_ends() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        let controller = AbortController::new();
        // Aborted after the loop and before the run clock is disposed: a listener still there
        // would cancel the run's token as the user.
        let late = controller.clone();
        *port.on_persist.borrow_mut() = Some(Box::new(move || late.abort(AbortReason::Aborted)));
        let watched = Io {
            mode: RunnerMode::Background,
            signal: controller.signal().clone(),
        };
        let stream = answers(vec![response()]);
        drive(&plane, stream, &port, request(), watched).await;
        assert!(controller.signal().aborted());
        assert_eq!(
            plane.opened().run.clock.task_token().reason(),
            Some(CancelReason::TaskWinddown)
        );
    });
}

// ── the run's scope ─────────────────────────────────────────────────────────

fn delegating() -> Vec<ProviderResponse> {
    vec![
        say("plan"),
        tool_use("", "tc-1", "swarm_tasks"),
        say("DONE"),
    ]
}

#[test]
fn a_tool_turn_carries_the_runs_cancel_signal() {
    run(async {
        let plane = plane();
        let controller = AbortController::new();
        let port = Rc::new(Port::new());
        let saw: Rc<Cell<Option<bool>>> = Rc::default();
        let (seen, cancel) = (saw.clone(), controller.clone());
        *port.on_tools.borrow_mut() = Some(Box::new(move |p| {
            cancel.abort(AbortReason::Aborted);
            seen.set(Some(p.run_scope.signal().aborted()));
            ready(Ok(Port::rows(&[("swarm_tasks", "tc-1", vec![])])))
        }));
        let watched = Io {
            mode: RunnerMode::Background,
            signal: controller.signal().clone(),
        };
        let result = drive(&plane, answers(delegating()), &port, request(), watched).await;
        assert_eq!(saw.get(), Some(true));
        assert_eq!(result.cancel_reason, Some(CancelReason::UserCancel));
        assert_eq!(plane.count("model.call.started"), 2);
    });
}

struct ParentView;

impl RunClockView for ParentView {
    fn now(&self) -> f64 {
        0.0
    }
    fn remaining_task_ms(&self) -> f64 {
        60_000.0
    }
}

#[test]
fn opens_a_delegated_run_inside_its_parents_clock_and_budget() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        // In the tool: the lent budget, signal and clock view against what the run opened.
        let checked: Rc<Cell<bool>> = Rc::default();
        let (done, held) = (checked.clone(), plane.clone());
        *port.on_tools.borrow_mut() = Some(Box::new(move |p| {
            let opened = held.opened();
            let scope = &p.run_scope;
            assert!(std::ptr::addr_eq(
                Rc::as_ptr(&scope.budget()),
                Rc::as_ptr(&opened.run.budget)
            ));
            assert_eq!(
                scope.clock_view().remaining_task_ms(),
                opened.run.clock.remaining_task_ms()
            );
            assert!(!scope.signal().aborted());
            opened
                .run
                .clock
                .task_token()
                .cancel(CancelReason::UserCancel);
            assert!(scope.signal().aborted(), "not the task token's signal");
            done.set(true);
            ready(Ok(Port::rows(&[("swarm_tasks", "tc-1", vec![])])))
        }));
        let view: Rc<dyn RunClockView> = Rc::new(ParentView);
        let parent = create_budget(1_000.0, 1.0, None);
        let slice = BudgetSlice {
            output_tokens: 500.0,
            cost_usd: 0.5,
        };
        let mut asked = request();
        asked.parent_clock_view = Some(view.clone());
        asked.child_budget = Some(ChildBudget {
            slice,
            parent: parent.clone(),
        });
        drive(
            &plane,
            answers(delegating()),
            &port,
            asked,
            io(RunnerMode::Worker),
        )
        .await;

        let opened = plane.opened();
        assert_eq!(plane.opened.borrow().len(), 1);
        assert_eq!(opened.mode, RunMode::Delegate);
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(opened.parent_clock_view.as_ref().unwrap()),
            Rc::as_ptr(&view)
        ));
        let child = opened.child_budget.as_ref().unwrap();
        assert_eq!(child.slice, slice);
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&child.parent),
            Rc::as_ptr(&parent)
        ));
        assert!(checked.get());
    });
}

// ── verdict stop ────────────────────────────────────────────────────────────

#[test]
fn health_should_abort_stops_hard_and_fails() {
    run(async {
        let health = Health {
            abort: true,
            ..Health::default()
        };
        let plane = plane_with(health, SEED);
        let port = Rc::new(Port::new());
        let stream = answers(vec![response()]);
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Failed);
        assert!(result.reason.unwrap().contains("verdict-stop"));
        assert!(plane.types().contains(&"run.ending"));
        assert!(plane.types().contains(&"run.ended"));
    });
}

fn always_asking() -> Rc<Plane> {
    let health = Health {
        ask: |_| true,
        ..Health::default()
    };
    plane_with(health, SEED)
}

#[test]
fn background_ask_user_yields_blocked() {
    run(async {
        let plane = always_asking();
        let port = Rc::new(Port::new());
        counting_failures(&port, &plane);
        let stream = scripted(vec![boom(), Ok(response())]);
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Blocked);
        assert!(plane.types().contains(&"ask_user"));
    });
}

#[test]
fn interactive_ask_user_continues_and_does_not_block() {
    run(async {
        let plane = always_asking();
        let mut port = Port::new();
        port.iteration_limit = 3.0;
        let port = Rc::new(port);
        counting_failures(&port, &plane);
        clearing_on_success(&port, &plane);
        let stream = scripted(vec![boom(), Ok(response())]);
        let result = drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert_ne!(result.status, TerminalStatus::Blocked);
        assert_eq!(plane.count("ask_user"), 1);
    });
}

#[test]
fn a_success_is_never_answered_with_ask_user() {
    run(async {
        let plane = always_asking();
        let port = Rc::new(Port::new());
        let stream = answers(vec![response()]);
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(plane.count("ask_user"), 0);
    });
}

#[test]
fn three_failures_ask_once_and_the_fourth_call_recovers() {
    run(async {
        let health = Health {
            ask: |consecutive| consecutive >= 3.0,
            ..Health::default()
        };
        let plane = plane_with(health, SEED);
        let port = Rc::new(Port::new());
        counting_failures(&port, &plane);
        clearing_on_success(&port, &plane);
        let stream = scripted(vec![
            boom(),
            boom(),
            boom(),
            Ok(say("the plan")),
            Ok(say("all done")),
        ]);
        let result = drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert_eq!(port.end_turns.borrow().len(), 1);
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_ne!(result.reason.as_deref(), Some("max-iterations"));
        assert_eq!(plane.count("ask_user"), 1);
        assert_eq!(port.classified.get(), 3);
    });
}

// ── interactive and background ──────────────────────────────────────────────

#[test]
fn interactive_and_background_end_on_the_same_call_site() {
    run(async {
        for mode in [RunnerMode::Interactive, RunnerMode::Background] {
            let plane = plane();
            let port = Rc::new(Port::new());
            let stream = answers(vec![response()]);
            let result = drive(&plane, stream, &port, request(), io(mode)).await;
            assert_eq!(result.status, TerminalStatus::Completed);
            assert_eq!(port.synthesized.get(), 1);
            assert_eq!(result.final_text, "final-answer");
        }
    });
}

#[test]
fn worker_mode_completes_by_value() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        let stream = answers(vec![response()]);
        let result = drive(&plane, stream, &port, request(), io(RunnerMode::Worker)).await;
        assert_eq!(plane.opened().mode, RunMode::Delegate);
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_eq!(result.provider, "mock");
        assert_eq!(result.catalog_version, "cat-1");
    });
}

// ── heartbeat per wait ──────────────────────────────────────────────────────

#[test]
fn every_guarded_sleep_advances_head_seq_before_sleeping() {
    run(async {
        let health = Health {
            backoff: 3000.0,
            ..Health::default()
        };
        let plane = plane_with(health, SEED);
        let port = Rc::new(Port::new());
        counting_failures(&port, &plane);
        let stream = scripted(vec![boom(), Ok(response())]);
        drive(&plane, stream, &port, request(), io(RunnerMode::Background)).await;
        assert!(plane.first("backoff").is_some());
        let seqs: Vec<_> = plane.events().iter().map(|e| e.base.seq).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    });
}

#[test]
fn intent_ack_is_emitted_within_the_prologue() {
    run(async {
        let plane = plane();
        let port = Rc::new(Port::new());
        let mut asked = request();
        asked.prompt = "Refactor the build pipeline. Then test.".into();
        let stream = answers(vec![response()]);
        drive(&plane, stream, &port, asked, io(RunnerMode::Interactive)).await;
        let ack = plane.first("intent.ack").unwrap();
        assert!(matches!(
            &ack.body,
            EmittableEvent::IntentAck { summary } if *summary == "Refactor the build pipeline"
        ));
    });
}

// ── streaming liveness ──────────────────────────────────────────────────────

/// The original's seed. Its 100 ms of inactivity is raised to three call ceilings, 300 ms.
fn tiny_seed() -> PolicySeed {
    PolicySeed {
        stream_initial_timeout_ms: 100.0,
        stream_stall_timeout_ms: 50.0,
        provider_first_response_ms: 100.0,
        task_inactivity_ms: 100.0,
        ..SEED
    }
}

fn tiny_inactivity() -> Rc<Plane> {
    plane_with(Health::default(), tiny_seed())
}

/// `accumulatedSilentMs() >= ms`, read through the public ceiling: a silent call that makes up
/// the difference is added, and the ceiling says whether it was reached. It adds to the clock,
/// so it is asked once.
fn silent_at_least(plane: &Plane, ms: f64) -> bool {
    let ceiling = resolve_run_budget_policy(RunMode::Interactive, &tiny_seed())
        .policy
        .task_inactivity_ms;
    let run_clock = plane.opened().run.clock.clone();
    let probe = run_clock.enter_call(CallLimits {
        first_response_ms: f64::INFINITY,
        stall_ms: f64::INFINITY,
        hard_ms: f64::INFINITY,
    });
    plane.clock.advance(ceiling - ms);
    probe.leave();
    run_clock.silence_ceiling_exceeded()
}

/// Two replies, `ms` of clock before each, nothing re-armed.
fn without_rearm(clock: &FakeClock, ms: f64) -> SilentStreamPort {
    let clock = clock.clone();
    let replies = answers(vec![say("the plan"), say("all done")]);
    Rc::new(move |args| {
        clock.advance(ms);
        replies(args)
    })
}

#[test]
fn a_long_but_productive_two_step_stream_completes() {
    run(async {
        let plane = tiny_inactivity();
        let clock = plane.clock.clone();
        let replies = answers(vec![say("the plan"), say("all done")]);
        let stream: SilentStreamPort = Rc::new(move |args| {
            let run_clock = args
                .run_clock
                .as_ref()
                .and_then(|c| c.downcast_ref::<Rc<dyn RunClock>>())
                .expect("the gateway did not forward the RunClock");
            let scope = run_clock.enter_call(CallLimits {
                first_response_ms: 100.0,
                stall_ms: 50.0,
                hard_ms: 100.0,
            });
            for _ in 0..4 {
                clock.advance(20.0);
                scope.first_token_seen();
                scope.touch();
            }
            scope.leave();
            replies(args)
        });
        let port = Rc::new(Port::new());
        let result = drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert_eq!(result.status, TerminalStatus::Completed);
        assert_ne!(result.reason.as_deref(), Some("task-inactivity"));
        assert_eq!(port.end_turns.borrow().len(), 1);
        assert!(!silent_at_least(&plane, 100.0));
    });
}

#[test]
fn control_the_same_stream_without_the_rearm_commits_its_duration_as_silent() {
    run(async {
        let plane = tiny_inactivity();
        let port = Rc::new(Port::new());
        let stream = without_rearm(&plane.clock, 80.0);
        drive(
            &plane,
            stream,
            &port,
            request(),
            io(RunnerMode::Interactive),
        )
        .await;
        assert!(silent_at_least(&plane, 100.0));
    });
}

// The ceiling is 300 ms, not the seed's 100, and two 80 ms replies do not reach it. The runs
// stop because the original's `drive` also moves the clock while a call is open.
async fn inactive(mode: RunnerMode) -> AgentRunResult {
    let plane = tiny_inactivity();
    let stream = without_rearm(&plane.clock, 80.0);
    drive_on(
        plane.clone(),
        &plane.clock,
        stream,
        Rc::new(Port::new()),
        request(),
        io(mode),
        Pace::TwoTurns,
    )
    .await
}

#[test]
fn a_worker_stopped_by_task_inactivity_reports_failed() {
    run(async {
        let result = inactive(RunnerMode::Worker).await;
        assert_eq!(result.reason.as_deref(), Some("task-inactivity"));
        assert_eq!(result.status, TerminalStatus::Failed);
    });
}

#[test]
fn a_background_run_stopped_the_same_way_reports_failed_an_interactive_one_completed() {
    run(async {
        let background = inactive(RunnerMode::Background).await;
        assert_eq!(background.reason.as_deref(), Some("task-inactivity"));
        assert_eq!(background.status, TerminalStatus::Failed);
        let interactive = inactive(RunnerMode::Interactive).await;
        assert_eq!(interactive.reason.as_deref(), Some("task-inactivity"));
        assert_eq!(interactive.status, TerminalStatus::Completed);
    });
}

// ── free-tier pricing ───────────────────────────────────────────────────────

#[test]
fn an_opencode_free_model_debits_nothing() {
    run(async {
        let mut spent = Vec::new();
        let mut results = Vec::new();
        for model in ["qwen3.6-coder-free", "qwen3.6-plus"] {
            let plane = plane();
            let port = Rc::new(Port::named("opencode"));
            let turn = |text| ProviderResponse {
                usage: Some(usage(1000.0, 2000.0)),
                served_by: served("opencode", model),
                ..say(text)
            };
            let stream = answers(vec![turn("the plan"), turn("all done")]);
            results.push(drive(&plane, stream, &port, request(), io(RunnerMode::Worker)).await);
            spent.push(SEED.cost_cap_usd - plane.budget().remaining_cost_usd());
        }
        assert_eq!(results[0].status, TerminalStatus::Completed);
        assert_eq!(results[1].status, TerminalStatus::Completed);
        assert_eq!(
            results[0].usage.as_ref().map(|u| u.output_tokens),
            results[1].usage.as_ref().map(|u| u.output_tokens)
        );
        assert_eq!(spent[0], 0.0);
        assert!((spent[1] - 0.0132).abs() < 5e-7, "{}", spent[1]);
    });
}

// ── stoppedStatus ───────────────────────────────────────────────────────────

fn stall() -> CancelReason {
    CancelReason::ProviderStall {
        scope: ScopeLevel::Call,
    }
}

#[test]
fn hard_finalize_is_failed_everywhere_interactive_keeps_its_status() {
    use TerminalStatus::{Completed, Failed};
    assert_eq!(
        stopped_status(Finalize::Hard, RunnerMode::Interactive, Completed, &stall()),
        Failed
    );
    assert_eq!(
        stopped_status(
            Finalize::Graceful,
            RunnerMode::Interactive,
            Completed,
            &stall()
        ),
        Completed
    );
}

#[test]
fn a_graceful_stop_of_a_worker_or_background_run_by_its_reason() {
    use TerminalStatus::{Blocked, Completed, Failed};
    let graceful =
        |mode, reason: &CancelReason| stopped_status(Finalize::Graceful, mode, Completed, reason);
    assert_eq!(graceful(RunnerMode::Worker, &stall()), Failed);
    assert_eq!(graceful(RunnerMode::Background, &stall()), Failed);
    assert_eq!(
        graceful(RunnerMode::Worker, &CancelReason::UserCancel),
        Completed
    );
    let parent = CancelReason::ParentCancelled {
        root_cause: Rc::new(CancelReason::UserCancel),
    };
    assert_eq!(graceful(RunnerMode::Worker, &parent), Completed);
    let budget = CancelReason::BudgetExhausted {
        resource: TokenResource::Tokens,
    };
    assert_eq!(graceful(RunnerMode::Background, &budget), Blocked);
}

// ── workspacePolicy ─────────────────────────────────────────────────────────

async fn set_up_with(policy: Option<TaskWorkspacePolicy>) -> Option<TaskWorkspacePolicy> {
    let plane = plane();
    let port = Rc::new(Port::new());
    let mut asked = request();
    asked.workspace_policy = policy;
    let stream = answers(vec![say("all done")]);
    drive(&plane, stream, &port, asked, io(RunnerMode::Worker)).await;
    port.setups.borrow()[0].workspace_policy
}

#[test]
fn a_policy_none_request_is_set_up_as_a_policy_none_run() {
    run(async {
        let got = set_up_with(Some(TaskWorkspacePolicy::None)).await;
        assert!(matches!(got, Some(TaskWorkspacePolicy::None)));
    });
}

#[test]
fn a_request_without_the_policy_sets_up_without_it() {
    run(async {
        assert!(set_up_with(None).await.is_none());
    });
}

// ── run budget: every provider call is debited ──────────────────────────────
//
// The original drives the real Orchestrator. Here each auxiliary call is booked from the port
// method the orchestrator would make it in, through the same Budget funnel.

const MODEL: (f64, f64) = (11.0, 5.0);
const DECOMPOSITION: (f64, f64) = (203.0, 700.0);
const REVIEW: (f64, f64) = (41.0, 300.0);
const CONSENSUS: (f64, f64) = (17.0, 90.0);
const SUPERSEDED: (f64, f64) = (7.0, 13.0);

#[derive(Default)]
struct Budgeted {
    decompose: bool,
    /// The calls a tool turn makes beside the model's.
    in_tools: Vec<(f64, f64)>,
}

struct Ran {
    result: AgentRunResult,
    ledger: Rc<Ledger>,
    budget: Rc<dyn Budget>,
    models: usize,
    decompositions: usize,
    auxiliaries: usize,
}

async fn budgeted(
    how: Budgeted,
    script: Vec<ProviderResponse>,
    mode: RunnerMode,
    child: Option<ChildBudget>,
) -> Ran {
    let clock = FakeClock::new(0.0);
    let control = create_control_plane(ControlPlaneDeps {
        clock: Rc::new(clock.clone()),
        seed: SEED,
        create_health_core: Box::new(|| Rc::new(Health::default())),
        learning: None,
        ring_capacity: None,
    });
    let watched = Rc::new(Watched {
        inner: control,
        budgets: RefCell::default(),
    });
    let ledger: Rc<Ledger> = Rc::default();
    let port = Rc::new(Port::new());
    let decompositions: Rc<Cell<usize>> = Rc::default();
    let auxiliaries: Rc<Cell<usize>> = Rc::default();
    if how.decompose {
        let (ledger, made) = (ledger.clone(), decompositions.clone());
        *port.on_decompose.borrow_mut() = Some(Box::new(move || {
            made.set(made.get() + 1);
            let (input, output) = DECOMPOSITION;
            Box::pin(ledger.clone().auxiliary(usage(input, output)))
        }));
    }
    let (books, made) = (ledger.clone(), auxiliaries.clone());
    let in_tools = how.in_tools;
    *port.on_tools.borrow_mut() = Some(Box::new(move |_| {
        let (books, made, calls) = (books.clone(), made.clone(), in_tools.clone());
        Box::pin(async move {
            for (input, output) in calls {
                made.set(made.get() + 1);
                books.clone().auxiliary(usage(input, output)).await;
            }
            Ok(Port::rows(&[("shell_exec", "tc-shell", vec![])]))
        })
    }));
    let models: Rc<Cell<usize>> = Rc::default();
    let replies: Vec<ProviderResponse> = script
        .into_iter()
        .map(|r| ProviderResponse {
            usage: Some(usage(MODEL.0, MODEL.1)),
            ..r
        })
        .collect();
    let (books, served_count) = (ledger.clone(), models.clone());
    let inner = answers(replies.clone());
    let stream: SilentStreamPort = Rc::new(move |args| {
        let at = served_count.replace(served_count.get() + 1);
        let reply = &replies[at.min(replies.len() - 1)];
        for spent in [&reply.usage, &reply.auxiliary_usage].into_iter().flatten() {
            books.bill(spent);
        }
        inner(args)
    });
    let mut asked = request();
    asked.child_budget = child;
    let result = drive_on(
        watched.clone(),
        &clock,
        stream,
        port,
        asked,
        io(mode),
        Pace::Idle,
    )
    .await;
    let budget = watched.budgets.borrow()[0].clone();
    assert_eq!(
        ledger.unscoped.get(),
        0,
        "a call was recorded with no run's Budget in scope"
    );
    Ran {
        result,
        ledger,
        budget,
        models: models.get(),
        decompositions: decompositions.get(),
        auxiliaries: auxiliaries.get(),
    }
}

/// The real control plane, keeping the Budget it hands the runner.
struct Watched {
    inner: Rc<dyn ControlPlane>,
    budgets: RefCell<Vec<Rc<dyn Budget>>>,
}

impl ControlPlane for Watched {
    fn open_run(
        &self,
        mode: RunMode,
        parent_clock_view: Option<Rc<dyn RunClockView>>,
        child_budget: Option<ChildBudget>,
    ) -> OpenRunResult {
        let opened = self.inner.open_run(mode, parent_clock_view, child_budget);
        self.budgets.borrow_mut().push(opened.budget.clone());
        opened
    }
    fn open_bus(
        &self,
        run_id: &str,
        io: Rc<dyn sb_engine::agent_core::runner::agent_runner::IOStrategy>,
        parent_run_id: Option<&str>,
    ) -> Rc<dyn sb_kernel::agent_core::events::event_bus::AgentRunEventBus> {
        self.inner.open_bus(run_id, io, parent_run_id)
    }
}

fn plan_then_done() -> Vec<ProviderResponse> {
    vec![say("here is the plan"), say("all done")]
}

fn plan_shell_done() -> Vec<ProviderResponse> {
    vec![
        say("here is the plan"),
        tool_use("", "tc-shell", "shell_exec"),
        say("all done"),
    ]
}

#[test]
fn a_goal_decompositions_reply_counts_against_the_output_token_spend() {
    run(async {
        let how = Budgeted {
            decompose: true,
            ..Budgeted::default()
        };
        let ran = budgeted(how, plan_then_done(), RunnerMode::Worker, None).await;
        assert_eq!(ran.result.status, TerminalStatus::Completed);
        assert!(ran.decompositions >= 1);
        assert!(ran.models >= 2);
        assert_eq!(ran.budget.spent_output_tokens(), ran.ledger.output.get());
        assert!(ran.budget.spent_output_tokens() >= ran.models as f64 * MODEL.1 + DECOMPOSITION.1);
        assert_eq!(ran.budget.input_tokens_seen(), ran.ledger.input.get());
    });
}

async fn tool_turn_calls_are_counted(calls: (f64, f64)) {
    let how = Budgeted {
        in_tools: vec![calls],
        ..Budgeted::default()
    };
    let ran = budgeted(how, plan_shell_done(), RunnerMode::Worker, None).await;
    assert_eq!(ran.result.status, TerminalStatus::Completed);
    assert!(ran.auxiliaries >= 1);
    assert_eq!(ran.budget.spent_output_tokens(), ran.ledger.output.get());
    assert_eq!(ran.budget.input_tokens_seen(), ran.ledger.input.get());
}

#[test]
fn a_reviewers_call_on_a_shell_command_counts_against_the_output_token_spend() {
    run(tool_turn_calls_are_counted(REVIEW));
}

#[test]
fn a_consensus_verifications_calls_count_against_the_output_token_spend() {
    run(tool_turn_calls_are_counted(CONSENSUS));
}

#[test]
fn auxiliary_usage_and_an_auxiliary_call_are_each_debited_exactly_once() {
    run(async {
        let mut script = plan_then_done();
        script[0].auxiliary_usage = Some(usage(SUPERSEDED.0, SUPERSEDED.1));
        let how = Budgeted {
            decompose: true,
            ..Budgeted::default()
        };
        let ran = budgeted(how, script, RunnerMode::Worker, None).await;
        assert_eq!(ran.result.status, TerminalStatus::Completed);
        assert!(ran.decompositions >= 1);
        let expected = ran.models as f64 * MODEL.1
            + SUPERSEDED.1
            + ran.decompositions as f64 * DECOMPOSITION.1;
        assert_eq!(expected, ran.ledger.output.get());
        assert_eq!(ran.budget.spent_output_tokens(), expected);
        assert_eq!(ran.budget.input_tokens_seen(), ran.ledger.input.get());
    });
}

#[test]
fn on_an_interactive_run_the_output_token_cap_shrinks_by_the_consensus_spend() {
    run(async {
        let how = Budgeted {
            in_tools: vec![CONSENSUS],
            ..Budgeted::default()
        };
        let ran = budgeted(how, plan_shell_done(), RunnerMode::Interactive, None).await;
        assert_eq!(ran.result.status, TerminalStatus::Completed);
        assert!(ran.auxiliaries >= 1);
        assert!(ran.budget.output_token_cap().is_finite());
        assert_eq!(
            ran.budget.remaining_output_tokens(),
            ran.budget.output_token_cap() - ran.ledger.output.get()
        );
        assert_eq!(ran.budget.spent_output_tokens(), ran.ledger.output.get());
    });
}

#[test]
fn a_delegated_runs_decomposition_reaches_the_parent_budget() {
    run(async {
        let parent = create_budget(1_000_000.0, 1_000.0, None);
        let child = ChildBudget {
            slice: BudgetSlice {
                output_tokens: 100_000.0,
                cost_usd: 100.0,
            },
            parent: parent.clone(),
        };
        let how = Budgeted {
            decompose: true,
            ..Budgeted::default()
        };
        let ran = budgeted(
            how,
            plan_then_done(),
            RunnerMode::SupervisorNode,
            Some(child),
        )
        .await;
        assert_eq!(ran.result.status, TerminalStatus::Completed);
        assert!(ran.decompositions >= 1);
        assert_eq!(ran.budget.spent_output_tokens(), ran.ledger.output.get());
        assert_eq!(parent.spent_output_tokens(), ran.ledger.output.get());
        assert_eq!(parent.input_tokens_seen(), ran.ledger.input.get());
    });
}

// ── text-only end turn ──────────────────────────────────────────────────────

#[test]
fn a_text_only_end_turn_never_consults_the_second_seat() {
    run(async {
        let prompt =
            "permanently delete every file under the build output directory and force push";
        assert!(!matches!(
            TaskClassifier.classify(prompt).criticality,
            TaskCriticality::Critical
        ));
        let plane = plane();
        let port = Rc::new(Port::new());
        let mut asked = request();
        asked.prompt = prompt.into();
        let stream = answers(plan_then_done());
        let result = drive(&plane, stream, &port, asked, io(RunnerMode::Worker)).await;
        assert_eq!(result.status, TerminalStatus::Completed);
        // The spine makes the two model calls and hands the end turn over, nothing more.
        assert_eq!(plane.count("model.call.started"), 2);
        assert_eq!(port.end_turns.borrow().len(), 1);
        assert!(port.tool_turns.borrow().is_empty());
    });
}
