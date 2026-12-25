//! `goals/tree-shape.test.ts`.

use sb_contracts::goals::tree_shape::*;
use sb_contracts::goals::types::*;

fn tree(nodes: &[(&str, Option<&str>)]) -> GoalTree {
    let map = nodes
        .iter()
        .map(|&(id, parent_id)| {
            let node = GoalNode {
                id: id.into(),
                parent_id: parent_id.map(str::to_owned),
                task: id.into(),
                depends_on: vec![],
                depth: if parent_id.is_none() { 0.0 } else { 1.0 },
                status: GoalStatus::Pending,
                result: None,
                error: None,
                created_at: 0.0,
                updated_at: 0.0,
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            };
            (id.to_owned(), node)
        })
        .collect();
    GoalTree {
        root_id: nodes.first().map_or("root", |n| n.0).into(),
        session_id: "s".into(),
        task_description: "t".into(),
        nodes: map,
        created_at: 0.0,
        plan_summary: None,
    }
}

const ROOT: (&str, Option<&str>) = ("root", None);
const A: (&str, Option<&str>) = ("a", Some("root"));
const B: (&str, Option<&str>) = ("b", Some("root"));

#[test]
fn counts_a_lone_node_as_one_goal() {
    assert_eq!(count_dispatchable_goals(&tree(&[ROOT])), 1);
}

#[test]
fn counts_the_leaves_not_the_scaffolding() {
    assert_eq!(count_dispatchable_goals(&tree(&[ROOT, A, B])), 2);
}

#[test]
fn counts_leaves_at_any_depth() {
    let t = tree(&[ROOT, A, ("a1", Some("a")), ("a2", Some("a")), B]);
    assert_eq!(count_dispatchable_goals(&t), 3);
}

#[test]
fn is_not_with_no_tree_at_all() {
    assert!(!warrants_supervisor(None));
}

#[test]
fn is_not_for_a_tree_the_decomposer_declined_to_split() {
    assert!(!warrants_supervisor(Some(&tree(&[ROOT]))));
}

#[test]
fn is_not_for_a_root_with_a_single_child() {
    let t = tree(&[ROOT, ("only", Some("root"))]);
    assert!(!warrants_supervisor(Some(&t)));
}

#[test]
fn is_as_soon_as_there_are_two_pieces_of_work_to_coordinate() {
    assert!(warrants_supervisor(Some(&tree(&[ROOT, A, B]))));
}
