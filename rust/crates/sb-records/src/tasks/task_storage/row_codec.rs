//! A row as a task and back: the columns, and the JSON kept in them.

use sb_contracts::agents::providers::provider_core_interface::{
    MessageContent, ToolName, UserContent,
};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_contracts::tasks::types::{
    ProgressEntry, SupervisorMode, Task, TaskCancelReason, TaskStatus, TaskWorkspacePolicy,
};
use sb_contracts::types::index::ImageSource;
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};

use crate::stored::{buffer_from, filled_json, truthy};
use crate::tasks::test_verdict::parse_run_integrity;

fn value<'a>(row: &'a Object, key: &str) -> Option<&'a Value> {
    row.get(key)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

pub(super) fn js_string(row: &Object, key: &str) -> Option<JsString> {
    value(row, key).and_then(Value::as_str).cloned()
}

pub(super) fn string(row: &Object, key: &str) -> Option<String> {
    value(row, key)
        .and_then(Value::as_str)
        .map(JsString::to_string_lossy)
}

pub(super) fn number(row: &Object, key: &str) -> Option<f64> {
    value(row, key).and_then(Value::as_number)
}

/// `value ? value : undefined` of a text column.
fn filled(row: &Object, key: &str) -> Option<String> {
    string(row, key).filter(|s| !s.is_empty())
}

pub(super) fn row_to_task(row: &Object, progress: Vec<ProgressEntry>) -> Task {
    let text = |key: &str| string(row, key).unwrap_or_default();
    let word = |key: &str| string(row, key);
    Task {
        estimated_cost_usd: None,
        id: text("id"),
        chat_id: text("chat_id"),
        channel_type: text("channel_type"),
        conversation_id: word("conversation_id"),
        monitor_scope: None,
        user_id: word("user_id"),
        goal_root_id: word("goal_root_id"),
        agent_id: word("agent_id"),
        campaign_id: word("campaign_id"),
        title: js_string(row, "title").unwrap_or_default(),
        // Only the nine names are ever written; anything else is read as a failed task.
        status: TaskStatus::parse(&text("status")).unwrap_or(TaskStatus::Failed),
        prompt: js_string(row, "prompt").unwrap_or_default(),
        result: js_string(row, "result"),
        verification: parse_verification(filled_json(row, "verification_json").as_deref()),
        error: js_string(row, "error"),
        progress,
        created_at: number(row, "created_at").unwrap_or(0.0),
        updated_at: number(row, "updated_at").unwrap_or(0.0),
        cancel_reason: word("cancel_reason").and_then(|r| TaskCancelReason::parse(&r)),
        completed_at: number(row, "completed_at"),
        parent_id: filled(row, "parent_id"),
        origin: word("origin").and_then(|o| TaskOrigin::parse(&o)),
        trigger_name: word("trigger_name"),
        workspace_policy: word("workspace_policy").and_then(|p| TaskWorkspacePolicy::parse(&p)),
        supervisor_mode: (word("supervisor_mode").as_deref() == Some("off"))
            .then_some(SupervisorMode::Off),
        goal_tree: None,
        force_shared_planning: Some(number(row, "force_shared_planning") == Some(1.0)),
        user_content: parse_user_content(filled_json(row, "user_content_json").as_deref()),
        attachments: parse_attachments(filled_json(row, "attachments_json").as_deref()),
        orchestrator: None,
    }
}

/// Every field of the stored verdict, each type-checked.
fn parse_verification(raw: Option<&str>) -> Option<TaskTestVerdict> {
    let mut parsed = json::parse(raw?).ok()?;
    let parsed = match &mut parsed {
        Value::Object(object) => std::mem::take(object),
        // Reading a property of `null` throws; any other value has none of them.
        Value::Null => return None,
        _ => Object::new(),
    };
    let failed: Vec<String> = parsed
        .get("failedTests")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_str)
        .map(JsString::to_string_lossy)
        .collect();
    Some(TaskTestVerdict {
        tests_green: parsed.get("testsGreen").and_then(Value::as_bool),
        detail: parsed
            .get("detail")
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default(),
        unfiltered: parsed.get("unfiltered").and_then(Value::as_bool),
        failed_tests: Some(failed).filter(|f| !f.is_empty()),
        failed_tests_omitted: parsed
            .get("failedTestsOmitted")
            .and_then(Value::as_number)
            .filter(|n| n.is_finite() && *n > 0.0),
        asset_sourcing_blind: parsed
            .get("assetSourcingBlind")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .cloned(),
        run_integrity: parsed.get("runIntegrity").and_then(parse_run_integrity),
    })
}

fn block_value(block: &MessageContent) -> Value {
    let mut out = Object::new();
    match block {
        MessageContent::Text { text } => {
            out.insert("type", "text");
            out.insert("text", text.clone());
        }
        MessageContent::Image { source } => {
            out.insert("type", "image");
            let mut from = Object::new();
            match source {
                ImageSource::Base64 { media_type, data } => {
                    from.insert("type", "base64");
                    from.insert("media_type", media_type.as_str());
                    from.insert("data", data.as_str());
                }
                ImageSource::Url { url } => {
                    from.insert("type", "url");
                    from.insert("url", url.as_str());
                }
            }
            out.insert("source", Value::Object(from));
        }
        MessageContent::ToolUse { id, name, input } => {
            out.insert("type", "tool_use");
            out.insert("id", id.clone());
            out.insert("name", name.value());
            out.insert("input", input.clone());
        }
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            out.insert("type", "tool_result");
            out.insert("tool_use_id", tool_use_id.clone());
            out.insert("content", content.clone());
            if let Some(is_error) = is_error {
                out.insert("is_error", *is_error);
            }
        }
    }
    Value::Object(out)
}

fn block(value: &Value) -> Option<MessageContent> {
    let object = value.as_object()?;
    let js = |key: &str| object.get(key).and_then(Value::as_str).cloned();
    let text = |key: &str| js(key).map(|s| s.to_string_lossy());
    Some(match text("type")?.as_str() {
        "text" => MessageContent::Text { text: js("text")? },
        "image" => {
            let source = object.get("source")?.as_object()?;
            let field = |key: &str| {
                source
                    .get(key)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
            };
            let source = match field("type")?.as_str() {
                "base64" => ImageSource::Base64 {
                    media_type: field("media_type")?,
                    data: field("data")?,
                },
                "url" => ImageSource::Url { url: field("url")? },
                _ => return None,
            };
            MessageContent::Image { source }
        }
        "tool_use" => MessageContent::ToolUse {
            id: object.get("id").cloned().unwrap_or(Value::Undefined),
            name: ToolName::of(object.get("name")),
            input: object.get("input").cloned().unwrap_or(Value::Undefined),
        },
        "tool_result" => MessageContent::ToolResult {
            tool_use_id: object
                .get("tool_use_id")
                .cloned()
                .unwrap_or(Value::Undefined),
            content: js("content")?,
            is_error: object.get("is_error").and_then(Value::as_bool),
        },
        _ => return None,
    })
}

pub(super) fn serialize_user_content(content: Option<&UserContent>) -> Result<Value, JsError> {
    let value = match content {
        None => return Ok(Value::Null),
        Some(UserContent::Text(text)) => Value::String(text.clone()),
        Some(UserContent::Blocks(blocks)) => Value::Array(blocks.iter().map(block_value).collect()),
    };
    Ok(Value::from(json::stringify(&value)?))
}

/// Text that is no JSON, or no string and no list of the four kinds of block, is no content.
fn parse_user_content(raw: Option<&str>) -> Option<UserContent> {
    match &mut json::parse(raw?).ok()? {
        Value::String(text) => Some(UserContent::Text(std::mem::take(text))),
        Value::Array(items) => items
            .iter()
            .map(block)
            .collect::<Option<_>>()
            .map(UserContent::Blocks),
        _ => None,
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `buffer.toString("base64")`.
fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let mut word = [0_u8; 3];
        for (to, from) in word.iter_mut().zip(chunk) {
            *to = *from;
        }
        let bits = u32::from_be_bytes([0, word[0], word[1], word[2]]);
        for i in 0..4 {
            let sextet = (bits >> (18 - 6 * i)) & 63;
            out.push(if i <= chunk.len() {
                BASE64.get(sextet as usize).map_or('=', |c| char::from(*c))
            } else {
                '='
            });
        }
    }
    out
}

/// `Buffer.from(text, "base64")`: the URL alphabet counts too, anything else is skipped, and
/// the first `=` ends the text.
fn base64_decode(text: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut bits, mut held) = (0_u32, 0_u32);
    for &unit in text {
        let sextet = match u8::try_from(unit) {
            Ok(b'=') => break,
            Ok(c @ b'A'..=b'Z') => c - b'A',
            Ok(c @ b'a'..=b'z') => c - b'a' + 26,
            Ok(c @ b'0'..=b'9') => c - b'0' + 52,
            Ok(b'+' | b'-') => 62,
            Ok(b'/' | b'_') => 63,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(sextet);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

pub(super) fn serialize_attachments(attachments: Option<&[Attachment]>) -> Result<Value, JsError> {
    let Some(attachments) = attachments.filter(|a| !a.is_empty()) else {
        return Ok(Value::Null);
    };
    let encoded: Vec<Value> = attachments
        .iter()
        .map(|attachment| {
            let mut out = Object::new();
            out.insert("type", attachment.r#type.as_str());
            out.insert("name", attachment.name.as_str());
            if let Some(url) = attachment.url.as_deref().filter(|u| !u.is_empty()) {
                out.insert("url", url);
            }
            // An empty `Buffer` is still a `Buffer`.
            if let Some(data) = &attachment.data {
                out.insert("dataBase64", base64_encode(data));
            }
            if let Some(mime) = attachment.mime_type.as_deref().filter(|m| !m.is_empty()) {
                out.insert("mimeType", mime);
            }
            if let Some(size) = attachment.size {
                out.insert("size", size);
            }
            Value::Object(out)
        })
        .collect();
    Ok(Value::from(json::stringify(&Value::Array(encoded))?))
}

/// An entry that is not an object reads as one without properties. `None` is a throw.
fn attachment(value: &Value) -> Option<Attachment> {
    if matches!(value, Value::Null) {
        return None;
    }
    let field = |key: &str| value.get(key).and_then(Value::as_str);
    let filled = |key: &str| {
        field(key)
            .map(JsString::to_string_lossy)
            .filter(|s| !s.is_empty())
    };
    let data = match value.get("dataBase64").filter(|v| truthy(v)) {
        None => None,
        Some(Value::String(text)) => Some(base64_decode(text.units())),
        Some(other) => Some(buffer_from(other)?),
    };
    Some(Attachment {
        // The five types are all that is ever written.
        r#type: field("type")
            .and_then(|t| AttachmentType::parse(&t.to_string_lossy()))
            .unwrap_or(AttachmentType::File),
        name: field("name")
            .map(JsString::to_string_lossy)
            .unwrap_or_default(),
        url: filled("url"),
        data,
        mime_type: filled("mimeType"),
        size: value.get("size").and_then(Value::as_number),
    })
}

/// Text that is no JSON list of entries is no attachments.
fn parse_attachments(raw: Option<&str>) -> Option<Vec<Attachment>> {
    json::parse(raw?)
        .ok()?
        .as_array()?
        .iter()
        .map(attachment)
        .collect()
}
