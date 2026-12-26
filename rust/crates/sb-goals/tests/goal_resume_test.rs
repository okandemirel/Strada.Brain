//! `goals/goal-resume.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree, ReviewStatus};
use sb_goals::goals::goal_resume::{
    detect_interrupted_trees, format_resume_prompt, is_tree_stale, prepare_tree_for_resume,
    prepare_tree_for_retry,
};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;
use support::kit::{after, goal, goal_tree};

use GoalStatus::{Completed, Executing, Failed, Pending, Skipped};

const HOUR: f64 = 60.0 * 60.0 * 1000.0;

fn root(status: GoalStatus) -> GoalNode {
    goal("root", None, "Root", 0.0, status)
}

fn child(id: &str, task: &str, status: GoalStatus) -> GoalNode {
    goal(id, Some("root"), task, 1.0, status)
}

fn tree(nodes: Vec<GoalNode>) -> GoalTree {
    goal_tree("root", "Test tree", nodes)
}

fn node<'a>(tree: &'a GoalTree, id: &str) -> &'a GoalNode {
    tree.nodes.get(id).unwrap()
}

#[test]
fn delegates_to_goal_storage_get_interrupted_trees() {
    let temp = TempDir::new().unwrap();
    let mut storage = GoalStorage::new(Db::spawn().unwrap(), format!("{}/goals.db", temp.path()))
        .with_strada_home(temp.path().to_string());
    storage.initialize().unwrap();
    let mut root = root(Executing);
    root.retry_count = Some(0.0);
    root.redecomposition_count = Some(0.0);
    root.review_status = Some(ReviewStatus::None);
    root.review_iterations = Some(0.0);
    let stored = tree(vec![root]);
    storage.upsert_tree(&stored, Some("executing")).unwrap();

    assert_eq!(detect_interrupted_trees(&storage).unwrap(), vec![stored]);
    storage.close().unwrap();
}

fn resumed(a: GoalNode) -> GoalTree {
    prepare_tree_for_resume(&tree(vec![root(Executing), a]))
}

#[test]
fn resets_executing_nodes_to_pending() {
    let mut a = child("a", "A", Executing);
    a.started_at = Some(1000.0);
    let resumed = resumed(a);
    assert_eq!(node(&resumed, "a").status, Pending);
    assert_eq!(node(&resumed, "root").status, Pending);
}

#[test]
fn preserves_completed_nodes_unchanged() {
    let mut a = child("a", "A", Completed);
    a.result = Some("Done".into());
    let resumed = resumed(a);
    assert_eq!(node(&resumed, "a").status, Completed);
    assert_eq!(node(&resumed, "a").result, Some("Done".into()));
}

#[test]
fn preserves_failed_nodes_unchanged() {
    let mut a = child("a", "A", Failed);
    a.error = Some("Something went wrong".into());
    let resumed = resumed(a);
    assert_eq!(node(&resumed, "a").status, Failed);
    assert_eq!(
        node(&resumed, "a").error,
        Some("Something went wrong".into())
    );
}

#[test]
fn preserves_pending_nodes_unchanged() {
    let resumed = resumed(child("a", "A", Pending));
    assert_eq!(node(&resumed, "a").status, Pending);
}

#[test]
fn clears_started_at_and_completed_at_on_reset_nodes() {
    let mut a = child("a", "A", Executing);
    a.started_at = Some(12345.0);
    a.completed_at = Some(67890.0);
    let resumed = resumed(a);
    assert_eq!(node(&resumed, "a").started_at, None);
    assert_eq!(node(&resumed, "a").completed_at, None);
}

#[test]
fn resets_a_failed_node_and_its_dependency_descendants_to_pending() {
    let mut failed = child("failed", "Fix bug", Failed);
    failed.error = Some("boom".into());
    failed.review_status = Some(ReviewStatus::ReviewStuck);
    let dependent = after(child("dependent", "Verify", Skipped), &["failed"]);

    let retried = prepare_tree_for_retry(
        &tree(vec![root(Pending), failed, dependent]),
        Some("failed"),
    );

    assert_eq!(node(&retried, "failed").status, Pending);
    assert_eq!(node(&retried, "failed").error, None);
    assert_eq!(
        node(&retried, "failed").review_status,
        Some(ReviewStatus::None)
    );
    assert_eq!(node(&retried, "dependent").status, Pending);
}

#[test]
fn preserves_completed_nodes_when_retrying_the_full_tree() {
    let mut completed = child("completed", "Already done", Completed);
    completed.result = Some("kept".into());
    let mut failed = child("failed", "Need retry", Failed);
    failed.error = Some("boom".into());

    let retried = prepare_tree_for_retry(&tree(vec![root(Pending), completed, failed]), None);

    assert_eq!(node(&retried, "completed").status, Completed);
    assert_eq!(node(&retried, "completed").result, Some("kept".into()));
    assert_eq!(node(&retried, "failed").status, Pending);
}

/// A tree whose only node was last touched `ago` milliseconds back.
fn aged(task: &str, status: GoalStatus, ago: f64) -> GoalTree {
    let mut root = goal("root", None, task, 0.0, status);
    let at = sb_rt::date_now() - ago;
    root.created_at = at;
    root.updated_at = at;
    let mut tree = goal_tree("root", task, vec![root]);
    tree.created_at = at;
    tree
}

#[test]
fn returns_true_for_trees_with_latest_update_24_hours_ago() {
    assert!(is_tree_stale(&aged("Root", Pending, 25.0 * HOUR)));
}

#[test]
fn returns_false_for_recent_trees() {
    let mut tree = aged("Root", Pending, 1000.0);
    tree.created_at = sb_rt::date_now();
    assert!(!is_tree_stale(&tree));
}

fn prompt(trees: &[GoalTree]) -> String {
    format_resume_prompt(trees).unwrap().to_string_lossy()
}

#[test]
fn renders_tree_with_progress_bar_and_resume_discard_options_for_single_tree() {
    let tree = goal_tree(
        "root",
        "Build app",
        vec![
            goal("root", None, "Build app", 0.0, Executing),
            child("a", "Setup DB", Completed),
            child("b", "Write API", Executing),
        ],
    );
    let prompt = prompt(&[tree]);
    assert!(prompt.contains("Found 1 interrupted goal tree:"));
    assert!(prompt.contains("Build app"));
    assert!(prompt.contains("Resume"));
    assert!(prompt.contains("Discard"));
}

#[test]
fn shows_staleness_warning_for_old_trees() {
    let prompt = prompt(&[aged("Old task", Executing, 25.0 * HOUR)]);
    assert!(prompt.contains("over 24 hours old"));
    assert!(prompt.contains("discard"));
}

#[test]
fn handles_multiple_trees_with_numbered_options() {
    let trees: Vec<GoalTree> = (1..=2)
        .map(|i| aged(&format!("Task {i}"), Executing, 0.0))
        .collect();
    let prompt = prompt(&trees);
    assert!(prompt.contains("Found 2 interrupted goal trees:"));
    assert!(prompt.contains("Resume all"));
    assert!(prompt.contains("Resume #N"));
    assert!(prompt.contains("Discard all"));
}

#[test]
fn returns_empty_string_for_no_trees() {
    assert_eq!(prompt(&[]), "");
}
