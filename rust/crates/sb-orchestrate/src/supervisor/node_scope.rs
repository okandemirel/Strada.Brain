//! `supervisor/node-scope.ts`: the scope directive every plan node's worker receives, and the
//! run one node's worker is recorded under.

use sb_js::JsString;

use crate::supervisor::text::js;

pub const NODE_SCOPE_DIRECTIVE: &str = concat!(
    "## Scope of this node\n",
    "You are executing ONE node of a larger plan. Do exactly what this node says and nothing else:\n",
    "no reading, refactoring, testing or fixing outside it, and no exploring the project \"to understand it first\".\n",
    "If the node names a tool, call that tool — its output is the deliverable; report it verbatim.\n",
    "Anything else you notice belongs in one sentence of your final answer, not in your actions.\n",
    "When the node's deliverable exists, stop and answer.",
);

/// The node task plus the scope directive (dependencies and budget are appended by the bridge).
pub fn with_node_scope(node_prompt: &JsString) -> JsString {
    js!(node_prompt, "\n\n", NODE_SCOPE_DIRECTIVE)
}

/// The run one node's worker is recorded under, and the verification of it.
pub fn supervisor_node_run_id(task_run_id: Option<&str>, chat_id: &str, node_id: &str) -> String {
    match task_run_id.map(sb_js::trim).filter(|id| !id.is_empty()) {
        Some(id) => format!("{id}:{node_id}"),
        None => format!("supervisor:{chat_id}:{node_id}"),
    }
}
