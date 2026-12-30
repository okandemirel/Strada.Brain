//! Width and time of a run.

use sb_contracts::supervisor::supervisor_types::SupervisorContext;
use sb_js::JsString;
use sb_js::number::{js_max, js_min, round};

/// How many nodes of one wave may run at once: a shared task lease is one worktree, so its nodes
/// serialize unless each gets a workspace of its own.
pub fn node_parallelism(context: &SupervisorContext, configured: f64) -> f64 {
    if context.envelope.workspace_lease.is_some() && context.envelope.node_workspaces.is_none() {
        return 1.0;
    }
    configured
}

/// The per-node timeout: a safety net that grows as the plan has fewer nodes to share the work.
pub(crate) fn calculate_adaptive_timeout(
    base: f64,
    actual_node_count: f64,
    prompt_length: f64,
    plan_summary: Option<&JsString>,
) -> f64 {
    let is_fallback =
        plan_summary.is_some_and(|summary| *summary == "Fallback single-step execution");
    if !is_fallback && actual_node_count > 3.0 {
        return base;
    }
    let clamped_length = js_min(js_max(prompt_length, 60.0), 600.0);
    let estimated_nodes = 2.0 + ((clamped_length - 60.0) / (600.0 - 60.0)) * 6.0;
    let work_concentration = estimated_nodes.ceil() / js_max(1.0, actual_node_count);
    round(base * js_min(work_concentration, 6.0))
}
