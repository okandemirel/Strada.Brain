//! `goals/tree-shape.ts`: whether a decomposed tree is worth the supervisor.

use std::collections::HashSet;

use crate::goals::types::GoalTree;

/// The goals a tree would dispatch: its leaves.
pub fn count_dispatchable_goals(tree: &GoalTree) -> usize {
    let with_children: HashSet<&str> = tree
        .nodes
        .iter()
        .filter_map(|(_, node)| node.parent_id.as_deref())
        .collect();
    tree.nodes
        .iter()
        .filter(|(id, _)| !with_children.contains(id.as_str()))
        .count()
}

/// Whether the tree describes more than one piece of work.
pub fn warrants_supervisor(tree: Option<&GoalTree>) -> bool {
    tree.is_some_and(|tree| count_dispatchable_goals(tree) > 1)
}
