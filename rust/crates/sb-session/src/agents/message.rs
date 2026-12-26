//! A conversation message as it lives on the original's heap: a plain object. The session files
//! hold every member of it, the marks and unknown ones included, in the order they were set, and
//! "the same message" means the same object. So it is an ordered JSON object behind a handle.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, StopReason, ToolCall, UserContent,
    UserMessage,
};
use sb_contracts::types::index::{ImageSource, JsonObject};
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString};

/// One message. Two handles are the same message only when [`Rc::ptr_eq`] says so.
pub type Message = Rc<Object>;

/// How deep a value of a message may go before the walk gives up, as Node's stack does.
const DEPTH: usize = 5_000;

static UNDEFINED: Value = Value::Undefined;

/// `object[key]`.
pub fn member<'a>(object: &'a Object, key: &str) -> &'a Value {
    object.get(key).unwrap_or(&UNDEFINED)
}

/// `value[key]` of any value that is not nullish.
pub fn property<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&UNDEFINED)
}

/// Whether `value[key]` is the string `is`.
pub fn is(value: &Value, key: &str, is: &str) -> bool {
    property(value, key).as_str().is_some_and(|s| s == is)
}

pub fn role_is(message: &Object, role: &str) -> bool {
    member(message, "role").as_str().is_some_and(|r| r == role)
}

pub fn content(message: &Object) -> &Value {
    member(message, "content")
}

/// An object literal.
pub fn object<const N: usize>(members: [(&str, Value); N]) -> Object {
    members.into_iter().collect()
}

/// `{ role, content }`.
pub fn message(role: &str, content: impl Into<Value>) -> Message {
    Rc::new(object([("role", role.into()), ("content", content.into())]))
}

pub fn user(content: impl Into<Value>) -> Message {
    message("user", content)
}

pub fn assistant(content: impl Into<Value>) -> Message {
    message("assistant", content)
}

/// `{ ...message, [key]: value }`.
pub fn spread(message: &Object, key: &str, value: impl Into<Value>) -> Object {
    let mut out = message.clone();
    out.insert(key, value);
    out
}

/// `{ ...value }`: the members of an object, the items of a list and the units of a string.
pub fn members_of(value: &Value) -> Object {
    match value {
        Value::Object(object) => object.clone(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| (index.to_string(), item.clone()))
            .collect(),
        Value::String(text) => text
            .units()
            .iter()
            .enumerate()
            .map(|(index, unit)| {
                let unit = Value::String(JsString::from_units(vec![*unit]));
                (index.to_string(), unit)
            })
            .collect(),
        _ => Object::new(),
    }
}

/// `{ type: "text", text }`.
pub fn text_block(text: impl Into<JsString>) -> Value {
    Value::Object(object([
        ("type", "text".into()),
        ("text", Value::String(text.into())),
    ]))
}

/// `value ?? …`: whether the value is `null` or `undefined`.
pub fn nullish(value: &Value) -> bool {
    matches!(value, Value::Null | Value::Undefined)
}

/// `value.length > 0`.
pub fn has_length(value: &Value) -> bool {
    match value {
        Value::Array(items) => !items.is_empty(),
        Value::String(text) => !text.is_empty(),
        other => other
            .get("length")
            .and_then(Value::as_number)
            .is_some_and(|n| n > 0.0),
    }
}

/// JavaScript truthiness.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `===` on two parsed values: objects and arrays are each their own.
pub fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(_) | Value::Object(_), _) => std::ptr::eq(a, b),
        _ => a == b,
    }
}

/// `` `${value}` ``.
pub fn interpolated(value: &Value) -> Result<JsString, JsError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        other => Ok(sb_js::template_string(other, &mut DepthGuard::new(DEPTH))?.into()),
    }
}

/// `text.trim().length`.
pub fn trimmed_len(text: &JsString) -> usize {
    sb_js::trim_units(text.units()).len()
}

/// V8's words for calling a method the value of `name` does not have: a nullish value has no
/// members at all.
pub fn no_method(value: &Value, name: &str, method: &str) -> JsError {
    if nullish(value) {
        cannot_read(value, method)
    } else {
        type_error(format!("{name}.{method} is not a function"))
    }
}

/// V8's words when recursion runs out of stack.
pub(crate) fn stack_overflow() -> JsError {
    JsError {
        kind: ErrorKind::RangeError,
        message: "Maximum call stack size exceeded".to_owned(),
    }
}

/// V8's words for reading a member of `null` or `undefined`.
pub fn cannot_read(value: &Value, key: &str) -> JsError {
    let of = if matches!(value, Value::Null) {
        "null"
    } else {
        "undefined"
    };
    type_error(format!("Cannot read properties of {of} (reading '{key}')"))
}

fn json_object(value: &Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

/// `new TypeError(message)`.
pub(crate) fn type_error(message: impl Into<String>) -> JsError {
    JsError {
        kind: ErrorKind::TypeError,
        message: message.into(),
    }
}

fn text_of(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

fn lossy(value: &Value) -> String {
    text_of(value).to_string_lossy()
}

fn contract_block(block: &Value) -> Option<MessageContent> {
    match lossy(property(block, "type")).as_str() {
        "text" => Some(MessageContent::Text {
            text: text_of(property(block, "text")),
        }),
        "image" => {
            let source = property(block, "source");
            let text = |key| lossy(property(source, key));
            Some(MessageContent::Image {
                source: if is(source, "type", "url") {
                    ImageSource::Url { url: text("url") }
                } else {
                    ImageSource::Base64 {
                        media_type: text("media_type"),
                        data: text("data"),
                    }
                },
            })
        }
        "tool_use" => Some(MessageContent::ToolUse {
            id: lossy(property(block, "id")),
            name: lossy(property(block, "name")),
            input: json_object(property(block, "input")),
        }),
        "tool_result" => Some(MessageContent::ToolResult {
            tool_use_id: lossy(property(block, "tool_use_id")),
            content: text_of(property(block, "content")),
            is_error: property(block, "is_error").as_bool(),
        }),
        _ => None,
    }
}

/// The message as the typed collaborators take it. The marks and unknown members stay behind.
pub fn to_contract(message: &Object) -> ConversationMessage {
    let content = content(message);
    if role_is(message, "assistant") {
        let tool_calls = member(message, "tool_calls").as_array().map(|calls| {
            calls
                .iter()
                .map(|call| ToolCall {
                    id: lossy(property(call, "id")),
                    name: lossy(property(call, "name")),
                    input: json_object(property(call, "input")),
                    provider_metadata: property(call, "providerMetadata")
                        .as_object()
                        .map(|_| json_object(property(call, "providerMetadata"))),
                })
                .collect()
        });
        return ConversationMessage::Assistant(AssistantMessage {
            content: text_of(content),
            tool_calls,
            stop_reason: member(message, "stop_reason")
                .as_str()
                .and_then(|s| StopReason::parse(&s.to_string_lossy())),
        });
    }
    ConversationMessage::User(UserMessage {
        content: match content {
            Value::Array(blocks) => {
                UserContent::Blocks(blocks.iter().filter_map(contract_block).collect())
            }
            other => UserContent::Text(text_of(other)),
        },
    })
}
