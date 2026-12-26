//! `goals/goal-renderer.test.ts`.

#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_goals::goals::goal_renderer::{GoalRendererOptions, render_goal_tree, summarize_tree};
use support::kit::{after, goal, goal_tree};

use GoalStatus::{Completed, Executing, Failed, Pending, Skipped};

fn root(task: &str, status: GoalStatus) -> GoalNode {
    goal("root", None, task, 0.0, status)
}

fn child(id: &str, task: &str, status: GoalStatus) -> GoalNode {
    goal(id, Some("root"), task, 1.0, status)
}

fn tree(nodes: Vec<GoalNode>) -> GoalTree {
    let task = nodes[0].task.to_string_lossy();
    goal_tree("root", &task, nodes)
}

fn render(tree: &GoalTree) -> String {
    render_goal_tree(tree, None).unwrap().to_string_lossy()
}

fn annotated(tree: &GoalTree, annotate: bool) -> String {
    let options = GoalRendererOptions {
        annotate_parallelizable: annotate,
        ..GoalRendererOptions::default()
    };
    render_goal_tree(tree, Some(&options))
        .unwrap()
        .to_string_lossy()
}

/// `\d+\/\d+ \(\d+%\)`.
fn has_progress_bar(text: &str) -> bool {
    sb_js::jsre::RegExp::from_str(r"\d+\/\d+ \(\d+%\)", "")
        .unwrap()
        .exec(&text.encode_utf16().collect::<Vec<_>>())
        .is_some()
}

#[test]
fn produces_ascii_tree_with_status_icons_for_a_simple_tree() {
    let result = render(&tree(vec![
        root("Build auth system", Executing),
        child("s1", "Setup database", Completed),
        child("s2", "Create middleware", Pending),
    ]));
    assert!(result.contains("[~] Build auth system"));
    assert!(result.contains("[x] Setup database"));
    assert!(result.contains("[ ] Create middleware"));
}

#[test]
fn status_icons_are_correct_for_all_statuses() {
    let result = render(&tree(vec![
        root("Root", Pending),
        child("s1", "Pending task", Pending),
        child("s2", "Executing task", Executing),
        child("s3", "Completed task", Completed),
        child("s4", "Failed task", Failed),
        child("s5", "Skipped task", Skipped),
    ]));
    for line in [
        "[ ] Pending task",
        "[~] Executing task",
        "[x] Completed task",
        "[!] Failed task",
        "[-] Skipped task",
    ] {
        assert!(result.contains(line), "{line}");
    }
}

#[test]
fn tree_rendering_shows_hierarchy_with_indentation_box_drawing_chars() {
    let result = render(&tree(vec![
        root("Root task", Executing),
        child("s1", "First child", Completed),
        child("s2", "Second child", Pending),
    ]));
    assert!(result.contains("+--"));
    assert!(result.contains("\\--"));
}

#[test]
fn large_trees_3000_chars_rendered_are_truncated_with_summary() {
    let mut nodes = vec![root(
        "Large root task with a long description to help fill up chars",
        Executing,
    )];
    nodes.extend((0..60).map(|i| {
        child(
            &format!("s{i}"),
            &format!(
                "Sub-goal number {i}: perform an extensive operation with lots of descriptive text padding"
            ),
            Pending,
        )
    }));
    let result = render_goal_tree(&tree(nodes), None).unwrap();
    assert!(result.len() <= 3200);
    assert!(result.to_string_lossy().contains("/api/goals"));
}

#[test]
fn single_node_tree_root_only_renders_without_children_or_progress_bar() {
    let result = render(&tree(vec![root("Simple task", Pending)]));
    assert!(result.contains("[ ] Simple task"));
    assert!(!result.contains("+--"));
    assert!(!result.contains("\\--"));
    assert!(!result.contains("[#"));
    assert!(!result.contains("[."));
}

#[test]
fn deep_tree_3_levels_renders_with_proper_nesting() {
    let result = render(&tree(vec![
        root("Root task", Executing),
        child("s1", "Level 1 child", Executing),
        goal("s1a", Some("s1"), "Level 2 grandchild A", 2.0, Completed),
        goal("s1b", Some("s1"), "Level 2 grandchild B", 2.0, Pending),
        child("s2", "Level 1 sibling", Pending),
    ]));
    for task in [
        "Root task",
        "Level 1 child",
        "Level 2 grandchild A",
        "Level 2 grandchild B",
        "Level 1 sibling",
    ] {
        assert!(result.contains(task), "{task}");
    }
    let grandchild = result
        .split('\n')
        .find(|l| l.contains("Level 2 grandchild A"))
        .unwrap();
    let child = result
        .split('\n')
        .find(|l| l.contains("Level 1 child") && !l.contains("Level 2"))
        .unwrap();
    assert!(grandchild.find('[').unwrap() > child.find('[').unwrap());
}

#[test]
fn includes_progress_bar_for_trees_with_sub_goals() {
    let result = render(&tree(vec![
        root("Build system", Executing),
        child("s1", "Step one", Completed),
        child("s2", "Step two", Pending),
        child("s3", "Step three", Pending),
    ]));
    assert!(result.contains("1/3"));
    assert!(result.contains("33%"));
}

#[test]
fn excludes_progress_bar_for_root_only_trees() {
    let result = render(&tree(vec![root("Solo task", Pending)]));
    assert!(!has_progress_bar(&result));
}

#[test]
fn shows_duration_for_completed_nodes_with_timing() {
    let now = sb_rt::date_now();
    let timed = |id: &str, task: &str, ms: f64| {
        let mut node = child(id, task, Completed);
        node.started_at = Some(now - ms);
        node.completed_at = Some(now);
        node
    };
    let result = render(&tree(vec![
        root("Main task", Executing),
        timed("s1", "Fast step", 500.0),
        timed("s2", "Slow step", 2300.0),
    ]));
    assert!(result.contains("(500ms)"));
    assert!(result.contains("(2.3s)"));
}

#[test]
fn shows_braille_spinner_for_executing_nodes() {
    let result = render(&tree(vec![
        root("Main task", Executing),
        child("s1", "Running step", Executing),
    ]));
    let after = result.split("[~] Running step ").nth(1).unwrap();
    assert!(matches!(
        after.chars().next(),
        Some('\u{2800}'..='\u{28FF}')
    ));
}

fn parallel_nodes() -> Vec<GoalNode> {
    vec![
        root("Main task", Executing),
        after(child("s1", "Independent A", Pending), &["root"]),
        after(child("s2", "Independent B", Pending), &["root"]),
    ]
}

#[test]
fn with_annotate_parallelizable_true_marks_parallelizable_pending_nodes() {
    let mut nodes = parallel_nodes();
    nodes.push(after(child("s3", "Depends on A", Pending), &["s1"]));
    let result = annotated(&tree(nodes), true);
    assert!(result.contains("Independent A (parallelizable)"));
    assert!(result.contains("Independent B (parallelizable)"));
    assert!(!result.contains("Depends on A (parallelizable)"));
}

#[test]
fn with_annotate_parallelizable_false_or_omitted_does_not_annotate() {
    let tree = tree(parallel_nodes());
    assert!(!render(&tree).contains("(parallelizable)"));
    assert!(!annotated(&tree, false).contains("(parallelizable)"));
}

#[test]
fn returns_correct_summary_format_with_multiple_statuses() {
    let summary = summarize_tree(&tree(vec![
        root("Root", Executing),
        child("s1", "Done", Completed),
        child("s2", "Running", Executing),
        child("s3", "Waiting", Pending),
        child("s4", "Broken", Failed),
    ]));
    for part in [
        "4 sub-goals",
        "1 complete",
        "1 running",
        "1 pending",
        "1 failed",
    ] {
        assert!(summary.contains(part), "{part}");
    }
}

#[test]
fn omits_zero_count_statuses_from_the_summary_string() {
    let summary = summarize_tree(&tree(vec![
        root("Root", Executing),
        child("s1", "Done", Completed),
        child("s2", "Also done", Completed),
    ]));
    assert!(summary.contains("2 sub-goals"));
    assert!(summary.contains("2 complete"));
    assert!(!summary.contains("running"));
    assert!(!summary.contains("pending"));
    assert!(!summary.contains("failed"));
}
