//! `agents/providers/openai.ts`: the OpenAI provider and the base of the OpenAI-compatible ones.

mod chat_completions;
mod dialect;
mod health_catalog;
mod history;
mod responses;
mod subscription_auth;
mod wire_types;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, ProviderCapabilities, ProviderResponse, ReasoningEffort,
    ServedModel, StopReason, StreamCallback, TokenUsage, ToolCall, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{
    IAIProvider, IStreamingProvider, ProviderCallOptions,
};
use sb_contracts::types::index::JsonObject;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Meta;
use sb_rt::{start, yield_now};

pub use dialect::{CapArgs, Dialect, OpenAiDialect, StreamStyle};
pub use history::{repair_tool_call_pairing, retained_reasoning_content, strip_reasoning_blocks};
pub use wire_types::{
    CODEX_OPENAI_BETA, CODEX_ORIGINATOR, ChatGptSubscriptionAuth, MAX_SSE_BUFFER_BYTES,
    OPENAI_CHATGPT_RESPONSES_BASE_URL, OpenAiProviderAuth, StreamParseState, openai_stop_reason,
};

pub(crate) use dialect::{
    choice_of, parse_openai_response, reply_usage, tool_call_list, truthy_text,
};
pub(crate) use health_catalog::timeout;
pub(crate) use history::{assistant_tool_call_message, remove_all};

use crate::agents::providers::http::{self, Http};
use crate::agents::providers::jsv::{self, opt, prop};
use crate::agents::providers::openai_compat::{StreamedToolCall, convert_tool_definitions};
use crate::agents::providers::selection::model_shape::CapabilityCell;
use crate::agents::providers::uuid::random_uuid;
use crate::common::cli_process::{SpawnSync, SystemSpawnSync, process_env};
use chat_completions::{SendInit, debug};
use responses::ResponsesCall;
use sb_log::runtime_paths::LiveEnv;

/// What the original takes from its globals.
#[derive(Clone)]
pub struct ProviderDeps {
    pub http: Http,
    pub env: LiveEnv,
    pub spawn_sync: Rc<dyn SpawnSync>,
}

impl Default for ProviderDeps {
    fn default() -> Self {
        Self {
            http: http::default_http(),
            env: LiveEnv::new(process_env),
            spawn_sync: Rc::new(SystemSpawnSync),
        }
    }
}

re::fixed!(OFFICIAL_REASONING_MODEL, r"^(?:o[1-9]|gpt-[5-9])", "iu");
use crate::re;

pub(crate) fn is_official_endpoint(base_url: &str) -> bool {
    sb_js::whatwg_url::parse_url(base_url, None).is_some_and(|u| u.hostname == "api.openai.com")
}

pub(crate) struct Inner {
    pub(crate) name: String,
    pub(crate) capabilities: CapabilityCell,
    pub(crate) auth: OpenAiProviderAuth,
    pub(crate) model: String,
    pub(crate) base_url: String,
    /// The model the subscription `/responses` path is pinned to.
    pub(crate) chat_gpt_model: String,
    pub(crate) last_health_detail: RefCell<Option<String>>,
    /// The codex `session_id` header, one for the life of the instance.
    pub(crate) session_id: String,
    pub(crate) codex_user_agent: RefCell<Option<String>>,
    /// `None`: never corrected. `Some(None)`: corrected to "send nothing".
    pub(crate) reasoning_effort_override: RefCell<Option<Option<ReasoningEffort>>>,
    pub(crate) max_tokens_param_overridden: Cell<bool>,
    /// MiniMax's flag, set by the fallback chain.
    pub(crate) disable_thinking: Cell<bool>,
    pub(crate) dialect: Box<dyn Dialect>,
    pub(crate) raw_effort: Option<String>,
    pub(crate) deps: ProviderDeps,
}

/// What a vendor's constructor passes to the base's.
pub struct ProviderSpec {
    pub name: String,
    pub auth: OpenAiProviderAuth,
    pub model: String,
    pub base_url: String,
    /// The subclass's own `capabilities`, which replace the base's.
    pub capabilities: Option<ProviderCapabilities>,
    pub dialect: Box<dyn Dialect>,
    /// A `reasoning_effort` the closed type cannot hold (OpenCode's uncast environment value).
    pub raw_effort: Option<String>,
}

fn base_capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        max_tokens: 4096.0,
        streaming: true,
        structured_streaming: false,
        tool_calling: true,
        vision: true,
        system_prompt: true,
        context_window: Some(1_050_000.0),
        thinking_supported: Some(false),
        structured_output: Some(true),
        reasoning_effort: None,
        first_response_timeout_ms: None,
        special_features: Some(features([
            "function_calling",
            "json_mode",
            "structured_output",
        ])),
    }
}

pub(crate) fn features<const N: usize>(list: [&str; N]) -> Vec<String> {
    list.iter().map(|f| (*f).to_owned()).collect()
}

/// The OpenAI provider, and through its [`Dialect`] every OpenAI-compatible one.
#[derive(Clone)]
pub struct OpenAiProvider(pub(crate) Rc<Inner>);

impl OpenAiProvider {
    /// `new OpenAIProvider(auth, model, baseUrl, label)`.
    pub fn new(
        auth: impl Into<OpenAiProviderAuth>,
        model: &str,
        base_url: &str,
        label: &str,
        deps: ProviderDeps,
    ) -> Result<Self, AppError> {
        Self::with_spec(
            ProviderSpec {
                name: label.to_owned(),
                auth: auth.into(),
                model: model.to_owned(),
                base_url: base_url.to_owned(),
                capabilities: None,
                dialect: Box::new(OpenAiDialect),
                raw_effort: None,
            },
            deps,
        )
    }

    pub fn with_spec(spec: ProviderSpec, deps: ProviderDeps) -> Result<Self, AppError> {
        let subscription = matches!(spec.auth, OpenAiProviderAuth::ChatGptSubscription(_));
        let base_url = if subscription {
            OPENAI_CHATGPT_RESPONSES_BASE_URL.to_owned()
        } else {
            spec.base_url
        };
        let env_model = match &spec.auth {
            OpenAiProviderAuth::ChatGptSubscription(auth)
                if auth.account_listed_model != Some(true) =>
            {
                deps.env
                    .get("OPENAI_MODEL")
                    .map(|m| sb_js::trim(&m).to_owned())
            }
            _ => None,
        };
        let chat_gpt_model = env_model
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| spec.model.clone());
        let mut capabilities = base_capabilities();
        if !subscription
            && is_official_endpoint(&base_url)
            && crate::re::test(&OFFICIAL_REASONING_MODEL, &spec.model).map_err(jsv::js_error)?
        {
            capabilities.max_tokens = wire_types::OFFICIAL_REASONING_MAX_TOKENS;
        }
        // A subclass's capabilities replace these after the base constructor returns.
        let capabilities = spec.capabilities.unwrap_or(capabilities);
        Ok(Self(Rc::new(Inner {
            name: spec.name,
            capabilities: CapabilityCell::new(capabilities),
            auth: spec.auth,
            model: spec.model,
            base_url,
            chat_gpt_model,
            last_health_detail: RefCell::new(None),
            session_id: random_uuid()?,
            codex_user_agent: RefCell::new(None),
            reasoning_effort_override: RefCell::new(None),
            max_tokens_param_overridden: Cell::new(false),
            disable_thinking: Cell::new(false),
            dialect: spec.dialect,
            raw_effort: spec.raw_effort,
            deps,
        })))
    }

    /// The reason the most recent health check failed.
    pub fn get_last_health_detail(&self) -> Option<String> {
        self.0.last_health_detail.borrow().clone()
    }

    pub fn capability_cell(&self) -> &CapabilityCell {
        &self.0.capabilities
    }

    /// MiniMax: cap the reasoning out.
    pub fn set_disable_thinking(&self, disabled: bool) {
        self.0.disable_thinking.set(disabled);
    }

    fn call(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        on_chunk: Option<StreamCallback>,
        options: ProviderCallOptions,
    ) -> ResponsesCall {
        ResponsesCall {
            system_prompt: system_prompt.clone(),
            messages,
            tools,
            on_chunk,
            signal: options.signal,
            schema: options.response_schema,
            on_backoff: options.hooks.on_backoff,
        }
    }

    /// `return this.chatViaChatGptResponses(...)`.
    async fn via_responses(&self, call: ResponsesCall) -> Result<ProviderResponse, AppError> {
        let pending = start(self.0.clone().chat_via_chat_gpt_responses(call));
        yield_now().await;
        pending.await
    }
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for OpenAiProvider {
    fn name(&self) -> String {
        self.0.name.clone()
    }

    fn last_health_detail(&self) -> Option<String> {
        self.get_last_health_detail()
    }

    fn model(&self) -> Option<String> {
        Some(self.0.model.clone())
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities.read().unwrap_or_default()
    }

    fn set_disable_thinking(&self, on: bool) {
        self.0.disable_thinking.set(on);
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
        if inner.is_subscription() {
            let call = self.call(system_prompt, messages, tools, None, options);
            return self.via_responses(call).await;
        }
        let wire = inner.build_messages(system_prompt, &messages)?;
        let wire_tools = convert_tool_definitions(&tools);
        let mut meta = Meta::new();
        meta.insert("model", inner.model.as_str());
        meta.insert("messageCount", wire.len() as f64);
        meta.insert("toolCount", tools.len() as f64);
        debug(format!("{} API call", inner.name), meta)?;

        let build = inner.body_builder(
            wire,
            wire_tools,
            options.response_schema,
            options.max_tokens,
            false,
        );
        let response = start(inner.clone().post_chat_completion(
            build,
            SendInit {
                signal: options.signal,
                on_backoff: options.hooks.on_backoff,
            },
        ))
        .await?;
        let data = http::json(&response).await?;
        inner.dialect.parse_response(&inner.name, &data)
    }

    fn health_check(&self) -> Option<LocalFuture<'_, Result<bool, AppError>>> {
        Some(Box::pin(self.0.clone().health_check()))
    }

    fn list_models(&self) -> Option<LocalFuture<'_, Result<Vec<String>, AppError>>> {
        Some(Box::pin(self.0.clone().list_models()))
    }

    fn list_served_models(&self) -> Option<LocalFuture<'_, Result<Vec<ServedModel>, AppError>>> {
        Some(Box::pin(self.0.clone().served_models()))
    }

    fn as_streaming(self: Rc<Self>) -> Option<Rc<dyn IStreamingProvider>> {
        Some(self)
    }
}

#[async_trait::async_trait(?Send)]
impl IStreamingProvider for OpenAiProvider {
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
        if inner.is_subscription() && inner.dialect.stream_style() == StreamStyle::Base {
            let call = self.call(system_prompt, messages, tools, Some(on_chunk), options);
            return self.via_responses(call).await;
        }
        inner
            .clone()
            .stream_chat_completions(system_prompt.clone(), messages, tools, on_chunk, options)
            .await
    }
}

impl Inner {
    /// `buildHeaders()`, the class's own.
    pub(crate) async fn headers(self: Rc<Self>) -> Result<Vec<(String, String)>, AppError> {
        if !self.dialect.overrides_headers() {
            return self.base_headers().await;
        }
        let mut headers = start(self.clone().base_headers()).await?;
        self.dialect.adapt_headers(&mut headers);
        Ok(headers)
    }

    /// `buildMessages`, the class's own.
    pub(crate) fn build_messages(
        &self,
        system_prompt: &JsString,
        messages: &[ConversationMessage],
    ) -> Result<Vec<Value>, AppError> {
        let prompt = self
            .dialect
            .system_prompt(system_prompt, self.disable_thinking.get());
        let mut wire = history::build_messages(&prompt, messages, |msg: &AssistantMessage| {
            self.dialect.assistant_tool_call_message(msg, &self.model)
        });
        self.dialect.adapt_messages(&mut wire)?;
        Ok(wire)
    }
}

/// Object spread: a key already there keeps its place.
pub(crate) fn set_header(headers: &mut Vec<(String, String)>, name: &str, value: &str) {
    match headers.iter_mut().find(|(k, _)| k == name) {
        Some((_, old)) => value.clone_into(old),
        None => headers.push((name.to_owned(), value.to_owned())),
    }
}

/// `JSON.parse(arguments)`, which reads `String(arguments)`, else `{ _rawArguments: arguments }`.
pub(crate) fn parse_tool_arguments(raw: Option<&Value>) -> Value {
    if let Some(raw) = raw.filter(|raw| !matches!(raw, Value::Undefined))
        && let Ok(parsed) = sb_js::json::parse_js(&jsv::text_of(raw))
    {
        return parsed;
    }
    let mut kept = Object::new();
    kept.insert("_rawArguments", raw.cloned().unwrap_or(Value::Undefined));
    Value::Object(kept)
}

/// One entry of a reply's `tool_calls`.
pub(crate) fn tool_call_of(tc: &Value, metadata: Option<JsonObject>) -> Result<ToolCall, AppError> {
    let function = prop(Some(tc), "function")?;
    let arguments = prop(function, "arguments")?;
    Ok(ToolCall {
        id: opt(Some(tc), "id").cloned().unwrap_or(Value::Undefined),
        name: opt(function, "name")
            .map(|name| jsv::text_of(name).to_string_lossy())
            .unwrap_or_default(),
        input: parse_tool_arguments(arguments),
        provider_metadata: metadata,
    })
}

/// A call a stream built up, as the reply states it.
pub(crate) fn streamed_tool_call(call: StreamedToolCall, metadata: Option<JsonObject>) -> ToolCall {
    let text = |v: Option<&Value>| {
        v.map(|v| jsv::text_of(v).to_string_lossy())
            .unwrap_or_default()
    };
    ToolCall {
        id: call.id.unwrap_or_else(|| "".into()),
        name: text(call.name.as_ref()),
        input: parse_tool_arguments(Some(&Value::String(call.arguments))),
        provider_metadata: metadata,
    }
}

/// `<reasoning>` around the reasoning, before the visible text.
pub(crate) fn reasoning_block(reasoning: &JsString) -> JsString {
    let mut block: JsString = "<reasoning>\n".into();
    block.push(reasoning);
    block.push_str("\n</reasoning>\n\n");
    block
}

pub(crate) fn response(
    text: JsString,
    tool_calls: Vec<ToolCall>,
    stop_reason: StopReason,
    usage: TokenUsage,
) -> ProviderResponse {
    ProviderResponse {
        text,
        tool_calls,
        stop_reason,
        usage: Some(usage),
        served_by: None,
        meta: None,
        auxiliary_usage: None,
    }
}
