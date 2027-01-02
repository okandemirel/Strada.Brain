// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::types::{
    SupervisorMode, Task, TaskCancelReason, TaskStatus, TaskWorkspacePolicy,
};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::tasks::test_verdict::test_verdict_value;

use super::{fields, num, object, opt_num, opt_str, str_of};

fn js(o: &Object, key: &str) -> Option<JsString> {
    o.get(key).and_then(Value::as_str).cloned()
}

fn word(o: &Object, key: &str) -> Option<String> {
    opt_str(o.get(key))
}

fn block(value: &Value) -> MessageContent {
    let o = fields(value);
    match str_of(o.get("type").unwrap()).as_str() {
        "text" => MessageContent::Text {
            text: js(o, "text").unwrap(),
        },
        "image" => {
            let source = fields(o.get("source").unwrap());
            MessageContent::Image {
                source: match word(source, "url") {
                    Some(url) => ImageSource::Url { url },
                    None => ImageSource::Base64 {
                        media_type: word(source, "media_type").unwrap(),
                        data: word(source, "data").unwrap(),
                    },
                },
            }
        }
        "tool_use" => MessageContent::ToolUse {
            id: word(o, "id").unwrap().into(),
            name: word(o, "name").unwrap().into(),
            input: fields(o.get("input").unwrap()).clone().into(),
        },
        other => panic!("no block {other}"),
    }
}

fn attachment(value: &Value) -> Attachment {
    let o = fields(value);
    Attachment {
        r#type: AttachmentType::parse(&word(o, "type").unwrap()).unwrap(),
        name: word(o, "name").unwrap(),
        url: word(o, "url"),
        data: o
            .get("data")
            .and_then(Value::as_array)
            .map(|bytes| bytes.iter().map(|b| num(b) as u8).collect()),
        mime_type: word(o, "mimeType"),
        size: opt_num(o.get("size")),
    }
}

/// The task a step saves.
pub fn task(value: &Value) -> Task {
    let o = fields(value);
    let text = |key: &str| word(o, key).unwrap_or_default();
    Task {
        estimated_cost_usd: None,
        id: text("id"),
        chat_id: text("chatId"),
        channel_type: text("channelType"),
        conversation_id: word(o, "conversationId"),
        monitor_scope: None,
        user_id: word(o, "userId"),
        goal_root_id: word(o, "goalRootId"),
        agent_id: word(o, "agentId"),
        campaign_id: word(o, "campaignId"),
        title: js(o, "title").unwrap_or_default(),
        status: TaskStatus::parse(&text("status")).unwrap(),
        prompt: js(o, "prompt").unwrap_or_default(),
        result: js(o, "result"),
        verification: None,
        error: js(o, "error"),
        progress: Vec::new(),
        created_at: opt_num(o.get("createdAt")).unwrap(),
        updated_at: opt_num(o.get("updatedAt")).unwrap(),
        cancel_reason: word(o, "cancelReason").and_then(|r| TaskCancelReason::parse(&r)),
        completed_at: opt_num(o.get("completedAt")),
        parent_id: word(o, "parentId"),
        origin: word(o, "origin").and_then(|r| TaskOrigin::parse(&r)),
        trigger_name: word(o, "triggerName"),
        workspace_policy: word(o, "workspacePolicy").and_then(|p| TaskWorkspacePolicy::parse(&p)),
        supervisor_mode: word(o, "supervisorMode").and_then(|m| SupervisorMode::parse(&m)),
        goal_tree: None,
        force_shared_planning: o.get("forceSharedPlanning").and_then(Value::as_bool),
        user_content: o.get("userContent").and_then(|v| match v {
            Value::String(s) => Some(UserContent::Text(s.clone())),
            Value::Array(blocks) => Some(UserContent::Blocks(blocks.iter().map(block).collect())),
            _ => None,
        }),
        attachments: o
            .get("attachments")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(attachment).collect()),
        orchestrator: None,
    }
}

fn maybe(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Undefined, Into::into)
}

fn block_value(block: &MessageContent) -> Value {
    match block {
        MessageContent::Text { text } => {
            object(vec![("type", "text".into()), ("text", text.clone().into())])
        }
        MessageContent::Image { source } => {
            let source = match source {
                ImageSource::Base64 { media_type, data } => object(vec![
                    ("type", "base64".into()),
                    ("media_type", media_type.as_str().into()),
                    ("data", data.as_str().into()),
                ]),
                ImageSource::Url { url } => {
                    object(vec![("type", "url".into()), ("url", url.as_str().into())])
                }
            };
            object(vec![("type", "image".into()), ("source", source)])
        }
        MessageContent::ToolUse { id, name, input } => object(vec![
            ("type", "tool_use".into()),
            ("id", id.clone()),
            ("name", name.as_str().into()),
            ("input", input.clone()),
        ]),
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => object(vec![
            ("type", "tool_result".into()),
            ("tool_use_id", tool_use_id.clone()),
            ("content", content.clone().into()),
            ("is_error", maybe(*is_error)),
        ]),
    }
}

fn attachment_value(a: &Attachment) -> Value {
    object(vec![
        ("type", a.r#type.as_str().into()),
        ("name", a.name.as_str().into()),
        ("url", maybe(a.url.as_deref())),
        (
            "data",
            maybe(
                a.data.as_ref().map(|d| {
                    Value::Array(d.iter().map(|b| Value::Number(f64::from(*b))).collect())
                }),
            ),
        ),
        ("mimeType", maybe(a.mime_type.as_deref())),
        ("size", maybe(a.size)),
    ])
}

/// A loaded task as the recording shows it.
pub fn task_value(t: &Task) -> Value {
    let progress: Vec<Value> = t
        .progress
        .iter()
        .map(|p| {
            object(vec![
                ("timestamp", p.timestamp.into()),
                ("message", p.message.clone().into()),
            ])
        })
        .collect();
    let content = t.user_content.as_ref().map(|c| match c {
        UserContent::Text(s) => Value::String(s.clone()),
        UserContent::Blocks(b) => Value::Array(b.iter().map(block_value).collect()),
    });
    object(vec![
        ("id", t.id.as_str().into()),
        ("chatId", t.chat_id.as_str().into()),
        ("channelType", t.channel_type.as_str().into()),
        ("conversationId", maybe(t.conversation_id.as_deref())),
        ("userId", maybe(t.user_id.as_deref())),
        ("goalRootId", maybe(t.goal_root_id.as_deref())),
        ("title", t.title.clone().into()),
        ("status", t.status.as_str().into()),
        ("prompt", t.prompt.clone().into()),
        ("result", maybe(t.result.clone())),
        ("error", maybe(t.error.clone())),
        ("progress", Value::Array(progress)),
        ("createdAt", t.created_at.into()),
        ("updatedAt", t.updated_at.into()),
        ("completedAt", maybe(t.completed_at)),
        ("parentId", maybe(t.parent_id.as_deref())),
        ("origin", maybe(t.origin.map(|o| o.as_str()))),
        ("triggerName", maybe(t.trigger_name.as_deref())),
        ("agentId", maybe(t.agent_id.as_deref())),
        ("campaignId", maybe(t.campaign_id.as_deref())),
        ("forceSharedPlanning", maybe(t.force_shared_planning)),
        ("userContent", maybe(content)),
        (
            "attachments",
            maybe(
                t.attachments
                    .as_ref()
                    .map(|a| Value::Array(a.iter().map(attachment_value).collect())),
            ),
        ),
        (
            "verification",
            maybe(t.verification.as_ref().map(test_verdict_value)),
        ),
        (
            "workspacePolicy",
            maybe(t.workspace_policy.map(|p| p.as_str())),
        ),
        ("cancelReason", maybe(t.cancel_reason.map(|r| r.as_str()))),
        (
            "supervisorMode",
            maybe(t.supervisor_mode.map(|m| m.as_str())),
        ),
    ])
}
