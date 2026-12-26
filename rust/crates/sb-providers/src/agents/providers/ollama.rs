//! `agents/providers/ollama.ts`: a local model over Ollama's REST API.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse, ServedModel,
    StopReason, TokenUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_js::json::{Object, Value};
use sb_js::{JsString, cmp16};
use sb_log::{Meta, get_logger, get_logger_safe};
use sb_net::net::Response;
use sb_rt::start;

use super::http::{self, Http};
use super::jsv::{self, opt, prop};
use super::openai::features;
use super::openai_compat::convert_tool_definitions;
use super::selection::model_shape::CapabilityCell;
use super::tool_pairing::repair_conversation_tool_pairing;
use super::uuid::random_uuid;

/// A local model served by Ollama.
#[derive(Clone)]
pub struct OllamaProvider(Rc<Inner>);

struct Inner {
    base_url: String,
    model: String,
    capabilities: CapabilityCell,
    http: Http,
}

impl OllamaProvider {
    /// `new OllamaProvider(model, baseUrl)`; the original defaults them to `llama3.3` and
    /// `http://localhost:11434`.
    pub fn new(model: &str, base_url: &str, http: Http) -> Self {
        Self(Rc::new(Inner {
            base_url: base_url.to_owned(),
            model: model.to_owned(),
            capabilities: CapabilityCell::new(ProviderCapabilities {
                max_tokens: 4096.0,
                streaming: false,
                structured_streaming: false,
                tool_calling: true,
                vision: false,
                system_prompt: true,
                context_window: Some(8_000.0),
                thinking_supported: Some(false),
                structured_output: None,
                reasoning_effort: None,
                // `chat` does not stream, so nothing marks the call alive before the answer.
                first_response_timeout_ms: Some(10.0 * 60.0 * 1000.0),
                special_features: Some(features(["local_inference", "custom_models"])),
            }),
            http,
        }))
    }

    pub fn capability_cell(&self) -> &CapabilityCell {
        &self.0.capabilities
    }
}

impl Inner {
    async fn tags(self: Rc<Self>) -> Result<Response, AppError> {
        let url = format!("{}/api/tags", self.base_url);
        let init = http::get(Vec::new(), Some(super::openai::timeout(5_000.0)?));
        http::fetch(&self.http, &url, init).await
    }

    async fn health_check(self: Rc<Self>) -> Result<bool, AppError> {
        match self.clone().tags().await {
            Ok(response) if response.ok() => Ok(true),
            Ok(response) => {
                let _ = get_logger_safe().warn(
                    format!(
                        "Ollama health check failed: HTTP {}",
                        sb_js::number::number_to_string(response.status)
                    ),
                    None,
                );
                Ok(false)
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("error", error.message);
                let _ = get_logger_safe().warn("Ollama health check failed", Some(meta));
                Ok(false)
            }
        }
    }

    async fn list_served_models(self: Rc<Self>) -> Result<Vec<ServedModel>, AppError> {
        let response = self.clone().tags().await?;
        if !response.ok() {
            return Err(AppError::new(format!(
                "ollama API error {}: model list refused",
                sb_js::number::number_to_string(response.status)
            )));
        }
        let data = http::json(&response).await?;
        let Some(Value::Array(models)) = prop(Some(&data), "models")? else {
            return Err(AppError::new("the model list has no `models` array"));
        };
        models
            .iter()
            .map(|m| {
                let name = prop(Some(m), "name")?;
                Ok(ServedModel {
                    id: name
                        .map(|n| jsv::text_of(n).to_string_lossy())
                        .unwrap_or_default(),
                    r#type: None,
                    created_at: None,
                    context_window: None,
                    max_output: None,
                    status: None,
                })
            })
            .collect()
    }

    /// For display: the served list, else the configured model.
    async fn list_models(self: Rc<Self>) -> Result<Vec<String>, AppError> {
        match start(self.clone().list_served_models()).await {
            Ok(models) => {
                let mut ids: Vec<String> = models.into_iter().map(|m| m.id).collect();
                ids.sort_by(|a, b| cmp16(a, b));
                Ok(ids)
            }
            Err(_) => Ok(vec![self.model.clone()]),
        }
    }
}

/// `buildMessages`.
fn build_messages(system_prompt: &JsString, messages: &[ConversationMessage]) -> Vec<Value> {
    let message = |role: &str, content: JsString| {
        jsv::value([("role", role.into()), ("content", content.into())])
    };
    let mut result = vec![message("system", system_prompt.clone())];
    for msg in &repair_conversation_tool_pairing(messages) {
        match msg {
            ConversationMessage::User(user) => match &user.content {
                UserContent::Text(text) => result.push(message("user", text.clone())),
                UserContent::Blocks(blocks) => {
                    for block in blocks {
                        match block {
                            MessageContent::Text { text } => {
                                result.push(message("user", text.clone()));
                            }
                            MessageContent::ToolResult { content, .. } => {
                                result.push(message("tool", content.clone()));
                            }
                            MessageContent::Image { .. } | MessageContent::ToolUse { .. } => {}
                        }
                    }
                }
            },
            ConversationMessage::Assistant(assistant) => {
                let calls = assistant.tool_calls.as_deref().unwrap_or_default();
                if calls.is_empty() {
                    result.push(message("assistant", assistant.content.clone()));
                    continue;
                }
                let calls = calls
                    .iter()
                    .map(|tc| {
                        jsv::value([(
                            "function",
                            jsv::value([
                                ("name", tc.name.clone().into()),
                                ("arguments", tc.input.clone().into()),
                            ]),
                        )])
                    })
                    .collect::<Vec<_>>();
                result.push(jsv::value([
                    ("role", "assistant".into()),
                    ("content", assistant.content.clone().into()),
                    ("tool_calls", Value::Array(calls)),
                ]));
            }
        }
    }
    result
}

/// `parseResponse`.
fn parse_response(data: &Value) -> Result<ProviderResponse, AppError> {
    let message = prop(Some(data), "message")?;
    let text = jsv::text_or(prop(message, "content")?, "");
    let calls = match jsv::present(opt(message, "tool_calls")) {
        None => &[][..],
        Some(Value::Array(calls)) => calls,
        Some(_) => {
            return Err(jsv::type_error(
                "(message.tool_calls ?? []).map is not a function",
            ));
        }
    };
    let tool_calls = calls
        .iter()
        .map(|tc| {
            // Unique across the conversation, not per turn.
            let id = format!("ollama-{}", random_uuid()?);
            let function = prop(Some(tc), "function")?;
            let name = prop(function, "name")?;
            let input = match opt(function, "arguments") {
                Some(Value::Object(object)) => object.clone(),
                Some(other) => {
                    let mut kept = Object::new();
                    kept.insert("_rawArguments", other.clone());
                    kept
                }
                None => Object::new(),
            };
            Ok(ToolCall {
                id,
                name: name
                    .map(|n| jsv::text_of(n).to_string_lossy())
                    .unwrap_or_default(),
                input,
                provider_metadata: None,
            })
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    let done_length = opt(Some(data), "done_reason")
        .and_then(Value::as_str)
        .is_some_and(|r| r.to_utf8().as_deref() == Some("length"));
    let stop_reason = if !tool_calls.is_empty() {
        StopReason::ToolUse
    } else if done_length {
        StopReason::MaxTokens
    } else {
        StopReason::EndTurn
    };
    let input = jsv::count(opt(Some(data), "prompt_eval_count"));
    let output = jsv::count(opt(Some(data), "eval_count"));
    Ok(super::openai::response(
        text,
        tool_calls,
        stop_reason,
        TokenUsage {
            input_tokens: input,
            output_tokens: output,
            total_tokens: input + output,
            ..TokenUsage::default()
        },
    ))
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for OllamaProvider {
    fn name(&self) -> String {
        "ollama".to_owned()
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
        let wire = build_messages(system_prompt, &messages);
        let wire_tools = convert_tool_definitions(&tools);
        let mut meta = Meta::new();
        meta.insert("model", inner.model.as_str());
        meta.insert("messageCount", wire.len() as f64);
        meta.insert("toolCount", tools.len() as f64);
        get_logger()
            .map_err(|e| AppError::new(e.to_string()))?
            .debug("Ollama API call", Some(meta))
            .map_err(jsv::js_error)?;

        let cap = inner.capabilities.read()?.max_tokens;
        // Ollama's name for the per-call cap, never above the configured one.
        let num_predict = match options.max_tokens {
            Some(n) if n > 0.0 => n.floor().min(cap),
            _ => cap,
        };
        let mut body = jsv::object([
            ("model", inner.model.clone().into()),
            ("messages", Value::Array(wire)),
            ("stream", false.into()),
            ("options", jsv::value([("num_predict", num_predict.into())])),
        ]);
        if let Some(tools) = wire_tools {
            body.insert("tools", tools);
        }
        let body = jsv::json_stringify(&Value::Object(body))?;
        let url = format!("{}/api/chat", inner.base_url);
        let init = http::post(
            http::headers([("Content-Type", "application/json")]),
            body,
            options.signal,
        );
        let response = http::fetch(&inner.http, &url, init).await?;
        if !response.ok() {
            let text = http::text(&response).await?;
            let mut message: JsString = format!(
                "Ollama API error {}: ",
                sb_js::number::number_to_string(response.status)
            )
            .into();
            message.push(&JsString::from(text.as_str()).slice(0, Some(200)));
            return Err(AppError::new(message.to_string_lossy()));
        }
        parse_response(&http::json(&response).await?)
    }

    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        Some(Box::pin(self.0.clone().health_check()))
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        Some(Box::pin(self.0.clone().list_models()))
    }

    fn list_served_models(&self) -> Option<LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        Some(Box::pin(self.0.clone().list_served_models()))
    }
}
