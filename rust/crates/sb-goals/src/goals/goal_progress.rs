//! `goals/goal-progress.ts`: the share of a tree's work nodes that are done, and its bar.

use std::collections::HashSet;

use sb_contracts::goals::types::{GoalNodeId, GoalStatus, GoalTree};
use sb_js::{ErrorKind, JsError, number};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProgressInfo {
    pub completed: f64,
    pub total: f64,
    pub percentage: f64,
}

/// The nodes whose children carry their work.
pub fn scaffolding_node_ids(tree: &GoalTree) -> HashSet<GoalNodeId> {
    tree.nodes
        .iter()
        .filter_map(|(_, node)| node.parent_id.as_ref())
        .filter(|parent| tree.nodes.get(parent).is_some())
        .cloned()
        .collect()
}

/// Progress across the leaf nodes: completed / total.
pub fn calculate_progress(tree: &GoalTree) -> ProgressInfo {
    let scaffolding = scaffolding_node_ids(tree);
    let mut completed = 0.0;
    let mut total = 0.0;
    for (id, node) in tree.nodes.iter() {
        if *id == tree.root_id || scaffolding.contains(id) {
            continue;
        }
        total += 1.0;
        if node.status == GoalStatus::Completed {
            completed += 1.0;
        }
    }
    let percentage = if total == 0.0 {
        0.0
    } else {
        number::round((completed / total) * 100.0)
    };
    ProgressInfo {
        completed,
        total,
        percentage,
    }
}

/// `character.repeat(count)`.
fn repeat(character: &str, count: f64) -> Result<String, JsError> {
    let count = if count.is_nan() { 0.0 } else { count.trunc() };
    // V8 caps a string below 2^29; no bar gets near it.
    if count < 0.0 || count > f64::from(1_u32 << 28) {
        return Err(JsError {
            kind: ErrorKind::RangeError,
            message: format!("Invalid count value: {}", number::number_to_string(count)),
        });
    }
    Ok(character.repeat(count as usize))
}

/// `[######....] 3/5 (60%)`. The original's `width` is 10 when not given.
pub fn render_progress_bar(completed: f64, total: f64, width: f64) -> Result<String, JsError> {
    if total == 0.0 {
        return Ok(format!("[{}] 0/0 (0%)", repeat(".", width)?));
    }
    let pct = number::round((completed / total) * 100.0);
    let filled = number::round((completed / total) * width);
    let bar = repeat("#", filled)? + &repeat(".", width - filled)?;
    Ok(format!(
        "[{bar}] {}/{} ({}%)",
        number::number_to_string(completed),
        number::number_to_string(total),
        number::number_to_string(pct)
    ))
}

/// The bar the renderers print: ten wide.
pub(crate) const BAR_WIDTH: f64 = 10.0;
