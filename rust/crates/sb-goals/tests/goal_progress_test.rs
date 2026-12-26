//! `goals/goal-progress.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::goals::tree_shape::count_dispatchable_goals;
use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_goals::goals::goal_feedback::build_goal_narrative_feedback;
use sb_goals::goals::goal_progress::{ProgressInfo, calculate_progress, render_progress_bar};
use support::kit::{after, goal, goal_tree};

use GoalStatus::{Completed, Executing, Failed, Pending, Skipped};

fn progress(completed: f64, total: f64, percentage: f64) -> ProgressInfo {
    ProgressInfo {
        completed,
        total,
        percentage,
    }
}

/// A root with one child per status.
fn flat(root: GoalStatus, children: &[GoalStatus]) -> GoalTree {
    let mut nodes = vec![goal("root", None, "Root", 0.0, root)];
    nodes.extend(children.iter().enumerate().map(|(i, &status)| {
        goal(
            &format!("c{i}"),
            Some("root"),
            &format!("Child {i}"),
            1.0,
            status,
        )
    }));
    goal_tree("root", "Test tree", nodes)
}

#[test]
fn returns_correct_counts_for_tree_with_3_5_non_root_nodes_completed() {
    let tree = flat(
        Executing,
        &[Completed, Completed, Completed, Pending, Pending],
    );
    assert_eq!(calculate_progress(&tree), progress(3.0, 5.0, 60.0));
}

#[test]
fn returns_completed_0_total_0_percentage_0_for_root_only_tree() {
    assert_eq!(
        calculate_progress(&flat(Pending, &[])),
        progress(0.0, 0.0, 0.0)
    );
}

#[test]
fn excludes_root_node_even_when_it_is_completed() {
    assert_eq!(
        calculate_progress(&flat(Completed, &[Pending])),
        progress(0.0, 1.0, 0.0)
    );
}

#[test]
fn counts_only_completed_status_not_executing_failed_etc() {
    let tree = flat(Pending, &[Completed, Executing, Failed, Skipped, Pending]);
    assert_eq!(calculate_progress(&tree), progress(1.0, 5.0, 20.0));
}

/// root → A{A1, A2}, B.
fn scaffolded(a1: GoalStatus, a2: GoalStatus, b: GoalStatus) -> GoalTree {
    let at = |mut node: sb_contracts::goals::types::GoalNode, created_at: f64| {
        node.created_at = created_at;
        node
    };
    goal_tree(
        "root",
        "Test tree",
        vec![
            at(goal("root", None, "Root", 0.0, Pending), 1000.0),
            at(goal("a", Some("root"), "task A", 1.0, Pending), 1001.0),
            at(goal("a1", Some("a"), "task A1", 2.0, a1), 1002.0),
            at(
                after(goal("a2", Some("a"), "task A2", 2.0, a2), &["a1"]),
                1003.0,
            ),
            at(
                after(goal("b", Some("root"), "task B", 1.0, b), &["a"]),
                1004.0,
            ),
        ],
    )
}

fn narrative(tree: &GoalTree) -> (String, Vec<String>) {
    let feedback = build_goal_narrative_feedback(tree, Some(&"Build the game".into())).unwrap();
    (
        feedback.narrative.to_string_lossy(),
        feedback
            .focus_tasks
            .iter()
            .map(sb_js::JsString::to_string_lossy)
            .collect(),
    )
}

#[test]
fn a_fully_executed_plan_is_100_as_many_steps_as_were_dispatched() {
    let tree = scaffolded(Completed, Completed, Completed);
    let dispatched = count_dispatchable_goals(&tree) as f64;
    assert_eq!(calculate_progress(&tree), progress(3.0, dispatched, 100.0));
}

#[test]
fn a_partly_executed_plan_counts_only_its_leaves() {
    let tree = scaffolded(Completed, Pending, Pending);
    assert_eq!(calculate_progress(&tree), progress(1.0, 3.0, 33.0));
}

#[test]
fn the_narrative_closes_out_a_finished_plan_instead_of_focusing_on_the_never_dispatched_parent() {
    let (text, _) = narrative(&scaffolded(Completed, Completed, Completed));
    assert!(text.contains("Stage: closeout"));
    assert!(text.contains("3/3"));
    assert!(!text.contains("\"task A\""));
}

#[test]
fn the_focus_is_the_next_leaf_and_a_step_that_waits_on_a_scaffolding_parent_is_ready_once_its_leaves_are_done()
 {
    let (_, midway) = narrative(&scaffolded(Completed, Pending, Pending));
    assert_eq!(midway.first().map(String::as_str), Some("task A2"));
    assert!(!midway.iter().any(|t| t == "task A"));

    let (_, a_done) = narrative(&scaffolded(Completed, Completed, Pending));
    assert_eq!(a_done, ["task B"]);
}

fn bar(completed: f64, total: f64) -> String {
    render_progress_bar(completed, total, 10.0).unwrap()
}

#[test]
fn renders_3_5_60_for_3_of_5() {
    assert_eq!(bar(3.0, 5.0), "[######....] 3/5 (60%)");
}

#[test]
fn renders_0_0_0_for_0_of_0() {
    assert_eq!(bar(0.0, 0.0), "[..........] 0/0 (0%)");
}

#[test]
fn renders_5_5_100_for_5_of_5() {
    assert_eq!(bar(5.0, 5.0), "[##########] 5/5 (100%)");
}

#[test]
fn renders_0_5_0_for_0_of_5() {
    assert_eq!(bar(0.0, 5.0), "[..........] 0/5 (0%)");
}
