//! `agents/providers/tool-pairing.ts`: every assistant tool call answered by the user turn right
//! after it, and no result without its call.

use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, UserContent, UserMessage,
};
use sb_js::JsString;
use sb_js::json::Value;

use super::jsv;

/// Said in place of a result that never reached the conversation.
const MISSING_RESULT: &str =
    "[no result was recorded for this tool call — it was interrupted before it answered]";

fn js(text: &str) -> JsString {
    let mut out = JsString::new();
    out.push_str(text);
    out
}

/// A result whose call is gone, kept as text so nothing the tool found is lost.
fn orphan_as_text(tool_use_id: &Value, content: &JsString) -> MessageContent {
    let mut text = js("[Result of an earlier tool call (");
    text.push(&jsv::text_of(tool_use_id));
    text.push_str(") whose request is no longer in this conversation]\n");
    text.push(content);
    MessageContent::Text { text }
}

pub fn repair_conversation_tool_pairing(
    messages: &[ConversationMessage],
) -> Vec<ConversationMessage> {
    let mut out = Vec::new();
    let mut rest_of = messages.iter().peekable();
    while let Some(msg) = rest_of.next() {
        let assistant = match msg {
            // Not the answer to a tool-call turn (that one is consumed below).
            ConversationMessage::User(user) => {
                out.push(fold_orphan_results(user));
                continue;
            }
            ConversationMessage::Assistant(assistant) => assistant,
        };
        out.push(msg.clone());
        let calls = assistant.tool_calls.as_deref().unwrap_or_default();
        if calls.is_empty() {
            continue;
        }

        let next = rest_of.next_if(|m| matches!(m, ConversationMessage::User(_)));
        let next_blocks = match next {
            Some(ConversationMessage::User(user)) => match &user.content {
                UserContent::Text(text) if text.is_empty() => Vec::new(),
                UserContent::Text(text) => vec![MessageContent::Text { text: text.clone() }],
                UserContent::Blocks(blocks) => blocks.clone(),
            },
            _ => Vec::new(),
        };

        let expected: Vec<&Value> = calls.iter().map(|call| &call.id).collect();
        let mut answered: Vec<(Value, MessageContent)> = Vec::new();
        let mut rest = Vec::new();
        for block in next_blocks {
            match &block {
                MessageContent::ToolResult {
                    tool_use_id,
                    content,
                    ..
                } => {
                    if expected.contains(&tool_use_id)
                        && answered.iter().all(|(id, _)| id != tool_use_id)
                    {
                        answered.push((tool_use_id.clone(), block));
                    } else {
                        rest.push(orphan_as_text(tool_use_id, content));
                    }
                }
                _ => rest.push(block),
            }
        }
        let mut content: Vec<MessageContent> = calls
            .iter()
            .map(|call| {
                answered
                    .iter()
                    .find(|(id, _)| *id == call.id)
                    .map(|(_, block)| block.clone())
                    .unwrap_or_else(|| MessageContent::ToolResult {
                        tool_use_id: call.id.clone(),
                        content: js(MISSING_RESULT),
                        is_error: Some(true),
                    })
            })
            .collect();
        content.append(&mut rest);
        out.push(ConversationMessage::User(UserMessage {
            content: UserContent::Blocks(content),
        }));
    }
    out
}

fn fold_orphan_results(msg: &UserMessage) -> ConversationMessage {
    let content = match &msg.content {
        UserContent::Blocks(blocks) => UserContent::Blocks(
            blocks
                .iter()
                .map(|block| match block {
                    MessageContent::ToolResult {
                        tool_use_id,
                        content,
                        ..
                    } => orphan_as_text(tool_use_id, content),
                    other => other.clone(),
                })
                .collect(),
        ),
        text => text.clone(),
    };
    ConversationMessage::User(UserMessage { content })
}
