//! `tasks/replan-context.ts`.

use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_js::JsString;

use crate::js::head;

/// The replan preface promises "Completed work still stands; keep it", but a replan carries no
/// goal tree, so what is already done is named for the new plan to build on.
pub fn completed_work_lines(tree: Option<&GoalTree>) -> Vec<JsString> {
    let Some(tree) = tree else {
        return Vec::new();
    };
    let done: Vec<_> = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| n.id != tree.root_id && n.status == GoalStatus::Completed)
        .collect();
    if done.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<JsString> = vec![
        JsString::new(),
        "Already COMPLETED in previous rounds (do not re-plan these):".into(),
    ];
    for node in done.iter().take(12) {
        let mut line = JsString::from("- ");
        line.push(&node.task);
        if let Some(result) = node.result.as_ref().filter(|r| !r.is_empty()) {
            line.push_str(" → ");
            line.push(&head(result, 160));
        }
        lines.push(line);
    }
    lines
}
