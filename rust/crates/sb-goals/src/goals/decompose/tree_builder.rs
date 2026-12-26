//! Goal nodes and trees from a plan.

use std::collections::HashMap;

use sb_contracts::goals::types::{
    GoalBlockNode, GoalBlockOutput, GoalNode, GoalStatus, GoalTree, LlmDecompositionOutput,
    build_goal_tree_from_block, generate_goal_node_id,
};
use sb_js::JsString;

/// A node no one has run yet.
pub(super) fn pending_node(
    id: String,
    parent_id: Option<&str>,
    task: &JsString,
    depends_on: Vec<String>,
    depth: f64,
    now: f64,
) -> GoalNode {
    GoalNode {
        id,
        parent_id: parent_id.map(str::to_owned),
        task: task.clone(),
        depends_on,
        depth,
        status: GoalStatus::Pending,
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

/// The fallback tree: the whole task as the one step under the root.
pub(super) fn single_node_tree(
    session_id: &str,
    task: &JsString,
) -> Result<GoalTree, getrandom::Error> {
    let block = GoalBlockOutput {
        is_goal: true,
        estimated_minutes: 0.0,
        nodes: vec![GoalBlockNode {
            id: "1".into(),
            task: task.clone(),
            depends_on: Vec::new(),
        }],
    };
    let summary = JsString::from("Fallback single-step execution");
    build_goal_tree_from_block(&block, session_id, task, Some(&summary))
}

/// The plan's nodes under `parent_id`, the model's ids replaced by goal ids.
pub(super) fn nodes_from_llm(
    output: &LlmDecompositionOutput,
    parent_id: &str,
    parent_depth: f64,
) -> Result<Vec<GoalNode>, getrandom::Error> {
    let now = sb_rt::date_now();
    let mut ids: HashMap<&JsString, String> = HashMap::new();
    for node in &output.nodes {
        ids.insert(&node.id, generate_goal_node_id()?);
    }
    Ok(output
        .nodes
        .iter()
        .filter_map(|node| {
            let id = ids.get(&node.id)?.clone();
            let depends_on = node
                .depends_on
                .iter()
                .filter_map(|d| ids.get(d).cloned())
                .collect();
            Some(pending_node(
                id,
                Some(parent_id),
                &node.task,
                depends_on,
                parent_depth + 1.0,
                now,
            ))
        })
        .collect())
}
