//! The conversation as the chat-completions wire takes it: `repairToolCallPairing`, the
//! retained reasoning, and the messages built from the conversation.

use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, UserContent,
};
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::{Object, Value};

use crate::agents::providers::jsv::{self, opt};
use crate::re;

re::fixed!(REASONING_BLOCK, r"<reasoning>\s*\n[\s\S]*?\n\s*<\/reasoning>\s*\n*", "g");
re::fixed!(RETAINED, r"<reasoning>\s*\n([\s\S]*?)\n\s*<\/reasoning>", "");

const ORPHAN_HEAD: &str = "[Result of an earlier tool call";
const NO_RESULT: &str =
    "[no result was recorded for this tool call \u{2014} it was interrupted before it answered]";

fn role_is(msg: &Value, role: &str) -> bool {
    opt(Some(msg), "role")
        .and_then(Value::as_str)
        .is_some_and(|r| r.to_utf8().as_deref() == Some(role))
}

/// A `tool` message whose call is not in this conversation, as the user's text.
fn orphan(msg: &Value) -> Value {
    let id = opt(Some(msg), "tool_call_id");
    let mut content: JsString = ORPHAN_HEAD.into();
    if let Some(id) = id.filter(|id| jsv::truthy(Some(id))) {
        content.push_str(" (");
        content.push(&jsv::text_of(id));
        content.push_str(")");
    }
    content.push_str(" whose request is no longer in this conversation]\n");
    match opt(Some(msg), "content") {
        Some(Value::String(text)) => content.push(text),
        other => {
            let other = jsv::present(other).cloned().unwrap_or_else(|| "".into());
            content.push_str(&jsv::json_stringify(&other).unwrap_or_default());
        }
    }
    jsv::value([("role", "user".into()), ("content", content.into())])
}

/// Every assistant tool call gets a `tool` message, and every other result becomes text.
pub fn repair_tool_call_pairing(messages: Vec<Value>) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    let mut i = 0;
    while i < messages.len() {
        let msg = &messages[i];
        i += 1;
        if role_is(msg, "tool") {
            out.push(orphan(msg));
            continue;
        }
        out.push(msg.clone());
        let calls = opt(Some(msg), "tool_calls").and_then(Value::as_array);
        let Some(calls) = calls.filter(|c| !c.is_empty() && role_is(msg, "assistant")) else {
            continue;
        };
        let mut expected: Vec<Value> = Vec::new();
        for call in calls {
            let id = opt(Some(call), "id").cloned().unwrap_or(Value::Undefined);
            if !expected.contains(&id) {
                expected.push(id);
            }
        }
        let mut answered: Vec<Value> = Vec::new();
        while i < messages.len() && role_is(&messages[i], "tool") {
            let result = &messages[i];
            match opt(Some(result), "tool_call_id") {
                Some(id)
                    if jsv::truthy(Some(id))
                        && expected.contains(id)
                        && !answered.contains(id) =>
                {
                    answered.push(id.clone());
                    out.push(result.clone());
                }
                _ => out.push(orphan(result)),
            }
            i += 1;
        }
        for id in expected {
            if !answered.contains(&id) {
                out.push(jsv::value([
                    ("role", "tool".into()),
                    ("tool_call_id", id),
                    ("content", NO_RESULT.into()),
                ]));
            }
        }
    }
    out
}

/// The `reasoning_content` of the first tool call that retained one.
fn metadata_reasoning(msg: &AssistantMessage) -> Option<&JsString> {
    msg.tool_calls
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find_map(|call| {
            call.provider_metadata
                .as_ref()
                .and_then(|m| m.get("reasoning_content"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
}

/// The reasoning a tool-call turn kept: from the metadata, else from the `<reasoning>` block of
/// the text.
pub fn retained_reasoning_content(msg: &AssistantMessage) -> Option<JsString> {
    if let Some(reasoning) = metadata_reasoning(msg) {
        return Some(reasoning.clone());
    }
    let units = msg.content.units();
    let found = RETAINED.clone().try_exec(units).ok().flatten()?;
    let inner = found.group(units, 1)?;
    let trimmed = JsString::from_units(sb_js::trim_units(inner).to_vec());
    (!trimmed.is_empty()).then_some(trimmed)
}

/// `content.replace(re, "")` for a global expression.
pub(crate) fn remove_all(re: &sb_js::jsre::RegExp, text: &JsString) -> JsString {
    let units = text.units();
    let mut re = re.clone();
    let mut out: Vec<u16> = Vec::with_capacity(units.len());
    let mut done = 0;
    while let Ok(Some(found)) = re.try_exec(units) {
        let Some((start, end)) = found.get(0) else {
            break;
        };
        out.extend_from_slice(&units[done..start]);
        done = end;
        if start == end {
            re.last_index = re.advance_index(units, end);
        }
    }
    out.extend_from_slice(units.get(done..).unwrap_or_default());
    JsString::from_units(out)
}

/// `<reasoning>` blocks of assistant text are not replayed.
pub fn strip_reasoning_blocks(messages: &mut [Value]) {
    for msg in messages {
        if !role_is(msg, "assistant") {
            continue;
        }
        if let Value::Object(object) = msg
            && let Some(Value::String(content)) = object.get("content")
        {
            let stripped = remove_all(&REASONING_BLOCK, content);
            object.insert("content", stripped);
        }
    }
}

/// `msg.content || null`.
fn content_or_null(content: &JsString) -> Value {
    if content.is_empty() {
        Value::Null
    } else {
        content.clone().into()
    }
}

/// The `type: "function"` entry of one tool call.
fn function_call(call: &sb_contracts::agents::providers::provider_core_interface::ToolCall) -> Object {
    let arguments = jsv::json_stringify(&Value::Object(call.input.clone())).unwrap_or_default();
    jsv::object([
        ("id", call.id.clone().into()),
        ("type", "function".into()),
        (
            "function",
            jsv::value([
                ("name", call.name.clone().into()),
                ("arguments", arguments.into()),
            ]),
        ),
    ])
}

/// The assistant message with `tool_calls`, before a vendor adds to it; `extra` adds to each call.
pub(crate) fn assistant_tool_call_message(
    msg: &AssistantMessage,
    extra: impl Fn(&sb_contracts::agents::providers::provider_core_interface::ToolCall, &mut Object),
) -> Object {
    let calls = msg
        .tool_calls
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|call| {
            let mut entry = function_call(call);
            extra(call, &mut entry);
            Value::Object(entry)
        })
        .collect::<Vec<_>>();
    jsv::object([
        ("role", "assistant".into()),
        ("content", content_or_null(&msg.content)),
        ("tool_calls", Value::Array(calls)),
    ])
}

/// The URL of an image block.
pub(crate) fn image_url(source: &ImageSource) -> String {
    match source {
        ImageSource::Base64 { media_type, data } => format!("data:{media_type};base64,{data}"),
        ImageSource::Url { url } => url.clone(),
    }
}

/// A user message as one or more wire messages: the tool results first.
fn append_user_message(result: &mut Vec<Value>, content: &UserContent) {
    let blocks = match content {
        UserContent::Text(text) => {
            result.push(jsv::value([
                ("role", "user".into()),
                ("content", text.clone().into()),
            ]));
            return;
        }
        UserContent::Blocks(blocks) => blocks,
    };
    let mut parts = Vec::new();
    for block in blocks {
        match block {
            MessageContent::ToolResult {
                tool_use_id,
                content,
                ..
            } => result.push(jsv::value([
                ("role", "tool".into()),
                ("tool_call_id", tool_use_id.clone().into()),
                ("content", content.clone().into()),
            ])),
            MessageContent::Text { text } => parts.push(jsv::value([
                ("type", "text".into()),
                ("text", text.clone().into()),
            ])),
            MessageContent::Image { source } => parts.push(jsv::value([
                ("type", "image_url".into()),
                (
                    "image_url",
                    jsv::value([("url", image_url(source).into())]),
                ),
            ])),
            MessageContent::ToolUse { .. } => {}
        }
    }
    if parts.is_empty() {
        return;
    }
    // A single text part is sent as a plain string.
    let only_text = match parts.as_slice() {
        [part] => opt(Some(part), "text").cloned(),
        _ => None,
    };
    let content = only_text.unwrap_or(Value::Array(parts));
    result.push(jsv::value([("role", "user".into()), ("content", content)]));
}

/// `buildMessages` of the base class.
pub(crate) fn build_messages(
    system_prompt: &JsString,
    messages: &[ConversationMessage],
    assistant: impl Fn(&AssistantMessage) -> Object,
) -> Vec<Value> {
    let mut result = vec![jsv::value([
        ("role", "system".into()),
        ("content", system_prompt.clone().into()),
    ])];
    for msg in messages {
        match msg {
            ConversationMessage::User(user) => append_user_message(&mut result, &user.content),
            ConversationMessage::Assistant(msg) => {
                if msg.tool_calls.as_ref().is_some_and(|c| !c.is_empty()) {
                    result.push(Value::Object(assistant(msg)));
                } else {
                    result.push(jsv::value([
                        ("role", "assistant".into()),
                        ("content", msg.content.clone().into()),
                    ]));
                }
            }
        }
    }
    repair_tool_call_pairing(result)
}
