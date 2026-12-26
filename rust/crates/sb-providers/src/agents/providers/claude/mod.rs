//! `agents/providers/claude.ts`: the Anthropic Messages API.

mod sdk;
mod stream;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, ServedModel,
    StopReason, StreamCallback, TokenUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions, ResponseSchema,
};
use sb_contracts::types::index::ImageSource;
use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsString, cmp16, template_string};
use sb_log::runtime_paths::Env;
use sb_log::{Meta, get_logger, get_logger_safe};
use sb_rt::{AbortSignal, start};
use sha2::{Digest, Sha256};

use super::claude_model_catalog::{CLAUDE_NONSTREAMING_MAX_TOKENS, claude_max_output_tokens};
use super::http::Http;
use super::jsv::{self, prop};
use super::selection::model_shape::CapabilityCell;
use super::selection::served_list::claude_served_model;
use super::tool_pairing::repair_conversation_tool_pairing;
use sdk::{Credential, Linked, Sdk, parsed_body};

/// The Claude model used when nothing configures one.
pub const DEFAULT_CLAUDE_MODEL: &str = "claude-sonnet-5";

/// Models for which the SDK asks for a smaller non-streaming reply than it otherwise would.
const NONSTREAMING_LIMITED: &[&str] = &[
    "claude-opus-4-20250514",
    "claude-opus-4-0",
    "claude-4-opus-20250514",
    "anthropic.claude-opus-4-20250514-v1:0",
    "claude-opus-4@20250514",
    "claude-opus-4-1-20250805",
    "anthropic.claude-opus-4-1-20250805-v1:0",
    "claude-opus-4-1@20250805",
];

/// The models the SDK prints an end-of-life warning for.
const DEPRECATED_MODELS: &[(&str, &str)] = &[
    ("claude-1.3", "November 6th, 2024"),
    ("claude-1.3-100k", "November 6th, 2024"),
    ("claude-instant-1.1", "November 6th, 2024"),
    ("claude-instant-1.1-100k", "November 6th, 2024"),
    ("claude-instant-1.2", "November 6th, 2024"),
    ("claude-3-sonnet-20240229", "July 21st, 2025"),
    ("claude-3-opus-20240229", "January 5th, 2026"),
    ("claude-2.1", "July 21st, 2025"),
    ("claude-2.0", "July 21st, 2025"),
    ("claude-3-7-sonnet-latest", "February 19th, 2026"),
    ("claude-3-7-sonnet-20250219", "February 19th, 2026"),
    ("claude-3-5-haiku-latest", "February 19th, 2026"),
    ("claude-3-5-haiku-20241022", "February 19th, 2026"),
    ("claude-opus-4-0", "June 15th, 2026"),
    ("claude-opus-4-20250514", "June 15th, 2026"),
    ("claude-sonnet-4-0", "June 15th, 2026"),
    ("claude-sonnet-4-20250514", "June 15th, 2026"),
    ("claude-opus-4-1", "August 5th, 2026"),
    ("claude-opus-4-1-20250805", "August 5th, 2026"),
    ("claude-mythos-preview", "June 30th, 2026"),
];

/// `toClaudeToolId`: an Anthropic-legal tool id, the same for a call and its result.
pub fn to_claude_tool_id(id: &str) -> String {
    let legal = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !id.is_empty() && id.chars().all(legal) {
        return id.to_owned();
    }
    let hash: String = Sha256::digest(id.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let sanitised: String = id.chars().map(|c| if legal(c) { c } else { '_' }).collect();
    format!("{sanitised}_{hash}")
}

/// How a Claude account is signed for.
#[derive(Clone)]
pub enum ClaudeAuth {
    ApiKey(String),
    /// The OAuth bearer token of a subscription.
    Subscription(String),
}

/// Claude over the Messages API.
#[derive(Clone)]
pub struct ClaudeProvider(Rc<Inner>);

struct Inner {
    sdk: Sdk,
    model: String,
    /// Live: what is known of the model narrows it.
    capabilities: CapabilityCell,
}

fn base_capabilities(max_tokens: f64) -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens,
        streaming: true,
        structured_streaming: false,
        tool_calling: true,
        vision: true,
        system_prompt: true,
        context_window: Some(1_000_000.0),
        thinking_supported: Some(true),
        structured_output: Some(true),
        special_features: Some(
            [
                "prompt_caching",
                "adaptive_thinking",
                "vision",
                "pdf_input",
                "structured_output",
            ]
            .map(str::to_owned)
            .to_vec(),
        ),
        ..ProviderCapabilities::default()
    }
}

impl ClaudeProvider {
    pub fn capability_cell(&self) -> &CapabilityCell {
        &self.0.capabilities
    }

    /// `model`: [`DEFAULT_CLAUDE_MODEL`] when the caller passes none.
    pub fn new(auth: ClaudeAuth, model: Option<&str>, http: Http, env: &Env) -> Self {
        let credential = match auth {
            ClaudeAuth::ApiKey(key) => Credential::ApiKey(key),
            ClaudeAuth::Subscription(token) => Credential::Subscription(token),
        };
        let model = model.unwrap_or(DEFAULT_CLAUDE_MODEL).to_owned();
        let max_tokens = claude_max_output_tokens(&model);
        ClaudeProvider(Rc::new(Inner {
            sdk: Sdk::new(credential, env, http),
            model,
            capabilities: CapabilityCell::new(base_capabilities(max_tokens)),
        }))
    }
}

/// The request of `chat()` and `chatStream()`, and what the log and the SDK read of it.
struct Request {
    body: Object,
    message_count: usize,
    tool_count: usize,
    max_tokens: f64,
}

fn ephemeral() -> Value {
    jsv::value([("type", "ephemeral".into())])
}

fn text_block(text: &JsString) -> Object {
    jsv::object([("type", "text".into()), ("text", text.clone().into())])
}

fn build_messages(messages: &[ConversationMessage]) -> Vec<Value> {
    let mut result = Vec::new();
    let message =
        |role: &str, content: Value| jsv::value([("role", role.into()), ("content", content)]);
    for msg in repair_conversation_tool_pairing(messages) {
        match msg {
            ConversationMessage::User(user) => match user.content {
                UserContent::Text(text) => result.push(message("user", text.into())),
                UserContent::Blocks(blocks) => {
                    let content: Vec<Value> = blocks
                        .iter()
                        .filter_map(user_block)
                        .map(Value::Object)
                        .collect();
                    if !content.is_empty() {
                        result.push(message("user", Value::Array(content)));
                    }
                }
            },
            ConversationMessage::Assistant(assistant) => {
                match assistant.tool_calls.filter(|calls| !calls.is_empty()) {
                    Some(calls) => {
                        let mut content = Vec::new();
                        if !assistant.content.is_empty() {
                            content.push(Value::Object(text_block(&assistant.content)));
                        }
                        content.extend(calls.into_iter().map(|call| {
                            jsv::value([
                                ("type", "tool_use".into()),
                                ("id", to_claude_tool_id(&call.id).into()),
                                ("name", call.name.into()),
                                ("input", Value::Object(call.input)),
                            ])
                        }));
                        result.push(message("assistant", Value::Array(content)));
                    }
                    None => result.push(message("assistant", assistant.content.into())),
                }
            }
        }
    }
    result
}

fn user_block(block: &MessageContent) -> Option<Object> {
    match block {
        MessageContent::Text { text } => Some(text_block(text)),
        MessageContent::Image { source } => {
            let source = match source {
                ImageSource::Base64 { media_type, data } => jsv::value([
                    ("type", "base64".into()),
                    ("media_type", media_type.clone().into()),
                    ("data", data.clone().into()),
                ]),
                ImageSource::Url { url } => {
                    jsv::value([("type", "url".into()), ("url", url.clone().into())])
                }
            };
            Some(jsv::object([("type", "image".into()), ("source", source)]))
        }
        MessageContent::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => {
            let mut result = jsv::object([
                ("type", "tool_result".into()),
                ("tool_use_id", to_claude_tool_id(tool_use_id).into()),
                ("content", content.clone().into()),
            ]);
            if let Some(is_error) = is_error {
                result.insert("is_error", *is_error);
            }
            Some(result)
        }
        MessageContent::ToolUse { .. } => None,
    }
}

impl Inner {
    fn build_request(
        &self,
        system_prompt: &JsString,
        messages: &[ConversationMessage],
        tools: &[ToolDefinition],
        schema: Option<&ResponseSchema>,
        max_tokens: Option<f64>,
    ) -> Result<Request, AppError> {
        let capabilities = self.capabilities.read()?;
        let wire_tools: Vec<Value> = tools
            .iter()
            .enumerate()
            .map(|(i, tool)| {
                let mut wire = jsv::object([
                    ("name", tool.name.clone().into()),
                    ("description", tool.description.clone().into()),
                    ("input_schema", tool.input_schema.clone().into()),
                ]);
                if i + 1 == tools.len() {
                    wire.insert("cache_control", ephemeral());
                }
                Value::Object(wire)
            })
            .collect();
        let max_tokens = match max_tokens {
            Some(n) if n > 0.0 => n.floor().min(capabilities.max_tokens),
            _ => capabilities.max_tokens,
        };
        let messages = build_messages(messages);
        let message_count = messages.len();
        let tool_count = wire_tools.len();
        let mut body = jsv::object([
            ("model", self.model.clone().into()),
            ("max_tokens", max_tokens.into()),
        ]);
        if !system_prompt.is_empty() {
            let mut block = text_block(system_prompt);
            block.insert("cache_control", ephemeral());
            body.insert("system", Value::Array(vec![Value::Object(block)]));
        }
        body.insert("messages", Value::Array(messages));
        if !wire_tools.is_empty() {
            body.insert("tools", Value::Array(wire_tools));
        }
        if let Some(schema) = schema
            && capabilities.structured_output == Some(true)
        {
            let format = jsv::value([
                ("type", "json_schema".into()),
                ("schema", schema.schema.clone().into()),
            ]);
            body.insert("output_config", jsv::value([("format", format)]));
        }
        Ok(Request {
            body,
            message_count,
            tool_count,
            max_tokens,
        })
    }

    fn log_call(&self, label: &str, count: usize, tools: Option<usize>) -> Result<(), AppError> {
        let mut meta = Meta::new();
        meta.insert("model", self.model.as_str());
        meta.insert("messageCount", count as f64);
        if let Some(tools) = tools {
            meta.insert("toolCount", tools as f64);
        }
        get_logger()
            .map_err(|e| AppError::new(e.to_string()))?
            .debug(label, Some(meta))
            .map_err(jsv::js_error)?;
        Ok(())
    }

    /// The console warning `messages.create` prints for a model at its end of life.
    fn warn_deprecated(&self) {
        use std::io::Write as _;
        if let Some((model, date)) = DEPRECATED_MODELS.iter().find(|(m, _)| *m == self.model) {
            let _ = writeln!(
                std::io::stderr(),
                "The model '{model}' is deprecated and will reach end-of-life on {date}\nPlease \
                 migrate to a newer model. Visit \
                 https://docs.anthropic.com/en/docs/resources/model-deprecations for more \
                 information."
            );
        }
    }

    async fn create(
        self: Rc<Self>,
        request: Request,
        options: ProviderCallOptions,
    ) -> Result<Value, AppError> {
        self.warn_deprecated();
        // The SDK refuses a reply that could take longer than its timeout.
        if (NONSTREAMING_LIMITED.contains(&self.model.as_str()) && request.max_tokens > 8192.0)
            || 3_600_000.0 * request.max_tokens / 128_000.0 > 600_000.0
        {
            return Err(AppError::new(
                "Streaming is required for operations that may take longer than 10 minutes. See \
                 https://github.com/anthropics/anthropic-sdk-typescript#long-requests for more \
                 details"
                    .to_owned(),
            ));
        }
        let body = jsv::json_stringify(&Value::Object(request.body))?;
        let signal = options.signal;
        let link = Linked::new(signal.as_ref());
        let response = self
            .sdk
            .post_message(
                body,
                &link,
                signal.as_ref(),
                false,
                options.hooks.on_backoff,
            )
            .await?;
        parsed_body(&response).await
    }

    async fn stream(
        self: Rc<Self>,
        mut request: Request,
        on_chunk: StreamCallback,
        options: ProviderCallOptions,
    ) -> Result<Value, AppError> {
        let signal = options.signal;
        let link = Linked::new(signal.as_ref());
        let result = async {
            self.warn_deprecated();
            request.body.insert("stream", true);
            let body = jsv::json_stringify(&Value::Object(request.body))?;
            let response = self
                .sdk
                .post_message(body, &link, signal.as_ref(), true, options.hooks.on_backoff)
                .await?;
            stream::final_message(response, &link, &on_chunk).await
        }
        .await;
        // `MessageStream` reports whatever failed as one of the SDK's own errors.
        result.map_err(|error| {
            if error.name == "AbortError" {
                sdk::aborted_error()
            } else {
                AppError::new(error.message)
            }
        })
    }

    async fn health_check(self: Rc<Self>) -> Result<bool, AppError> {
        match self.sdk.models_page(&[("limit", "1")], None).await {
            Ok(_) => Ok(true),
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error.message);
                let _ = get_logger_safe().warn("Claude health check failed", Some(meta));
                Ok(false)
            }
        }
    }

    async fn list_served_models(self: Rc<Self>) -> Result<Vec<ServedModel>, AppError> {
        let signal = AbortSignal::timeout(10_000.0).map_err(jsv::js_error)?;
        let mut rows = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut query = vec![("limit", "1000")];
            query.extend(after.as_deref().map(|id| ("after_id", id)));
            let page = self.sdk.models_page(&query, Some(&signal)).await?;
            let member =
                |key: &str| prop(Some(&page), key).map(|v| v.filter(|v| jsv::truthy(Some(v))));
            let data = match member("data")? {
                None => Vec::new(),
                Some(Value::Array(items)) => items.clone(),
                // A string is spread into its characters.
                Some(Value::String(text)) => char::decode_utf16(text.units().iter().copied())
                    .map(|_| Value::from(""))
                    .collect(),
                // The first page is spread into an array, the others into a call.
                Some(_) => {
                    return Err(jsv::type_error(if after.is_none() {
                        "page.data is not iterable"
                    } else {
                        "Spread syntax requires ...iterable[Symbol.iterator] to be a function"
                    }));
                }
            };
            let any = !data.is_empty();
            rows.extend(data);
            // `hasNextPage()`.
            let more = member("has_more")?.is_some();
            let cursor = member("last_id")?;
            let Some(cursor) = cursor.filter(|_| more && any) else {
                break;
            };
            after =
                Some(template_string(cursor, &mut DepthGuard::new(10_000)).map_err(jsv::js_error)?);
        }
        rows.iter().map(claude_served_model).collect()
    }
}

/// Anthropic's usage counts the uncached prompt only; here the whole prompt is summed.
fn build_usage(usage: Option<&Value>) -> Result<TokenUsage, AppError> {
    let creation = jsv::count(prop(usage, "cache_creation_input_tokens")?);
    let read = jsv::count(prop(usage, "cache_read_input_tokens")?);
    let number = |key: &str| {
        usage
            .and_then(|u| u.get(key))
            .and_then(Value::as_number)
            .unwrap_or(f64::NAN)
    };
    let input = number("input_tokens") + creation + read;
    let output = number("output_tokens");
    Ok(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output,
        cache_creation_input_tokens: (creation > 0.0).then_some(creation),
        cache_read_input_tokens: usage
            .and_then(|u| u.get("cache_read_input_tokens"))
            .and_then(Value::as_number)
            .map(|_| read),
        cache_read_field: None,
    })
}

fn parse_response(response: &Value) -> Result<ProviderResponse, AppError> {
    let content = prop(Some(response), "content")?;
    let blocks: Vec<Value> = match content {
        Some(Value::Array(items)) => items.clone(),
        // A string is iterated too: none of its characters is a block.
        Some(Value::String(_)) => Vec::new(),
        _ => {
            return Err(jsv::type_error(
                "response.content is not iterable".to_owned(),
            ));
        }
    };
    let string_of =
        |value: Option<&Value>| value.map_or_else(|| JsString::from("undefined"), jsv::text_of);
    let mut text = JsString::from("");
    let mut tool_calls = Vec::new();
    for block in &blocks {
        match prop(Some(block), "type")?.and_then(Value::as_str) {
            Some(kind) if kind.to_string_lossy() == "text" => {
                text.push(&string_of(block.get("text")));
            }
            Some(kind) if kind.to_string_lossy() == "tool_use" => {
                let input = match block.get("input") {
                    Some(Value::Object(object)) => object.clone(),
                    other => {
                        let raw = match other {
                            Some(value) => jsv::json_stringify(value)?,
                            None => "undefined".to_owned(),
                        };
                        jsv::object([("_rawArguments", raw.into())])
                    }
                };
                tool_calls.push(ToolCall {
                    id: string_of(block.get("id")).to_string_lossy(),
                    name: string_of(block.get("name")).to_string_lossy(),
                    input,
                    provider_metadata: None,
                });
            }
            _ => {}
        }
    }
    let reason = response.get("stop_reason").and_then(Value::as_str);
    let stop_reason = match reason.map(JsString::to_string_lossy).as_deref() {
        Some("tool_use") => StopReason::ToolUse,
        Some("max_tokens") => StopReason::MaxTokens,
        _ => StopReason::EndTurn,
    };
    Ok(ProviderResponse {
        text,
        tool_calls,
        stop_reason,
        usage: Some(build_usage(response.get("usage"))?),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    })
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for ClaudeProvider {
    fn name(&self) -> String {
        "claude".to_owned()
    }

    fn model(&self) -> Option<String> {
        Some(self.0.model.clone())
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities.read().unwrap_or_default()
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let options = options.unwrap_or_default();
        let inner = &self.0;
        let mut request = inner.build_request(
            system_prompt,
            &messages,
            &tools,
            options.response_schema.as_ref(),
            options.max_tokens,
        )?;
        request.max_tokens = request.max_tokens.min(CLAUDE_NONSTREAMING_MAX_TOKENS);
        request.body.insert("max_tokens", request.max_tokens);
        inner.log_call(
            "Claude API call",
            request.message_count,
            Some(request.tool_count),
        )?;
        let response = start(inner.clone().create(request, options)).await?;
        parse_response(&response)
    }

    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        Some(Box::pin(self.0.clone().health_check()))
    }

    fn list_served_models(&self) -> Option<LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        Some(Box::pin(self.0.clone().list_served_models()))
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        let inner = self.0.clone();
        Some(Box::pin(async move {
            let fallback = || {
                ["claude-opus-5", DEFAULT_CLAUDE_MODEL, "claude-haiku-4-5"]
                    .map(str::to_owned)
                    .to_vec()
            };
            Ok(match start(inner.list_served_models()).await {
                Ok(models) if !models.is_empty() => {
                    let mut ids: Vec<String> = models.into_iter().map(|m| m.id).collect();
                    ids.sort_by(|a, b| cmp16(a, b));
                    ids
                }
                _ => fallback(),
            })
        }))
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for ClaudeProvider {
    async fn chat_stream(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: StreamCallback,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let options = options.unwrap_or_default();
        let inner = &self.0;
        let request = inner.build_request(
            system_prompt,
            &messages,
            &tools,
            options.response_schema.as_ref(),
            options.max_tokens,
        )?;
        inner.log_call("Claude streaming API call", request.message_count, None)?;
        let response = start(inner.clone().stream(request, on_chunk, options)).await?;
        parse_response(&response)
    }
}
