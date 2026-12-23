//! Generated from the TypeScript declarations: a probe of the type closure for `cargo check`.
//! The W1 port of this crate replaces it.

#[derive(Clone)]
pub enum MessageContent {
    Text(Box<crate::agents_providers_provider_core_interface::MessageContentText>),
    Image(Box<crate::agents_providers_provider_core_interface::MessageContentImage>),
    ToolUse(Box<crate::agents_providers_provider_core_interface::MessageContentToolUse>),
    ToolResult(Box<crate::agents_providers_provider_core_interface::MessageContentToolResult>),
}

#[derive(Clone)]
pub struct MessageContentText {
    pub r#type: String,
    pub text: String,
}

#[derive(Clone)]
pub struct MessageContentImage {
    pub r#type: String,
    pub source: crate::types_index::ImageSource,
}

#[derive(Clone)]
pub struct MessageContentToolUse {
    pub r#type: String,
    pub id: String,
    pub name: String,
    pub input: crate::types_index::JsonObject,
}

#[derive(Clone)]
pub struct MessageContentToolResult {
    pub r#type: String,
    pub tool_use_id: String,
    pub content: String,
    pub is_error: Option<bool>,
}

#[derive(Clone)]
pub struct ToolResult {
    pub tool_call_id: String,
    pub content: String,
    pub is_error: Option<bool>,
    pub metadata: Option<sb_js::json::Object>,
}

#[derive(Clone)]
pub struct TokenUsage {
    pub input_tokens: f64,
    pub output_tokens: f64,
    pub total_tokens: f64,
    pub cache_creation_input_tokens: Option<f64>,
    pub cache_read_input_tokens: Option<f64>,
    pub cache_read_field: Option<String>,
}
