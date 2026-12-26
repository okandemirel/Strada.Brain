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

/// V8's `String::kMaxLength`.
const MAX_STRING_LENGTH: f64 = 536_870_888.0;

/// `character.repeat(count)`.
fn repeat(character: &str, count: f64) -> Result<String, JsError> {
    let refused = |message| JsError {
        kind: ErrorKind::RangeError,
        message,
    };
    let whole = if count.is_nan() { 0.0 } else { count.trunc() };
    if whole < 0.0 || whole == f64::INFINITY {
        let count = number::number_to_string(count);
        return Err(refused(format!("Invalid count value: {count}")));
    }
    if whole > MAX_STRING_LENGTH {
        return Err(refused("Invalid string length".to_owned()));
    }
    Ok(character.repeat(whole as usize))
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
