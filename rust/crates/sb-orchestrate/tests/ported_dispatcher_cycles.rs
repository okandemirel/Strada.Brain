//! `src/supervisor/supervisor-dispatcher.test.ts`.
#![allow(clippy::unwrap_used)]

mod sup1_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::config::subsystem_config_types::{VerificationConfig, VerificationMode};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_goals::supervisor::supervisor_types::TaggedGoalNode;
use sb_orchestrate::supervisor::result_aggregator::ResultAggregator;
use sb_orchestrate::supervisor::supervisor_dispatcher::SupervisorDispatcher;
use sb_rt::common::asking_a_person::while_asking_a_person;
use sb_rt::{sleep, start};
use sup1_support::*;

fn node(id: &str, deps: &[&str]) -> TaggedGoalNode {
    tagged(id, &format!("task {id}"), "mock", deps)
}

fn plain() -> Rc<SupervisorDispatcher> {
    dispatcher(
        executor(|n, _| async move { Ok(ok(&n.id)) }),
        config(2.0, 5_000.0, 5.0),
    )
}

fn cyclic() -> Vec<TaggedGoalNode> {
    vec![node("a", &["b"]), node("b", &["a"]), node("c", &[])]
}

fn x_y() -> Vec<TaggedGoalNode> {
    vec![node("x", &["y"]), node("y", &["x"])]
}

fn ids(nodes: &[TaggedGoalNode]) -> Vec<String> {
    nodes.iter().map(|n| n.id.clone()).collect()
}

fn says_cycle(text: &str) -> bool {
    text.to_lowercase().contains("dependency cycle")
}

// dependency cycles are not silent

#[test]
fn compute_waves_drops_cyclic_nodes_documented_behaviour() {
    run(async {
        let waves = plain().compute_waves(&cyclic());
        let scheduled: Vec<TaggedGoalNode> = waves.into_iter().flatten().collect();
        assert_eq!(ids(&scheduled), ["c"]);
    });
}

#[test]
fn find_unschedulable_nodes_reports_exactly_the_nodes_left_out() {
    run(async {
        let d = plain();
        let nodes = cyclic();
        let waves = d.compute_waves(&nodes);
        let mut stuck = ids(&d.find_unschedulable_nodes(&nodes, &waves));
        stuck.sort();
        assert_eq!(stuck, ["a", "b"]);
    });
}

#[test]
fn returns_a_failed_result_for_every_unschedulable_node() {
    run(async {
        let results = dispatch(&plain(), cyclic()).await;
        assert_eq!(sorted_ids(&results), ["a", "b", "c"]);
        assert_eq!(of(&results, "c").status, NodeStatus::Ok);
        assert_eq!(of(&results, "a").status, NodeStatus::Failed);
        assert_eq!(of(&results, "b").status, NodeStatus::Failed);
        assert!(says_cycle(&out(of(&results, "a"))));
        // A cycle is a planning defect, not a question.
        assert_eq!(of(&results, "a").blocked_reason, None);
    });
}

#[test]
fn a_fully_cyclic_goal_aggregates_as_a_plain_failure_not_as_blocked_on_a_question() {
    run(async {
        let results = dispatch(&plain(), x_y()).await;
        let aggregator = ResultAggregator::new(
            VerificationConfig {
                mode: VerificationMode::Disabled,
                sampling_rate: 0.0,
                prefer_different_provider: true,
                max_verification_cost: 0.0,
            },
            None,
            None,
        );
        let verdict = aggregator.synthesize(results, None);
        assert!(!verdict.success);
        assert!(!verdict.partial);
        assert_eq!(verdict.blocked as i64, 0);
        assert_eq!(verdict.failed as i64, 2);
        assert!(says_cycle(&verdict.output.to_string_lossy()));
    });
}

#[test]
fn a_fully_cyclic_goal_yields_no_successes_at_all() {
    run(async {
        let results = dispatch(&plain(), x_y()).await;
        assert_eq!(results.len(), 2);
        assert!(results.iter().all(|r| r.status == NodeStatus::Failed));
    });
}

#[test]
fn an_acyclic_goal_is_unaffected() {
    run(async {
        let executed: Rc<RefCell<Vec<String>>> = Rc::default();
        let log = executed.clone();
        let d = dispatcher(
            executor(move |n, _| {
                log.borrow_mut().push(n.id.clone());
                async move { Ok(ok(&n.id)) }
            }),
            config(2.0, 5_000.0, 5.0),
        );
        let results = dispatch(
            &d,
            vec![node("a", &[]), node("b", &["a"]), node("c", &["b"])],
        )
        .await;
        assert_eq!(*executed.borrow(), ["a", "b", "c"]);
        assert!(results.iter().all(|r| r.status == NodeStatus::Ok));
        assert_eq!(results.len(), 3);
    });
}

#[test]
fn does_not_fabricate_results_when_nothing_is_cyclic() {
    run(async {
        let results = dispatch(&plain(), vec![node("solo", &[])]).await;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].status, NodeStatus::Ok);
    });
}

// a node's time budget and a question to the person

async fn run_one(question_ms: f64, then_ms: f64) -> NodeResult {
    let mut settings = config(1.0, 300.0, 5.0);
    settings.abandon_grace_ms = Some(10.0);
    let d = dispatcher(
        executor(move |n, _| async move {
            start(while_asking_a_person(move || async move {
                sleep(question_ms).await;
            }))
            .await;
            sleep(then_ms).await;
            Ok(ok(&n.id))
        }),
        settings,
    );
    dispatch(&d, vec![node("a", &[])]).await.remove(0)
}

#[test]
fn does_not_run_while_the_node_waits_for_an_answer_adr_017() {
    run(async {
        let result = run_one(900.0, 0.0).await;
        assert_eq!(result.status, NodeStatus::Ok);
        assert_eq!(out(&result), "done");
    });
}

#[test]
fn still_ends_a_node_that_is_not_waiting_for_anybody() {
    run(async {
        let result = run_one(10.0, 900.0).await;
        assert!(
            out(&result)
                .to_lowercase()
                .contains("time budget exhausted")
        );
    });
}
