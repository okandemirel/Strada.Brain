//! What a tool turn reports: the plain loop's step node and the trace rows.

use sb_contracts::agents::providers::provider_core_interface::{ToolCall, ToolResult};
use sb_contracts::agents::supervisor::supervisor_types::ToolTraceRow;
use sb_js::JsString;
use sb_js::json::Value;
use sb_turn::agents::tool_args_record::record_tool_args;

use crate::agent_core::engine::engine_deps::EngineRunContext;
use crate::agent_core::runner::orchestrator_port::ToolTurnRow;

/// Whether the run has no parent or supervisor board its step nodes would double-drive. The
/// monitor itself refuses a board that became a goal tree.
pub fn is_plain_loop(run_ctx: &EngineRunContext) -> bool {
    run_ctx.goal_context.is_none() && !run_ctx.joins_parent_episode
}

/// The label of a batch node: the tool names, deduplicated, three at most.
pub fn summarize_plain_loop_batch(tool_calls: &[ToolCall]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for call in tool_calls {
        if !call.name.is_empty() && !names.contains(&call.name.as_str()) {
            names.push(&call.name);
        }
    }
    if names.is_empty() {
        return "Working…".to_owned();
    }
    let shown = names[..names.len().min(3)].join(", ");
    if names.len() > 3 {
        format!("{shown} +{}", names.len() - 3)
    } else {
        shown
    }
}

/// One row a call that ran, with the tool's own words.
pub fn trace_rows(tool_calls: &[ToolCall], tool_results: &[ToolResult]) -> Vec<ToolTurnRow> {
    tool_calls
        .iter()
        .enumerate()
        .map(|(i, call)| {
            let result = tool_results.get(i);
            let failed = result.and_then(|r| r.is_error).unwrap_or(false);
            let touched_files = result
                .and_then(|r| r.metadata.as_ref())
                .and_then(|m| m.get("touchedFiles"))
                .and_then(Value::as_array)
                .map(|files| {
                    files
                        .iter()
                        .filter_map(|f| f.as_str().map(JsString::to_string_lossy))
                        .collect()
                });
            ToolTurnRow {
                row: ToolTraceRow {
                    tool_name: call.name.to_string(),
                    success: !failed,
                    args: record_tool_args(Some(&call.input)).map(|a| JsString::from(a.as_str())),
                    tool_call_id: call
                        .id
                        .as_str()
                        .map(JsString::to_string_lossy)
                        .unwrap_or_default(),
                    result_text: Some(
                        result.map_or_else(JsString::new, |r| r.content.slice(0, Some(4000))),
                    ),
                },
                error_category: failed.then(|| "tool-error".to_owned()),
                touched_files,
            }
        })
        .collect()
}
