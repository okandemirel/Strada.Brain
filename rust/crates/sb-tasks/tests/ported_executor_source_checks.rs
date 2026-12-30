//! The five cases of `auto-resume.test.ts` and `node-outcome-summary.test.ts` that read the
//! source of `background-executor.ts`: the same reads of the Rust source.

#![allow(clippy::unwrap_used)]

use sb_tasks::tasks::auto_resume::{AutoResumeAction, AutoResumeState, decide_auto_resume};

const TASK_RUN: &str = include_str!("../src/tasks/background_executor/task_run.rs");
const RECOVERY: &str = include_str!("../src/tasks/background_executor/mission_recovery.rs");

/// What follows the first `anchor`.
fn after(source: &'static str, anchor: &str) -> Option<&'static str> {
    source.split_once(anchor).map(|(_, rest)| rest)
}

/// What stands before the first `anchor`, all of it when there is none.
fn before(source: &'static str, anchor: &str) -> &'static str {
    source.split_once(anchor).map_or(source, |(head, _)| head)
}

/// The text of `autoResumeBlockedGoal`.
fn auto_resume_method() -> &'static str {
    let method = after(RECOVERY, "fn auto_resume_blocked_goal(").unwrap();
    before(method, "\n    }\n")
}

#[test]
fn is_what_the_block_branch_actually_does() {
    let branch = after(TASK_RUN, "if result.partial && root_id.is_none() {");
    assert!(
        branch.is_some(),
        "the partial branch moved; this test is measuring nothing"
    );
    let end = branch.unwrap().split_once("self.auto_resume_blocked_goal(");
    assert!(
        end.is_some(),
        "a partially finished goal still stops for good"
    );
    // A planning-stage outage (no tree ever formed) is a mission-level retry.
    assert!(end.unwrap().0.contains("schedule_mission_keep_alive"));
}

#[test]
fn hands_the_failure_reasons_to_the_replan_not_just_the_fact_of_failure() {
    assert!(auto_resume_method().contains("replan_goal_root(root_id, node_outcomes)"));
    assert!(TASK_RUN.contains("let outcomes = summarise_node_outcomes(&result.node_results);"));
    assert!(TASK_RUN.contains("&outcomes,\n                &result.output,\n            );"));
}

#[test]
fn does_not_spend_a_replay_budget_on_a_replan_or_the_other_way_round() {
    let body = auto_resume_method();
    assert!(body.contains("attempts: state.attempts + if replanning { 0.0 } else { 1.0 },"));
    assert!(body.contains("replans: state.replans + if replanning { 1.0 } else { 0.0 },"));
}

#[test]
fn counts_the_trees_completed_nodes_so_a_second_finished_node_is_progress() {
    let split = RECOVERY.split_once("let decision = decide_auto_resume(");
    assert!(split.is_some());
    let (head, tail) = split.unwrap();
    // The 900 units before the decision and the 200 from it, as the original cuts them.
    let mut earlier: Vec<char> = head.chars().rev().take(900).collect();
    earlier.reverse();
    let block: String = earlier
        .into_iter()
        .chain("let decision = decide_auto_resume(".chars())
        .chain(tail.chars().take(160))
        .collect();
    // The comparison reads the tree, not the dispatch, and the stored baseline is the same
    // number.
    assert!(block.contains("self.completed_node_count(root_id)"));
    assert!(
        block.contains("let progressed = self.completed_node_count(root_id).unwrap_or(succeeded);")
    );
    assert!(block.contains("decide_auto_resume(state, progressed)"));
    let following: String = tail.chars().take(3000).collect();
    assert!(following.contains("previous_succeeded: progressed,"));

    // The rule itself: one more completed node is progress, the same count is not.
    let state = AutoResumeState {
        attempts: 1.0,
        replans: 0.0,
        previous_succeeded: 1.0,
    };
    assert_eq!(
        decide_auto_resume(state, 2.0).action,
        AutoResumeAction::Resume
    );
    assert_eq!(
        decide_auto_resume(state, 1.0).action,
        AutoResumeAction::Replan
    );
}

#[test]
fn is_what_the_settling_log_actually_reports() {
    let split = TASK_RUN.split_once("(\"route\", \"supervisor\".into())");
    assert!(split.is_some());
    let (head, tail) = split.unwrap();
    let call = before(tail, ")?;");
    // The call reports `outcomes`, which is what the function proved above made of the nodes.
    assert!(
        call.contains("\"outcomes\"") && call.contains("outcomes\n"),
        "the settling log still reports a tally with no detail"
    );
    let since = head.rsplit_once("let outcomes = summarise_node_outcomes(&result.node_results);");
    assert!(
        since.is_some_and(|(_, between)| between.chars().count() < 600),
        "the settling log still reports a tally with no detail"
    );
}
