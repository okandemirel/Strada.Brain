//! `tasks/node-outcome-summary.ts`.

use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus};
use sb_js::JsString;

use crate::js::{head, trimmed};

/// Keeps one runaway node output from burying the four lines beside it.
const MAX_REASON: i64 = 220;

fn blocked_reason(node: &NodeResult) -> Option<JsString> {
    node.blocked_reason
        .as_ref()
        .map(trimmed)
        .filter(|reason| !reason.is_empty())
}

fn reason_for(node: &NodeResult) -> JsString {
    if let Some(reason) = blocked_reason(node) {
        return reason;
    }
    // The last non-empty line is where a failure usually says what it was.
    node.output
        .units()
        .split(|&u| u == u16::from(b'\n'))
        .rev()
        .map(sb_js::trim_units)
        .find(|line| !line.is_empty())
        .map_or_else(
            || "no output".into(),
            |line| JsString::from_units(line.to_vec()),
        )
}

/// One line per node that did not succeed: which node, what happened, on which provider, and why.
pub fn summarise_node_outcomes(node_results: &[NodeResult]) -> Vec<JsString> {
    let mut out = Vec::new();
    for node in node_results {
        if node.status == NodeStatus::Ok {
            continue;
        }
        let reason = head(&reason_for(node), MAX_REASON);
        // A node carrying a blockedReason is waiting on a decision, not broken.
        let state = if blocked_reason(node).is_some() {
            "blocked"
        } else {
            node.status.as_str()
        };
        let mut line =
            JsString::from(format!("{} {state} on {}: ", node.node_id, node.provider).as_str());
        line.push(&reason);
        out.push(line);
    }
    out
}
