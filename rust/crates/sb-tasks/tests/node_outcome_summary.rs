//! `src/tasks/node-outcome-summary.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_tasks::tasks::node_outcome_summary::summarise_node_outcomes;

fn node(id: &str, status: NodeStatus) -> NodeResult {
    NodeResult {
        node_id: id.to_owned(),
        status,
        output: "".into(),
        blocked_reason: None,
        artifacts: Vec::new(),
        tool_results: Vec::new(),
        provider: "opencode".to_owned(),
        model: "ox-alpha-free".to_owned(),
        cost: 0.0,
        duration: 0.0,
        terminal_key: None,
        infrastructure_fault: None,
    }
}

fn failed(id: &str, output: &str) -> NodeResult {
    NodeResult {
        output: output.into(),
        ..node(id, NodeStatus::Failed)
    }
}

fn blocked(id: &str, reason: &str) -> NodeResult {
    NodeResult {
        blocked_reason: Some(reason.into()),
        ..node(id, NodeStatus::Failed)
    }
}

fn lines(nodes: &[NodeResult]) -> Vec<String> {
    summarise_node_outcomes(nodes)
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn names_every_node_that_did_not_succeed() {
    let lines = lines(&[
        node("n1", NodeStatus::Ok),
        failed("n2", "CS0246: type not found"),
        node("n3", NodeStatus::Skipped),
    ])
    .join(" ");

    assert!(lines.contains("n2"));
    assert!(lines.contains("n3"));
}

#[test]
fn carries_the_reason_not_just_the_verdict() {
    let lines = lines(&[blocked("n2", "needs a decision about invoice rounding")]);

    assert!(lines[0].contains("needs a decision about invoice rounding"));
}

#[test]
fn falls_back_to_the_nodes_own_output_when_there_is_no_blocked_reason() {
    let lines = lines(&[failed("n2", "line one\nthe error is here")]);

    assert!(lines[0].contains("the error is here"));
}

#[test]
fn calls_a_node_that_stopped_to_ask_a_question_blocked_not_failed() {
    let lines = lines(&[
        blocked("n2", "which tax rounding rule applies?"),
        failed("n3", "CS0246"),
    ]);

    assert!(lines[0].contains("blocked"));
    assert!(!lines[0].contains("failed"));
    assert!(lines[1].contains("failed"));
}

#[test]
fn says_which_provider_produced_the_failure() {
    let lines = lines(&[NodeResult {
        provider: "kimi".to_owned(),
        ..failed("n2", "403")
    }]);

    assert!(lines[0].contains("kimi"));
}

#[test]
fn stays_quiet_when_every_node_succeeded() {
    assert!(lines(&[node("n1", NodeStatus::Ok), node("n1", NodeStatus::Ok)]).is_empty());
}

#[test]
fn does_not_let_one_enormous_output_flood_the_log() {
    let lines = summarise_node_outcomes(&[failed("n2", &"x".repeat(5000))]);

    assert!(lines.first().unwrap().len() < 400);
}
