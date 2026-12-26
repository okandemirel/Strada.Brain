//! `goals/goal-resume.ts`: the trees a stopped process left half done, made ready to run again.

use std::collections::HashSet;

use sb_contracts::goals::types::{
    GoalNode, GoalNodeId, GoalNodes, GoalStatus, GoalTree, ReviewStatus,
};
use sb_js::{JsError, JsString};

use crate::goals::goal_progress::{BAR_WIDTH, calculate_progress, render_progress_bar};
use crate::goals::goal_renderer::render_goal_tree;
use crate::goals::goal_storage::{GoalStorage, StorageError};
use crate::text::{self, js};

const STALENESS_THRESHOLD_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// The trees that were mid-execution when the process stopped.
pub fn detect_interrupted_trees(storage: &GoalStorage) -> Result<Vec<GoalTree>, StorageError> {
    storage.get_interrupted_trees()
}

fn with_nodes(tree: &GoalTree, node: impl Fn(&GoalNodeId, &GoalNode) -> GoalNode) -> GoalTree {
    GoalTree {
        nodes: tree
            .nodes
            .iter()
            .map(|(id, n)| (id.clone(), node(id, n)))
            .collect::<GoalNodes>(),
        ..tree.clone()
    }
}

/// `executing` nodes are `pending` again.
pub fn prepare_tree_for_resume(tree: &GoalTree) -> GoalTree {
    with_nodes(tree, |_, node| {
        if node.status != GoalStatus::Executing {
            return node.clone();
        }
        GoalNode {
            status: GoalStatus::Pending,
            started_at: None,
            completed_at: None,
            updated_at: sb_rt::date_now(),
            ..node.clone()
        }
    })
}

fn reset_for_replay(node: &GoalNode) -> GoalNode {
    GoalNode {
        status: GoalStatus::Pending,
        result: None,
        error: None,
        started_at: None,
        completed_at: None,
        updated_at: sb_rt::date_now(),
        review_status: Some(ReviewStatus::None),
        review_iterations: Some(0.0),
        ..node.clone()
    }
}

fn retry_target_ids(tree: &GoalTree, node_id: Option<&str>) -> HashSet<GoalNodeId> {
    let Some(node_id) = node_id else {
        return tree
            .nodes
            .iter()
            .map(|(_, node)| node)
            .filter(|n| n.id != tree.root_id && n.status != GoalStatus::Completed)
            .map(|n| n.id.clone())
            .collect();
    };

    let mut targets = HashSet::from([node_id.to_owned()]);
    let mut changed = true;
    while changed {
        changed = false;
        for (_, node) in tree.nodes.iter() {
            if targets.contains(&node.id) {
                continue;
            }
            let depends = node.depends_on.iter().any(|d| targets.contains(d));
            let child = node
                .parent_id
                .as_ref()
                .is_some_and(|p| !p.is_empty() && targets.contains(p));
            if depends || child {
                targets.insert(node.id.clone());
                changed = true;
            }
        }
    }
    targets.remove(&tree.root_id);
    targets
}

/// Completed nodes stay; the rest, or the branch under `node_id`, is `pending` again.
pub fn prepare_tree_for_retry(tree: &GoalTree, node_id: Option<&str>) -> GoalTree {
    // An empty id is no id.
    let node_id = node_id.filter(|id| !id.is_empty());
    let targets = retry_target_ids(tree, node_id);
    with_nodes(tree, |id, node| {
        let kept = *id == tree.root_id
            || !targets.contains(id)
            || (node.status == GoalStatus::Completed && node_id.is_none());
        if kept {
            node.clone()
        } else {
            reset_for_replay(node)
        }
    })
}

/// Not updated for more than a day.
pub fn is_tree_stale(tree: &GoalTree) -> bool {
    let latest = tree
        .nodes
        .iter()
        .fold(tree.created_at, |latest, (_, node)| {
            if node.updated_at > latest {
                node.updated_at
            } else {
                latest
            }
        });
    sb_rt::date_now() - latest > STALENESS_THRESHOLD_MS
}

/// Every interrupted tree with its progress, and how to answer.
pub fn format_resume_prompt(trees: &[GoalTree]) -> Result<JsString, JsError> {
    if trees.is_empty() {
        return Ok(JsString::new());
    }

    let mut lines = vec![
        js!(
            "Found ",
            trees.len(),
            " interrupted goal tree",
            if trees.len() > 1 { "s" } else { "" },
            ":"
        ),
        JsString::new(),
    ];

    for (i, tree) in trees.iter().enumerate() {
        let prepared = prepare_tree_for_resume(tree);
        let progress = calculate_progress(&prepared);
        let stale = is_tree_stale(tree);

        lines.push(js!("--- Tree ", i + 1, ": ", tree.task_description, " ---"));
        lines.push(render_progress_bar(progress.completed, progress.total, BAR_WIDTH)?.into());
        lines.push(render_goal_tree(&prepared, None)?);
        if stale {
            lines.push("(This tree is over 24 hours old -- consider discarding)".into());
        }
        lines.push(JsString::new());
    }

    lines.push(
        if trees.len() == 1 {
            "Reply \"Resume\" to continue or \"Discard\" to abandon."
        } else {
            "Reply \"Resume all\", \"Resume #N\", or \"Discard all\"."
        }
        .into(),
    );

    Ok(text::join(&lines, "\n"))
}
