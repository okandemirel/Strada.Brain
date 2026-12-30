//! The user turn that answers a tool turn.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::MessageContent;
use sb_js::JsString;
use sb_js::json::Value;
use sb_session::agents::message::{Message, object, user};

fn block(content: &MessageContent) -> Value {
    Value::Object(match content {
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => object([
            ("type", "tool_result".into()),
            ("tool_use_id", tool_use_id.clone()),
            ("content", Value::String(content.clone())),
            ("is_error", is_error.map_or(Value::Undefined, Value::Bool)),
        ]),
        MessageContent::Text { text } => object([
            ("type", "text".into()),
            ("text", Value::String(text.clone())),
        ]),
        // The turn's blocks are results and notes.
        MessageContent::Image { .. } | MessageContent::ToolUse { .. } => object([]),
    })
}

/// A lone state context goes in as plain text; anything more as blocks.
pub fn tool_turn_message(blocks: &[MessageContent], state_context: &JsString) -> Message {
    if blocks.len() == 1 && !state_context.is_empty() {
        Rc::clone(&user(Value::String(state_context.clone())))
    } else {
        user(Value::Array(blocks.iter().map(block).collect()))
    }
}
