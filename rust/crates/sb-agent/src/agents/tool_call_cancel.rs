//! `agents/tool-call-cancel.ts`.

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::json::Value;

/// The answer to a tool call that was not started: every call still gets its result.
pub fn cancelled_tool_result(tool_call_id: Value) -> ToolResult {
    ToolResult {
        tool_call_id,
        content: "Not run: the task was cancelled before this call started.".into(),
        is_error: Some(true),
        metadata: None,
    }
}
