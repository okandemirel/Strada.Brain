//! `src/supervisor/__tests__/supervisor-dispatcher.test.ts`. "retries once on transient failure
//! (L1)" is not here: the retry is not ported.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sb_orchestrate::supervisor::supervisor_dispatcher::{
    DispatcherConfig, ExecuteNode, SupervisorDispatcher,
};
use sb_rt::{AbortController, AbortReason, Task, date_now, set_timeout, sleep, start};
use sb_values::agents::autonomy::terminal_key::TerminalKey;
use sup1_support::*;

fn node(id: &str, task: &str, provider: &str, deps: &[&str]) -> TaggedGoalNode {
    tagged(id, task, provider, deps)
}

fn numbered(count: usize) -> Vec<TaggedGoalNode> {
    (0..count)
        .map(|i| node(&format!("N{i}"), &format!("Task {i}"), "claude", &[]))
        .collect()
}

type Log = Rc<RefCell<Vec<String>>>;

/// Logs each launch and answers at once.
fn logged(log: &Log, answer: impl Fn(&str) -> NodeResult + 'static) -> ExecuteNode {
    let log = log.clone();
    executor(move |n, _| {
        log.borrow_mut().push(n.id.clone());
        let answer = answer(&n.id);
        async move { Ok(answer) }
    })
}

/// Answers after `ms`.
fn slow(ms: f64) -> ExecuteNode {
    executor(move |n, _| async move {
        sleep(ms).await;
        Ok(ok(&n.id))
    })
}

fn failing(id: &str) -> NodeResult {
    result(id, NodeStatus::Failed, "boom")
}

fn count(results: &[NodeResult], status: NodeStatus) -> usize {
    results.iter().filter(|r| r.status == status).count()
}

fn graced(timeout: f64, grace: f64) -> DispatcherConfig {
    let mut settings = config(1.0, timeout, 3.0);
    settings.abandon_grace_ms = Some(grace);
    settings
}

fn watched(
    execute_node: ExecuteNode,
    settings: DispatcherConfig,
    root: Option<&str>,
) -> (Rc<SupervisorDispatcher>, Rc<Events>) {
    let events: Rc<Events> = Rc::default();
    let mut opts = options(execute_node, settings);
    opts.event_emitter = Some(events.clone());
    opts.root_id = root.map(str::to_string);
    (Rc::new(SupervisorDispatcher::new(opts)), events)
}

#[test]
fn computes_correct_wave_order_from_dag() {
    run(async {
        let nodes = vec![
            node("A", "Task A", "claude", &[]),
            node("B", "Task B", "deepseek", &[]),
            node("C", "Task C", "claude", &["A", "B"]),
        ];
        let d = dispatcher(logged(&Log::default(), ok), config(4.0, 5000.0, 3.0));
        let waves = d.compute_waves(&nodes);
        assert_eq!(waves.len(), 2);
        let first: Vec<&str> = waves[0].iter().map(|n| n.id.as_str()).collect();
        assert!(first.contains(&"A") && first.contains(&"B"));
        let second: Vec<&str> = waves[1].iter().map(|n| n.id.as_str()).collect();
        assert_eq!(second, ["C"]);
    });
}

#[test]
fn executes_waves_sequentially_nodes_in_parallel() {
    run(async {
        let order = Log::default();
        let d = dispatcher(logged(&order, ok), config(4.0, 5000.0, 3.0));
        let results = dispatch(
            &d,
            vec![
                node("A", "Task A", "claude", &[]),
                node("B", "Task B", "deepseek", &[]),
                node("C", "Task C", "groq", &["A", "B"]),
            ],
        )
        .await;
        assert_eq!(results.len(), 3);
        assert_eq!(count(&results, NodeStatus::Ok), 3);
        let at = |id: &str| order.borrow().iter().position(|x| x == id).unwrap();
        assert!(at("C") > at("A"));
        assert!(at("C") > at("B"));
    });
}

#[test]
fn respects_failure_budget() {
    run(async {
        let calls = Log::default();
        let d = dispatcher(
            logged(&calls, |_| result("X", NodeStatus::Failed, "done")),
            config(4.0, 5000.0, 3.0),
        );
        let results = dispatch(&d, numbered(5)).await;
        // The budget stops launches; the nodes in flight still settle.
        assert!(count(&results, NodeStatus::Failed) <= 4);
        assert!(calls.borrow().len() <= 4);
        assert!(count(&results, NodeStatus::Skipped) >= 1);
        assert_eq!(results.len(), 5);
    });
}

#[test]
fn wave_width_is_bounded_by_max_parallel_nodes_not_by_the_failure_budget() {
    run(async {
        let flight = Rc::new(Cell::new(0));
        let peak = Rc::new(Cell::new(0));
        let (in_flight, high) = (flight.clone(), peak.clone());
        let d = dispatcher(
            executor(move |n, _| {
                let (in_flight, high) = (in_flight.clone(), high.clone());
                async move {
                    in_flight.set(in_flight.get() + 1);
                    high.set(high.get().max(in_flight.get()));
                    sleep(30.0).await;
                    in_flight.set(in_flight.get() - 1);
                    Ok(ok(&n.id))
                }
            }),
            config(12.0, 5000.0, 3.0),
        );
        let results = dispatch(&d, numbered(12)).await;
        assert_eq!(results.len(), 12);
        assert!(results.iter().all(|r| r.status == NodeStatus::Ok));
        assert_eq!(peak.get(), 12);
    });
}

#[test]
fn stops_launching_nodes_once_the_failure_budget_is_spent() {
    run(async {
        let calls = Log::default();
        let d = dispatcher(logged(&calls, failing), config(1.0, 5000.0, 3.0));
        let results = dispatch(&d, numbered(5)).await;
        assert_eq!(calls.borrow().len(), 3);
        assert_eq!(count(&results, NodeStatus::Failed), 3);
        let skipped: Vec<&NodeResult> = results
            .iter()
            .filter(|r| r.status == NodeStatus::Skipped)
            .collect();
        assert_eq!(skipped.len(), 2);
        assert!(
            skipped
                .iter()
                .all(|r| out(r) == "Skipped: budget exhausted")
        );
    });
}

#[test]
fn accounts_for_every_node_in_later_waves_after_the_failure_budget_is_spent() {
    run(async {
        let executed = Log::default();
        let answer = |id: &str| {
            if id.starts_with('F') {
                failing(id)
            } else {
                ok(id)
            }
        };
        let (d, events) = watched(logged(&executed, answer), config(1.0, 5000.0, 2.0), None);
        let results = dispatch(
            &d,
            vec![
                node("S", "setup", "claude", &[]),
                node("F1", "fails", "claude", &[]),
                node("F2", "fails", "claude", &[]),
                node("X", "after setup", "claude", &["S"]),
                node("Y", "after X", "claude", &["X"]),
            ],
        )
        .await;
        assert_eq!(*executed.borrow(), ["S", "F1", "F2"]);
        assert_eq!(sorted_ids(&results), ["F1", "F2", "S", "X", "Y"]);
        for id in ["X", "Y"] {
            assert_eq!(of(&results, id).status, NodeStatus::Skipped);
            assert_eq!(out(of(&results, id)), "Skipped: budget exhausted");
        }
        let completed: Vec<String> = events
            .all()
            .into_iter()
            .filter_map(|e| match e {
                WorkspaceEvent::SupervisorNodeComplete(c) => Some(c.node_id),
                _ => None,
            })
            .collect();
        assert!(completed.iter().any(|id| id == "X"));
        assert!(completed.iter().any(|id| id == "Y"));
        // No wave_start for a wave that never launched.
        let starts = events.names();
        let starts = starts.iter().filter(|n| **n == "supervisor:wave_start");
        assert_eq!(starts.count(), 1);
    });
}

#[test]
fn does_not_skip_nodes_just_because_the_failure_budget_is_lower_than_node_count() {
    run(async {
        let calls = Log::default();
        let d = dispatcher(logged(&calls, ok), config(1.0, 5000.0, 3.0));
        let results = dispatch(&d, numbered(5)).await;
        assert_eq!(calls.borrow().len(), 5);
        assert_eq!(results.len(), 5);
        assert!(results.iter().all(|r| r.status == NodeStatus::Ok));
    });
}

#[test]
fn transitively_skips_dependents_of_a_skipped_node() {
    run(async {
        let executed = Log::default();
        let answer = |id: &str| if id == "A" { failing(id) } else { ok(id) };
        let d = dispatcher(logged(&executed, answer), config(2.0, 5000.0, 10.0));
        let results = dispatch(
            &d,
            vec![
                node("A", "a", "claude", &[]),
                node("B", "b", "claude", &["A"]),
                node("C", "c", "claude", &["B"]),
            ],
        )
        .await;
        assert_eq!(*executed.borrow(), ["A"]);
        assert_eq!(of(&results, "B").status, NodeStatus::Skipped);
        assert_eq!(of(&results, "C").status, NodeStatus::Skipped);
    });
}

/// The monitor task updates of one dispatch of node A, which settles as `answer`.
async fn updates(
    answer: NodeResult,
) -> Vec<(String, String, String, Option<String>, Option<String>)> {
    let (d, events) = watched(
        logged(&Log::default(), move |_| answer.clone()),
        config(1.0, 5000.0, 3.0),
        Some("root-1"),
    );
    dispatch(&d, vec![node("A", "Task A", "claude", &[])]).await;
    events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            WorkspaceEvent::MonitorTaskUpdate(u) => Some((
                u.root_id,
                u.node_id,
                u.status,
                u.error.map(|t| t.to_string_lossy()),
                u.output.map(|t| t.to_string_lossy()),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn emits_failure_reasons_in_monitor_task_updates() {
    run(async {
        let seen = updates(result("A", NodeStatus::Failed, "Aborted")).await;
        assert!(seen.iter().any(|(root, id, status, error, _)| {
            root == "root-1"
                && id == "A"
                && status == "failed"
                && error.as_deref() == Some("Aborted")
        }));
    });
}

#[test]
fn carries_a_completed_nodes_output_in_its_monitor_task_update() {
    run(async {
        let output = "Generated 23 sprites under Assets/Art/Signposts (provider local).";
        let seen = updates(result("A", NodeStatus::Ok, output)).await;
        assert!(seen.iter().any(|(_, id, status, _, said)| {
            id == "A" && status == "completed" && said.as_deref() == Some(output)
        }));
    });
}

#[test]
fn handles_timeout() {
    run(async {
        let d = dispatcher(slow(10_000.0), config(4.0, 100.0, 3.0));
        let results = dispatch(&d, vec![node("X", "Slow task", "claude", &[])]).await;
        assert_eq!(results[0].status, NodeStatus::Failed);
    });
}

#[test]
fn sizes_the_node_budget_to_the_measured_turn_pace_room_for_30_turns_never_below_the_configured_floor()
 {
    run(async {
        let notices = Log::default();
        let seen = notices.clone();
        let mut settings = config(1.0, 100.0, 3.0);
        settings.turn_pace_ms = Some(Rc::new(|| Some(20.0)));
        let d = dispatcher(
            executor(move |n, _| {
                let notice = n.time_budget_notice.as_ref().map(|t| t.to_string_lossy());
                seen.borrow_mut().push(notice.unwrap_or_default());
                async move {
                    sleep(300.0).await;
                    Ok(ok(&n.id))
                }
            }),
            settings,
        );
        // The floor of 100 ms would end the 300 ms node; 30 turns of 20 ms let it finish.
        let results = dispatch(&d, vec![node("X", "Paced task", "claude", &[])]).await;
        assert_eq!(results[0].status, NodeStatus::Ok);
        assert!(notices.borrow()[0].contains("cancelled after 1 minutes"));

        // A fast pace never lowers the floor.
        let mut settings = config(1.0, 100.0, 3.0);
        settings.turn_pace_ms = Some(Rc::new(|| Some(1.0)));
        let floored = dispatcher(slow(5000.0), settings);
        let second = dispatch(&floored, vec![node("Y", "Stuck task", "claude", &[])]).await;
        assert_eq!(second[0].status, NodeStatus::Failed);
        assert!(out(&second[0]).contains("Node time budget exhausted after 100ms"));
    });
}

#[test]
fn waits_bounded_for_a_timed_out_nodes_run_to_settle_before_returning_the_tasks_lease_is_released_after_dispatch_measured_2026_09_09_10_20_enoent_under_a_running_generate()
 {
    run(async {
        let settled_at = Rc::new(Cell::new(0.0));
        let at = settled_at.clone();
        let d = dispatcher(
            executor(move |n, _| {
                let at = at.clone();
                async move {
                    sleep(400.0).await;
                    at.set(date_now());
                    Ok(ok(&n.id))
                }
            }),
            graced(100.0, 5_000.0),
        );
        let results = dispatch(&d, vec![node("X", "Slow tool", "claude", &[])]).await;
        let returned_at = date_now();
        assert_eq!(results[0].status, NodeStatus::Failed);
        assert!(settled_at.get() > 0.0);
        assert!(returned_at >= settled_at.get());
    });
}

#[test]
fn does_not_wait_forever_for_an_abandoned_node_the_grace_bounds_it() {
    run(async {
        let d = dispatcher(
            executor(|_, _| never::<Result<NodeResult, AppError>>()),
            graced(100.0, 300.0),
        );
        let started_at = date_now();
        let results = dispatch(&d, vec![node("X", "Stuck tool", "claude", &[])]).await;
        assert_eq!(results[0].status, NodeStatus::Failed);
        assert!(date_now() - started_at < 2_000.0);
        assert!(date_now() - started_at >= 300.0);
    });
}

#[test]
fn does_not_retry_a_node_that_hit_its_own_per_node_timeout() {
    run(async {
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        let d = dispatcher(
            executor(move |n, _| {
                counted.set(counted.get() + 1);
                async move {
                    sleep(5000.0).await;
                    Ok(ok(&n.id))
                }
            }),
            graced(100.0, 0.0),
        );
        let started_at = date_now();
        let results = dispatch(&d, vec![node("X", "Stuck task", "claude", &[])]).await;
        let elapsed = date_now() - started_at;
        assert_eq!(calls.get(), 1);
        assert_eq!(results[0].status, NodeStatus::Failed);
        let said = out(&results[0]);
        assert!(said.contains("per-node-timeout"));
        assert!(said.contains("Node time budget exhausted after 100ms"));
        assert!(!said.contains("Tool timeout"));
        assert!(elapsed < 1500.0);
    });
}

#[test]
fn does_not_retry_a_non_transient_node_error() {
    run(async {
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        let d = dispatcher(
            executor(move |_, _| {
                counted.set(counted.get() + 1);
                async {
                    Err(AppError::new(
                        "Compilation failed: syntax error in Player.cs",
                    ))
                }
            }),
            config(1.0, 5000.0, 3.0),
        );
        let results = dispatch(&d, vec![node("X", "Compile", "claude", &[])]).await;
        assert_eq!(calls.get(), 1);
        assert_eq!(results[0].status, NodeStatus::Failed);
        assert!(out(&results[0]).contains("Compilation failed"));
        assert!(out(&results[0]).contains("reason=node-error"));
    });
}

#[test]
fn passes_an_abortable_node_signal_to_the_executor_on_timeout() {
    run(async {
        let observed = Rc::new(Cell::new(false));
        let ran = Log::default();
        let (saw, log) = (observed.clone(), ran.clone());
        let d = dispatcher(
            executor(move |n, signal| {
                log.borrow_mut().push(n.id.clone());
                let saw = saw.clone();
                async move {
                    aborted(&signal).await;
                    saw.set(true);
                    Err(AppError::new("Aborted"))
                }
            }),
            config(1.0, 50.0, 3.0),
        );
        let results = dispatch(&d, vec![node("X", "Slow task", "claude", &[])]).await;
        assert_eq!(results[0].status, NodeStatus::Failed);
        assert!(observed.get());
        assert_eq!(*ran.borrow(), ["X"]);
    });
}

#[test]
fn marks_an_in_flight_node_cancelled_not_failed_on_control_plane_abort() {
    run(async {
        let controller = AbortController::new();
        let d = dispatcher(slow(5000.0), config(4.0, 60000.0, 3.0));
        let cancel = controller.clone();
        set_timeout(50.0, move || cancel.abort(AbortReason::Aborted));
        let nodes = vec![node("X", "Task", "claude", &[])];
        let results = start(d.dispatch(nodes, Some(controller.signal().clone()))).await;
        assert_eq!(results[0].status, NodeStatus::Cancelled);
    });
}

#[test]
fn marks_not_yet_launched_nodes_cancelled_when_the_control_plane_signal_aborts_mid_wave() {
    run(async {
        let controller = AbortController::new();
        let started = Log::default();
        let cancel = controller.clone();
        let answer = move |id: &str| {
            if id == "A" {
                cancel.abort(AbortReason::Aborted);
            }
            ok(id)
        };
        let d = dispatcher(logged(&started, answer), config(1.0, 60000.0, 5.0));
        let nodes = vec![
            node("A", "a", "claude", &[]),
            node("B", "b", "claude", &[]),
            node("C", "c", "claude", &[]),
        ];
        let results = start(d.dispatch(nodes, Some(controller.signal().clone()))).await;
        assert_eq!(of(&results, "B").status, NodeStatus::Cancelled);
        assert_eq!(of(&results, "C").status, NodeStatus::Cancelled);
        assert!(!started.borrow().iter().any(|id| id == "B" || id == "C"));
    });
}

#[test]
fn marks_a_node_waiting_for_a_concurrency_slot_cancelled_when_aborted_mid_wait() {
    run(async {
        let controller = AbortController::new();
        let gate: Task<()> = Task::pending();
        let started = Log::default();
        let (held, log) = (gate.clone(), started.clone());
        let d = dispatcher(
            executor(move |n, _| {
                log.borrow_mut().push(n.id.clone());
                let held = held.clone();
                async move {
                    if n.id == "A" {
                        held.await;
                    }
                    Ok(ok(&n.id))
                }
            }),
            config(1.0, 60000.0, 5.0),
        );
        let nodes = vec![node("A", "a", "claude", &[]), node("B", "b", "claude", &[])];
        let results = start(d.dispatch(nodes, Some(controller.signal().clone())));
        sleep(20.0).await;
        controller.abort(AbortReason::Aborted);
        gate.settle(());
        let results = results.await;
        assert_eq!(of(&results, "B").status, NodeStatus::Cancelled);
        assert!(!started.borrow().iter().any(|id| id == "B"));
    });
}

#[test]
fn skips_dependent_nodes_when_dependency_fails() {
    run(async {
        let answer = |id: &str| {
            if id == "A" {
                result("A", NodeStatus::Failed, "done")
            } else {
                ok(id)
            }
        };
        let d = dispatcher(logged(&Log::default(), answer), config(4.0, 5000.0, 3.0));
        let results = dispatch(
            &d,
            vec![
                node("A", "Fails", "claude", &[]),
                node("B", "Depends on A", "claude", &["A"]),
            ],
        )
        .await;
        assert_eq!(of(&results, "A").status, NodeStatus::Failed);
        assert_eq!(of(&results, "B").status, NodeStatus::Skipped);
    });
}

// a node that ran out of time with work in hand

/// Node A waits for its abort, then settles as `late` says; any other node is ok at once.
fn on_abort(
    executed: &Log,
    pause_ms: f64,
    late: impl Fn(NodeResult) -> NodeResult + 'static,
) -> ExecuteNode {
    let log = executed.clone();
    let late = Rc::new(late);
    executor(move |n, signal| {
        log.borrow_mut().push(n.id.clone());
        let late = late.clone();
        async move {
            if n.id != "A" {
                return Ok(ok(&n.id));
            }
            aborted(&signal).await;
            if pause_ms > 0.0 {
                sleep(pause_ms).await;
            }
            Ok(late(ok(&n.id)))
        }
    })
}

fn batches() -> Vec<TaggedGoalNode> {
    vec![
        node("A", "Batch 1", "claude", &[]),
        node("B", "Batch 2", "claude", &["A"]),
    ]
}

#[test]
fn is_reported_ok_with_timeout_when_the_aborted_run_hands_back_its_artifacts_and_its_dependents_run()
 {
    run(async {
        let executed = Log::default();
        let work = on_abort(&executed, 20.0, |mut r| {
            r.output = js("aborted mid-batch");
            r.artifacts = vec![change("Assets/Art/A.png")];
            r
        });
        let d = dispatcher(work, graced(50.0, 2_000.0));
        let results = dispatch(&d, batches()).await;
        let a = of(&results, "A");
        assert_eq!(a.status, NodeStatus::Ok);
        assert!(out(a).contains("TIME BUDGET EXHAUSTED"));
        assert!(out(a).contains("1 file change(s)"));
        assert_eq!(*executed.borrow(), ["A", "B"]);
        assert_eq!(of(&results, "B").status, NodeStatus::Ok);
    });
}

#[test]
fn stays_failed_and_its_dependents_skipped_when_the_aborted_run_settled_failed_with_files() {
    run(async {
        let executed = Log::default();
        let work = on_abort(&executed, 0.0, |mut r| {
            r.status = NodeStatus::Failed;
            r.output = js("PUBLICATION FAILED: 2 file(s) conflicted");
            r.artifacts = vec![change("Assets/Scripts/Kiln.cs")];
            r
        });
        let d = dispatcher(work, graced(50.0, 2_000.0));
        let results = dispatch(&d, batches()).await;
        let a = of(&results, "A");
        assert_eq!(a.status, NodeStatus::Failed);
        assert!(out(a).contains("Node time budget exhausted after 50ms"));
        assert!(out(a).contains("PUBLICATION FAILED"));
        assert_eq!(a.artifacts.len(), 1);
        assert_eq!(a.terminal_key, Some(TerminalKey::CutShort));
        assert_eq!(*executed.borrow(), ["A"]);
        assert_eq!(of(&results, "B").status, NodeStatus::Skipped);
    });
}

#[test]
fn is_still_failed_and_dependents_skipped_when_the_aborted_run_kept_nothing() {
    run(async {
        let work = on_abort(&Log::default(), 0.0, |mut r| {
            r.status = NodeStatus::Failed;
            r.output = js("aborted while reading");
            r
        });
        let d = dispatcher(work, graced(50.0, 2_000.0));
        let results = dispatch(&d, batches()).await;
        assert_eq!(of(&results, "A").status, NodeStatus::Failed);
        assert_eq!(of(&results, "B").status, NodeStatus::Skipped);
    });
}

// a node the dispatcher settles says how it ended

async fn settled(execute_node: ExecuteNode, settings: DispatcherConfig, task: &str) -> NodeResult {
    let d = dispatcher(execute_node, settings);
    dispatch(&d, vec![node("A", task, "claude", &[])])
        .await
        .remove(0)
}

#[test]
fn work_kept_past_the_time_budget_is_ok_and_was_cut_short_whatever_terminal_the_aborted_run_itself_named()
 {
    run(async {
        let work = on_abort(&Log::default(), 0.0, |mut r| {
            r.terminal_key = Some(TerminalKey::Done);
            r.artifacts = vec![change("Assets/Art/A.png")];
            r
        });
        let a = settled(work, graced(50.0, 2_000.0), "Batch 1").await;
        assert_eq!(a.status, NodeStatus::Ok);
        assert_eq!(a.terminal_key, Some(TerminalKey::CutShort));
    });
}

#[test]
fn a_node_that_ran_out_of_time_with_nothing_kept_was_cut_short() {
    run(async {
        let stuck = executor(|_, _| never::<Result<NodeResult, AppError>>());
        let a = settled(stuck, graced(50.0, 0.0), "Stuck tool").await;
        assert_eq!(a.status, NodeStatus::Failed);
        assert_eq!(a.terminal_key, Some(TerminalKey::CutShort));
    });
}

#[test]
fn a_node_whose_executor_threw_is_an_infrastructure_error_not_the_workers() {
    run(async {
        let threw =
            executor(|_, _| async { Err(AppError::new("bridge exploded: lease root vanished")) });
        let a = settled(threw, config(1.0, 5_000.0, 3.0), "Build").await;
        assert_eq!(a.status, NodeStatus::Failed);
        assert_eq!(a.terminal_key, Some(TerminalKey::Error));
        assert_eq!(a.infrastructure_fault, Some(true));
    });
}
