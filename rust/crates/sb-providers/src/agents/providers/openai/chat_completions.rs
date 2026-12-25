//! `POST /chat/completions`: the request, the endpoint's corrections, and the base stream.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderResponse, ReasoningEffort, StreamCallback, TokenUsage, ToolCall,
};
use sb_contracts::agents::providers::provider_interface::{ProviderCallOptions, ResponseSchema};
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::{Meta, get_logger};
use sb_net::common::fetch_with_retry::FetchWithRetryOptions;
use sb_net::net::{Body, Response};
use sb_rt::{AbortSignal, start, yield_now};

use super::Inner;
use super::dialect::{CapArgs, StreamStyle};
use super::wire_types::{MAX_RETRIES, MAX_SSE_BUFFER_BYTES, StreamParseState, openai_stop_reason};
use crate::agents::providers::http::{self, Utf8Stream};
use crate::agents::providers::jsv::{self, first, opt};
use crate::agents::providers::openai_compat::{ToolCallAccumulator, convert_tool_definitions};
use crate::agents::providers::openai_compat::{prompt_cache_usage, take_identity};
use crate::agents::providers::reasoning_effort_rejection::{
    is_reasoning_effort_rejection, recover_reasoning_effort,
};
use crate::agents::providers::selection::model_shape::{
    is_response_format_rejection, note_response_format_refused, was_response_format_refused,
};

pub(crate) type BuildBody = Rc<dyn Fn() -> Result<Value, AppError>>;

/// What the call options give the request.
#[derive(Clone, Default)]
pub(crate) struct SendInit {
    pub signal: Option<AbortSignal>,
    pub on_backoff: Option<Rc<dyn Fn(BackoffInfo)>>,
}

impl Inner {
    /// The protected `fetchWithRetry`.
    pub(crate) async fn fetch_with_retry(
        self: Rc<Self>,
        url: String,
        init: sb_net::net::RequestInit,
        on_backoff: Option<Rc<dyn Fn(BackoffInfo)>>,
    ) -> Result<Response, AppError> {
        let pending = http::with_retry(
            &self.deps.http,
            url,
            init,
            FetchWithRetryOptions {
                max_retries: Some(MAX_RETRIES),
                caller_name: Some(self.name.clone()),
                on_backoff,
                ..FetchWithRetryOptions::default()
            },
        );
        // `return sharedFetchWithRetry(...)`: the two ticks of adopting a returned promise.
        yield_now().await;
        pending.await
    }

    /// The headers, then the body, then the request.
    async fn send(self: Rc<Self>, build: BuildBody, init: SendInit) -> Result<Response, AppError> {
        let headers = start(self.clone().headers()).await?;
        let body = jsv::json_stringify(&build()?)?;
        let url = format!("{}/chat/completions", self.base_url);
        let pending = start(self.clone().fetch_with_retry(
            url,
            http::post(headers, body, init.signal.clone()),
            init.on_backoff.clone(),
        ));
        yield_now().await;
        pending.await
    }

    /// `postChatCompletion`: the endpoint may correct the request once.
    pub(crate) async fn post_chat_completion(
        self: Rc<Self>,
        build: BuildBody,
        init: SendInit,
    ) -> Result<Response, AppError> {
        let error = match start(self.clone().send(build.clone(), init.clone())).await {
            Ok(response) => return Ok(response),
            Err(error) => error,
        };
        let asked = self.effective_reasoning_effort()?;
        let message = error.message.clone();
        let endpoint_said = || JsString::from(message.as_str()).slice(0, Some(200));
        if !was_response_format_refused(&self.capabilities)
            && is_response_format_rejection(None, &message)?
            && build()?.get("response_format").is_some()
        {
            note_response_format_refused(&self.capabilities);
            let mut meta = Meta::new();
            meta.insert("model", self.model.as_str());
            meta.insert("endpointSaid", endpoint_said());
            warn(format!("{} dropped response_format", self.name), meta)?;
            return self.resend(build, init).await;
        }
        if !self.max_tokens_param_overridden.get() && is_max_tokens_param_rejection(&message)? {
            self.max_tokens_param_overridden.set(true);
            let mut meta = Meta::new();
            meta.insert("model", self.model.as_str());
            meta.insert("endpointSaid", endpoint_said());
            warn(
                format!(
                    "{} switched its output cap to max_completion_tokens",
                    self.name
                ),
                meta,
            )?;
            return self.resend(build, init).await;
        }
        let asked = match asked {
            Some(asked)
                if self.reasoning_effort_override.borrow().is_none()
                    && is_reasoning_effort_rejection(&message).map_err(jsv::js_error)? =>
            {
                asked
            }
            _ => return Err(error),
        };
        let recovered = recover_effort(&message, &asked)?;
        *self.reasoning_effort_override.borrow_mut() = Some(recovered);
        let mut meta = Meta::new();
        meta.insert("model", self.model.as_str());
        meta.insert("rejected", asked);
        meta.insert(
            "nowUsing",
            recovered.map_or("(omitted)", |effort| effort.as_str()),
        );
        meta.insert("endpointSaid", endpoint_said());
        warn(
            format!("{} corrected its reasoning_effort", self.name),
            meta,
        )?;
        self.resend(build, init).await
    }

    /// `return send()`.
    async fn resend(
        self: Rc<Self>,
        build: BuildBody,
        init: SendInit,
    ) -> Result<Response, AppError> {
        let pending = start(self.send(build, init));
        yield_now().await;
        pending.await
    }

    /// `maxTokensParam()`.
    pub(crate) fn max_tokens_param(&self) -> &'static str {
        if self.max_tokens_param_overridden.get() || super::is_official_endpoint(&self.base_url) {
            "max_completion_tokens"
        } else {
            "max_tokens"
        }
    }

    /// `effectiveReasoningEffort()`, as the text that is sent.
    pub(crate) fn effective_reasoning_effort(&self) -> Result<Option<String>, AppError> {
        if let Some(corrected) = *self.reasoning_effort_override.borrow() {
            return Ok(corrected.map(|effort| effort.as_str().to_owned()));
        }
        Ok(match self.capabilities.read()?.reasoning_effort {
            Some(effort) => Some(effort.as_str().to_owned()),
            None => self.raw_effort.clone(),
        })
    }

    /// `buildRequestBody`, the vendor's part included.
    pub(crate) fn request_body(
        &self,
        messages: &[Value],
        tools: Option<&Value>,
        schema: Option<&ResponseSchema>,
        max_tokens: Option<f64>,
    ) -> Result<Object, AppError> {
        let capabilities = self.capabilities.read()?;
        let cap = match max_tokens {
            Some(n) if n > 0.0 => min(n, capabilities.max_tokens),
            _ => capabilities.max_tokens,
        };
        let key = self.max_tokens_param();
        let mut body = jsv::object([
            ("model", self.model.clone().into()),
            (key, cap.into()),
            ("messages", Value::Array(messages.to_vec())),
        ]);
        if let Some(tools) = tools {
            body.insert("tools", tools.clone());
        }
        if let Some(effort) = self.effective_reasoning_effort()?.filter(|e| !e.is_empty()) {
            body.insert("reasoning_effort", effort);
        }
        // Gated on the capability, not only on the caller passing a schema.
        if let Some(schema) = schema
            && self.capabilities.read()?.structured_output == Some(true)
            && !was_response_format_refused(&self.capabilities)
        {
            body.insert(
                "response_format",
                jsv::value([
                    ("type", "json_schema".into()),
                    (
                        "json_schema",
                        jsv::value([
                            ("name", schema.name.clone().into()),
                            ("schema", schema.schema.clone().into()),
                            ("strict", true.into()),
                        ]),
                    ),
                ]),
            );
        }
        self.dialect.adapt_request_body(
            &mut body,
            CapArgs {
                cap_key: self.max_tokens_param(),
                max_tokens: capabilities.max_tokens,
                disable_thinking: self.disable_thinking.get(),
            },
        );
        Ok(body)
    }

    pub(crate) fn body_builder(
        self: &Rc<Self>,
        messages: Vec<Value>,
        tools: Option<Value>,
        schema: Option<ResponseSchema>,
        max_tokens: Option<f64>,
        stream: bool,
    ) -> BuildBody {
        let this = Rc::downgrade(self);
        Rc::new(move || {
            let Some(this) = this.upgrade() else {
                return Err(AppError::new("the provider is gone"));
            };
            let mut body =
                this.request_body(&messages, tools.as_ref(), schema.as_ref(), max_tokens)?;
            if stream {
                body.insert("stream", true);
                body.insert(
                    "stream_options",
                    jsv::value([("include_usage", true.into())]),
                );
            }
            Ok(Value::Object(body))
        })
    }

    /// `chatStream` on `/chat/completions`.
    pub(crate) async fn stream_chat_completions(
        self: Rc<Self>,
        system_prompt: JsString,
        messages: Vec<
            sb_contracts::agents::providers::provider_core_interface::ConversationMessage,
        >,
        tools: Vec<sb_contracts::agents::providers::provider_core_interface::ToolDefinition>,
        on_chunk: StreamCallback,
        options: ProviderCallOptions,
    ) -> Result<ProviderResponse, AppError> {
        let wire = self.build_messages(&system_prompt, &messages);
        let wire_tools = convert_tool_definitions(&tools);
        let count = wire.len();
        let mut meta = Meta::new();
        meta.insert("model", self.model.as_str());
        meta.insert("messageCount", count as f64);
        debug(format!("{} streaming API call", self.name), meta)?;

        let build = self.body_builder(
            wire,
            wire_tools,
            options.response_schema,
            options.max_tokens,
            true,
        );
        let signal = options.signal.clone();
        let init = SendInit {
            signal: options.signal,
            on_backoff: options.hooks.on_backoff,
        };
        let response = start(self.clone().post_chat_completion(build, init)).await?;

        let gemini = self.dialect.stream_style() == StreamStyle::Gemini;
        let Some(body) = response.body.clone() else {
            return Err(AppError::new(format!(
                "{} streaming response has no body",
                self.name
            )));
        };
        let mut stream = StreamReading::default();
        let result = self
            .read_events(&body, signal.as_ref(), gemini, &mut stream, &on_chunk)
            .await;
        http::release(&body);
        result?;
        Ok(stream.finish(gemini))
    }

    async fn read_events(
        &self,
        body: &Body,
        signal: Option<&AbortSignal>,
        gemini: bool,
        stream: &mut StreamReading,
        on_chunk: &StreamCallback,
    ) -> Result<(), AppError> {
        let mut decoder = Utf8Stream::default();
        let mut buffer = String::new();
        loop {
            let read = http::read(body, signal).await;
            let Some(value) = read.map_err(http::net_error)? else {
                return Ok(());
            };
            decoder.decode(&value, &mut buffer);
            if sb_js::len16(&buffer) > MAX_SSE_BUFFER_BYTES {
                drop(body.cancel());
                let tail = if gemini {
                    ""
                } else {
                    " \u{2014} stream appears malformed"
                };
                return Err(AppError::new(format!(
                    "{} SSE buffer overflow{tail}",
                    self.name
                )));
            }
            let mut lines: Vec<&str> = buffer.split('\n').collect();
            let rest = lines.pop().unwrap_or_default().to_owned();
            for line in lines {
                if gemini {
                    let Some(data) = line.strip_prefix("data: ") else {
                        continue;
                    };
                    let data = sb_js::trim(data);
                    if data == "[DONE]" {
                        continue;
                    }
                    // Malformed chunks, and whatever throws while one is read, are ignored.
                    if let Ok(chunk) = sb_js::json::parse(data) {
                        let _ = stream.gemini_chunk(&chunk, on_chunk);
                    }
                    continue;
                }
                // Both "data: " (OpenAI) and "data:" (Kimi).
                let Some(data) = line
                    .strip_prefix("data: ")
                    .or_else(|| line.strip_prefix("data:"))
                else {
                    continue;
                };
                let data = sb_js::trim(data);
                if data == "[DONE]" {
                    continue;
                }
                let Ok(chunk) = sb_js::json::parse(data) else {
                    continue;
                };
                // A mid-stream upstream failure arrives as a chunk carrying `error`.
                if let Some(failure) = describe_chunk_failure(&chunk)? {
                    drop(body.cancel());
                    let mut message: JsString = format!("{} stream failed: ", self.name).into();
                    message.push(&failure);
                    return Err(AppError::new(message.to_string_lossy()));
                }
                // Whatever throws while the chunk is read is ignored.
                let _ = stream.chunk(self, &chunk, on_chunk);
            }
            buffer = rest;
        }
    }
}

/// `describeStreamChunkFailure`.
fn describe_chunk_failure(chunk: &Value) -> Result<Option<JsString>, AppError> {
    let error = jsv::prop(Some(chunk), "error")?;
    if jsv::truthy(error) {
        let mut out = jsv::text_or(opt(error, "code"), "error");
        out.push_str(" ");
        out.push(&jsv::text_or(opt(error, "message"), "(no detail)"));
        return Ok(Some(out));
    }
    let finish = opt(first(opt(Some(chunk), "choices")), "finish_reason").and_then(Value::as_str);
    Ok(finish
        .filter(|f| f.to_utf8().as_deref() == Some("error"))
        .map(|_| "finish_reason error".into()))
}

/// What a chat-completions stream has said so far.
struct StreamReading {
    text: JsString,
    reasoning: JsString,
    calls: ToolCallAccumulator,
    extra: Vec<(usize, Object)>,
    finish_reason: JsString,
    input_tokens: f64,
    output_tokens: f64,
    cache_share: TokenUsage,
    state: StreamParseState,
}

impl Default for StreamReading {
    fn default() -> Self {
        Self {
            text: JsString::new(),
            reasoning: JsString::new(),
            calls: ToolCallAccumulator::default(),
            extra: Vec::new(),
            finish_reason: "stop".into(),
            input_tokens: 0.0,
            output_tokens: 0.0,
            cache_share: TokenUsage::default(),
            state: StreamParseState::default(),
        }
    }
}

impl StreamReading {
    fn chunk(
        &mut self,
        provider: &Inner,
        chunk: &Value,
        on_chunk: &StreamCallback,
    ) -> Result<(), AppError> {
        let delta = opt(first(opt(Some(chunk), "choices")), "delta");
        if let Some(text) = provider.dialect.stream_text(delta, &mut self.state)
            && !text.is_empty()
        {
            self.text.push(&text);
            on_chunk(text);
        }
        if let Some(reasoning) = provider.dialect.stream_reasoning(delta, &mut self.state)
            && !reasoning.is_empty()
        {
            self.reasoning.push(&reasoning);
            // Reasoning is progress: an empty chunk says the model is alive.
            on_chunk(JsString::new());
        }
        match opt(delta, "tool_calls") {
            Some(Value::Array(calls)) if !calls.is_empty() => {
                self.calls.add(calls)?;
                on_chunk(JsString::new());
            }
            _ => {}
        }
        self.finish_and_usage(chunk);
        Ok(())
    }

    fn finish_and_usage(&mut self, chunk: &Value) {
        let finish = opt(first(opt(Some(chunk), "choices")), "finish_reason");
        if let Some(finish) = finish.filter(|f| jsv::truthy(Some(f))) {
            self.finish_reason = jsv::text_of(finish);
        }
        let usage = opt(Some(chunk), "usage");
        if jsv::truthy(usage) {
            self.input_tokens = jsv::count(opt(usage, "prompt_tokens"));
            self.output_tokens = jsv::count(opt(usage, "completion_tokens"));
            self.cache_share = TokenUsage::default();
            prompt_cache_usage(usage, &mut self.cache_share);
        }
    }

    fn gemini_chunk(&mut self, chunk: &Value, on_chunk: &StreamCallback) -> Result<(), AppError> {
        let choices = jsv::prop(Some(chunk), "choices")?;
        let delta = opt(first(choices), "delta");
        if let Some(content) = opt(delta, "content").filter(|c| jsv::truthy(Some(c))) {
            let content = jsv::text_of(content);
            self.text.push(&content);
            on_chunk(content);
        }
        if let Some(Value::Array(calls)) = opt(delta, "tool_calls")
            && !calls.is_empty()
        {
            on_chunk(JsString::new());
            for tc in calls {
                let index = jsv::prop(Some(tc), "index")?;
                let at = self.calls.slot(index);
                take_identity(self.calls.at(at), tc);
                // The other keys carry `thought_signature`.
                if let Value::Object(fields) = tc {
                    for (key, value) in fields.iter() {
                        let name = key.to_utf8();
                        if matches!(name.as_deref(), Some("index" | "id" | "function")) {
                            continue;
                        }
                        let extra = match self.extra.iter().position(|(i, _)| *i == at) {
                            Some(found) => found,
                            None => {
                                self.extra.push((at, Object::new()));
                                self.extra.len() - 1
                            }
                        };
                        self.extra[extra].1.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        self.finish_and_usage(chunk);
        Ok(())
    }

    fn finish(self, gemini: bool) -> ProviderResponse {
        let extra = self.extra;
        let reasoning = self.reasoning;
        let calls = self.calls.finished_with_slots();
        let tool_calls: Vec<ToolCall> = calls
            .into_iter()
            .enumerate()
            .map(|(index, (slot, call))| {
                let metadata = if gemini {
                    extra
                        .iter()
                        .find(|(i, _)| *i == slot)
                        .map(|(_, fields)| fields.clone())
                        .filter(|fields| !fields.is_empty())
                } else if index == 0 && !reasoning.is_empty() {
                    // The reasoning goes with the first tool call.
                    Some(jsv::object([(
                        "reasoning_content",
                        reasoning.clone().into(),
                    )]))
                } else {
                    None
                };
                super::streamed_tool_call(call, metadata)
            })
            .collect();
        let mut usage = self.cache_share;
        usage.input_tokens = self.input_tokens;
        usage.output_tokens = self.output_tokens;
        usage.total_tokens = self.input_tokens + self.output_tokens;
        let stop_reason = openai_stop_reason(Some(&self.finish_reason));
        let text = if reasoning.is_empty() || gemini {
            self.text
        } else {
            let mut text = super::reasoning_block(&reasoning);
            text.push(&self.text);
            text
        };
        super::response(text, tool_calls, stop_reason, usage)
    }
}

/// `recoverReasoningEffort`, also for a rejected value the closed type does not name.
fn recover_effort(message: &str, rejected: &str) -> Result<Option<ReasoningEffort>, AppError> {
    let recover = |r| recover_reasoning_effort(message, r).map_err(jsv::js_error);
    match ReasoningEffort::parse(rejected) {
        Some(effort) => recover(effort),
        None => Ok(recover(ReasoningEffort::High)?.or(recover(ReasoningEffort::Minimal)?)),
    }
}

/// `Math.min`.
fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

pub(crate) fn warn(message: String, meta: Meta) -> Result<(), AppError> {
    get_logger()
        .map_err(|e| AppError::new(e.to_string()))?
        .warn(message, Some(meta))
        .map_err(jsv::js_error)
}

pub(crate) fn debug(message: String, meta: Meta) -> Result<(), AppError> {
    get_logger()
        .map_err(|e| AppError::new(e.to_string()))?
        .debug(message, Some(meta))
        .map_err(jsv::js_error)
}

/// An endpoint refusing `max_tokens` and naming `max_completion_tokens` as the replacement.
fn is_max_tokens_param_rejection(message: &str) -> Result<bool, AppError> {
    let mut max_tokens = sb_js::Regex::new(r"\bmax_tokens\b", "u").map_err(jsv::js_error)?;
    let mut completion =
        sb_js::Regex::new(r"\bmax_completion_tokens\b", "u").map_err(jsv::js_error)?;
    Ok(max_tokens.test(message).map_err(jsv::js_error)?
        && completion.test(message).map_err(jsv::js_error)?)
}
