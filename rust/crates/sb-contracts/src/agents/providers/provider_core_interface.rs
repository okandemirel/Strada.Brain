//! `agents/providers/provider-core.interface.ts`.

use sb_js::json::Value;
use sb_js::{DepthGuard, JsString, template_string};

use crate::AppError;
use crate::str_union::str_union;
use crate::types::index::{ImageSource, JsonObject};

#[derive(Clone, Debug, PartialEq)]
pub enum MessageContent {
    Text {
        text: JsString,
    },
    Image {
        source: ImageSource,
    },
    ToolUse {
        id: Value,
        name: ToolName,
        input: Value,
    },
    ToolResult {
        /// The call's `id`, as [`ToolCall::id`] holds it.
        tool_use_id: Value,
        content: JsString,
        is_error: Option<bool>,
    },
}

/// `string | MessageContent[]`.
#[derive(Clone, Debug, PartialEq)]
pub enum UserContent {
    Text(JsString),
    Blocks(Vec<MessageContent>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserMessage {
    pub content: UserContent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssistantMessage {
    pub content: JsString,
    pub tool_calls: Option<Vec<ToolCall>>,
    pub stop_reason: Option<StopReason>,
}

/// The `role` of the source is the variant.
#[derive(Clone, Debug, PartialEq)]
pub enum ConversationMessage {
    User(UserMessage),
    Assistant(AssistantMessage),
}

impl ConversationMessage {
    pub fn role(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Assistant(_) => "assistant",
        }
    }
}

/// Whether an assistant message has tool calls.
pub fn has_tool_calls(msg: &AssistantMessage) -> bool {
    msg.tool_calls
        .as_ref()
        .is_some_and(|calls| !calls.is_empty())
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    /// JSON Schema.
    pub input_schema: JsonObject,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    /// What the provider's answer had: a text as a rule, [`Value::Undefined`] where it had none
    /// (the field is then left out wherever the call is written), or any other JSON value.
    pub id: Value,
    pub name: ToolName,
    /// The arguments: an object as a rule, else whatever the answer had; [`Value::Undefined`]
    /// where it had none.
    pub input: Value,
    pub provider_metadata: Option<JsonObject>,
}

/// A call's `name` as the provider's answer had it. It reads as `String(name)` does; where a
/// call is written out, [`ToolName::value`] is what goes there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolName {
    text: String,
    /// What the answer had where that was no text: [`Value::Undefined`] where it had none (the
    /// field is then left out wherever the call is written), or any other JSON value.
    sent: Option<Box<Value>>,
}

impl ToolName {
    /// The name as an answer or a stored call had it.
    #[must_use]
    pub fn of(value: Option<&Value>) -> Self {
        match value {
            Some(Value::String(text)) => text.to_string_lossy().into(),
            other => {
                let value = other.cloned().unwrap_or(Value::Undefined);
                let mut depth = DepthGuard::new(1000);
                ToolName {
                    text: template_string(&value, &mut depth).unwrap_or_default(),
                    sent: Some(Box::new(value)),
                }
            }
        }
    }

    /// The member as it is written: [`Value::Undefined`] is left out.
    #[must_use]
    pub fn value(&self) -> Value {
        self.sent
            .as_deref()
            .cloned()
            .unwrap_or_else(|| self.text.as_str().into())
    }
}

impl std::ops::Deref for ToolName {
    type Target = String;

    fn deref(&self) -> &String {
        &self.text
    }
}

impl std::fmt::Display for ToolName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<String> for ToolName {
    fn from(text: String) -> Self {
        ToolName { text, sent: None }
    }
}

impl From<&str> for ToolName {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl<T: AsRef<str> + ?Sized> PartialEq<T> for ToolName {
    fn eq(&self, other: &T) -> bool {
        self.text == other.as_ref()
    }
}

/// `{ ...input }`: a list or a text as its indices, anything else that is no object as nothing.
pub fn spread_input(input: &Value) -> JsonObject {
    let indexed = |items: &mut dyn Iterator<Item = Value>| {
        let mut out = JsonObject::new();
        for (index, item) in items.enumerate() {
            out.insert(index.to_string().as_str(), item);
        }
        out
    };
    match input {
        Value::Object(object) => object.clone(),
        Value::Array(items) => indexed(&mut items.iter().cloned()),
        Value::String(text) => indexed(
            &mut text
                .units()
                .iter()
                .map(|unit| Value::String(JsString::from_units(vec![*unit]))),
        ),
        _ => JsonObject::new(),
    }
}

/// The members `input.key` reads from a call's arguments: an object's own, none for another value.
pub fn input_fields(input: &Value) -> std::borrow::Cow<'_, JsonObject> {
    match input.as_object() {
        Some(object) => std::borrow::Cow::Borrowed(object),
        None => std::borrow::Cow::Owned(JsonObject::new()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolResult {
    pub tool_call_id: Value,
    pub content: JsString,
    pub is_error: Option<bool>,
    pub metadata: Option<JsonObject>,
}

str_union!(StopReason {
    EndTurn = "end_turn",
    MaxTokens = "max_tokens",
    StopSequence = "stop_sequence",
    ToolUse = "tool_use",
});

/// Token usage. The cache fields are subsets of `input_tokens`, never additions to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TokenUsage {
    /// The full prompt, cached portion included.
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub total_tokens: f64,
    pub cache_creation_input_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
    /// The provider's own name for the usage field(s) the cache reads came from.
    pub cache_read_field: Option<String>,
}

/// Who actually answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderServedBy {
    pub provider: String,
    pub model: Option<String>,
}

/// One model an account serves, as its own list states it.
#[derive(Clone, Debug, PartialEq)]
pub struct ServedModel {
    pub id: String,
    pub r#type: Option<String>,
    /// Epoch milliseconds.
    pub created_at: Option<f64>,
    pub context_window: Option<f64>,
    pub max_output: Option<f64>,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProviderResponse {
    pub text: JsString,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: StopReason,
    /// Required in the original's type; a reply can still be met without it.
    pub usage: Option<TokenUsage>,
    /// The chain member that served this response.
    pub served_by: Option<ProviderServedBy>,
    pub meta: Option<ResponseMeta>,
    /// Usage of attempts this response superseded inside the chain.
    pub auxiliary_usage: Option<TokenUsage>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResponseMeta {
    pub empty: Option<bool>,
    pub reason: Option<String>,
}

str_union!(StreamChunkType {
    Text = "text",
    ToolUse = "tool_use",
    ToolInput = "tool_input",
    Stop = "stop",
    Error = "error",
});

#[derive(Clone, Debug, PartialEq)]
pub enum StreamChunk {
    Text { text: JsString },
    ToolUse { id: String, name: String },
    ToolInput { id: String, partial_input: JsString },
    Stop { stop_reason: StopReason },
    Error { error: AppError, recoverable: bool },
}

impl StreamChunk {
    pub fn chunk_type(&self) -> StreamChunkType {
        match self {
            Self::Text { .. } => StreamChunkType::Text,
            Self::ToolUse { .. } => StreamChunkType::ToolUse,
            Self::ToolInput { .. } => StreamChunkType::ToolInput,
            Self::Stop { .. } => StreamChunkType::Stop,
            Self::Error { .. } => StreamChunkType::Error,
        }
    }
}

/// Simple stream callback.
pub type StreamCallback = std::rc::Rc<dyn Fn(JsString)>;

pub type StructuredStreamCallback = std::rc::Rc<dyn Fn(StreamChunk)>;

str_union!(ReasoningEffort {
    Minimal = "minimal",
    Low = "low",
    Medium = "medium",
    High = "high",
});

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderCapabilities {
    pub max_tokens: f64,
    pub streaming: bool,
    pub structured_streaming: bool,
    pub tool_calling: bool,
    pub vision: bool,
    pub system_prompt: bool,
    pub context_window: Option<f64>,
    pub thinking_supported: Option<bool>,
    /// Whether a reply can be constrained to a JSON Schema at decode time.
    pub structured_output: Option<bool>,
    /// Sent as `reasoning_effort`; absent means the field is not sent.
    pub reasoning_effort: Option<ReasoningEffort>,
    /// How long the provider may stay silent before its first token.
    pub first_response_timeout_ms: Option<f64>,
    pub special_features: Option<Vec<String>>,
}
