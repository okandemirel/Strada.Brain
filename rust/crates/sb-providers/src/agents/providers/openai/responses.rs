//! `POST /responses`, the path of a ChatGPT/Codex subscription.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, MessageContent, ProviderResponse, StopReason, StreamCallback, TokenUsage,
    ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::ResponseSchema;
use sb_contracts::common::fetch_with_retry::BackoffInfo;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_js::number::number_to_string;
use sb_log::{Meta, get_logger};
use sb_net::net::{Body, Response};
use sb_rt::{AbortSignal, start, yield_now};

use super::Inner;
use super::chat_completions::debug;
use super::history::image_url;
use super::wire_types::MAX_SSE_BUFFER_BYTES;
use crate::agents::providers::http::{self, Utf8Stream};
use crate::agents::providers::jsv::{self, opt, prop};
use crate::agents::providers::tool_pairing::repair_conversation_tool_pairing;

/// What one request of this path is made from.
pub(crate) struct ResponsesCall {
    pub system_prompt: JsString,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<ToolDefinition>,
    pub on_chunk: Option<StreamCallback>,
    pub signal: Option<AbortSignal>,
    pub schema: Option<ResponseSchema>,
    pub on_backoff: Option<Rc<dyn Fn(BackoffInfo)>>,
}

impl Inner {
    pub(crate) async fn chat_via_chat_gpt_responses(
        self: Rc<Self>,
        call: ResponsesCall,
    ) -> Result<ProviderResponse, AppError> {
        get_logger().map_err(|e| AppError::new(e.to_string()))?;
        let call = Rc::new(call);
        let outcome = self.clone().send_with_refresh(call.clone()).await;
        let response = match outcome {
            Ok(response) => response,
            Err(error) => return Err(self.rewrite_model_rejection(error)?),
        };
        if !response.ok() {
            let detail = start(self.clone().describe_health_failure(response)).await?;
            return Err(AppError::new(format!("{} {detail}", self.name)));
        }
        let mut meta = Meta::new();
        meta.insert("model", self.model.as_str());
        meta.insert("messageCount", call.messages.len() as f64);
        meta.insert("toolCount", call.tools.len() as f64);
        debug(
            format!("{} ChatGPT/Codex subscription API call", self.name),
            meta,
        )?;

        let Some(body) = response.body.clone() else {
            return Err(AppError::new(format!(
                "{} subscription streaming response has no body",
                self.name
            )));
        };
        let listener = call.signal.as_ref().and_then(|signal| {
            let cancelled = body.clone();
            if signal.aborted() {
                drop(cancelled.cancel());
                None
            } else {
                Some(signal.add_listener(move |_| {
                    drop(cancelled.cancel());
                    Ok(())
                }))
            }
        });
        let state = RefCell::new(ResponsesStream::default());
        let result = self.read_frames(&body, &call, &state).await;
        if let (Some(signal), Some(id)) = (&call.signal, listener) {
            signal.remove_listener(id);
        }
        http::release(&body);
        result?;
        if call.signal.as_ref().is_some_and(AbortSignal::aborted) {
            return Err(AppError {
                name: "AbortError".to_owned(),
                ..AppError::new("ChatGPT subscription stream aborted")
            });
        }
        Ok(state.into_inner().finish())
    }

    /// The send, repeated once after a token refresh when the server refused the token.
    async fn send_with_refresh(
        self: Rc<Self>,
        call: Rc<ResponsesCall>,
    ) -> Result<Response, AppError> {
        match start(self.clone().send_responses(call.clone())).await {
            Ok(response) => Ok(response),
            Err(error) => {
                if !is_auth_status_error(&error.message)?
                    || !start(self.clone().try_refresh_chat_gpt_token()).await?
                {
                    return Err(error);
                }
                start(self.clone().send_responses(call)).await
            }
        }
    }

    async fn send_responses(self: Rc<Self>, call: Rc<ResponsesCall>) -> Result<Response, AppError> {
        let headers = start(self.clone().headers()).await?;
        let body = jsv::json_stringify(&Value::Object(self.responses_request(&call)?))?;
        let url = format!("{}/responses", self.base_url);
        let pending = start(self.clone().fetch_with_retry(
            url,
            http::post(headers, body, call.signal.clone()),
            call.on_backoff.clone(),
        ));
        yield_now().await;
        pending.await
    }

    /// `buildChatGptResponsesRequest`.
    fn responses_request(&self, call: &ResponsesCall) -> Result<Object, AppError> {
        let mut body = jsv::object([
            ("model", self.chat_gpt_model.clone().into()),
            ("instructions", call.system_prompt.clone().into()),
            ("input", Value::Array(input_items(&call.messages)?)),
            ("reasoning", jsv::value([("summary", "auto".into())])),
            ("store", false.into()),
            ("stream", true.into()),
        ]);
        if !call.tools.is_empty() {
            body.insert(
                "tools",
                Value::Array(
                    call.tools
                        .iter()
                        .map(|tool| {
                            jsv::value([
                                ("type", "function".into()),
                                ("name", tool.name.clone().into()),
                                ("description", tool.description.clone().into()),
                                ("parameters", tool.input_schema.clone().into()),
                            ])
                        })
                        .collect(),
                ),
            );
            body.insert("tool_choice", "auto");
        }
        if let Some(schema) = &call.schema
            && self.capabilities.read()?.structured_output == Some(true)
        {
            body.insert(
                "text",
                jsv::value([(
                    "format",
                    jsv::value([
                        ("type", "json_schema".into()),
                        ("name", schema.name.clone().into()),
                        ("schema", schema.schema.clone().into()),
                        ("strict", true.into()),
                    ]),
                )]),
            );
        }
        Ok(body)
    }

    async fn read_frames(
        &self,
        body: &Body,
        call: &ResponsesCall,
        state: &RefCell<ResponsesStream>,
    ) -> Result<(), AppError> {
        let mut decoder = Utf8Stream::default();
        let mut buffer = String::new();
        loop {
            if call.signal.as_ref().is_some_and(AbortSignal::aborted) {
                return Ok(());
            }
            let Some(value) = body.read().await.map_err(http::net_error)? else {
                if !sb_js::trim(&buffer).is_empty() {
                    self.process_frame(&buffer, call, state)?;
                }
                return Ok(());
            };
            decoder.decode(&value, &mut buffer);
            if sb_js::len16(&buffer) > MAX_SSE_BUFFER_BYTES {
                drop(body.cancel());
                return Err(AppError::new(format!(
                    "{} SSE buffer overflow \u{2014} stream appears malformed",
                    self.name
                )));
            }
            let mut frames: Vec<&str> = buffer.split("\n\n").collect();
            let rest = frames.pop().unwrap_or_default().to_owned();
            for frame in frames {
                self.process_frame(frame, call, state)?;
            }
            buffer = rest;
        }
    }

    fn process_frame(
        &self,
        frame: &str,
        call: &ResponsesCall,
        state: &RefCell<ResponsesStream>,
    ) -> Result<(), AppError> {
        let Some((event, data)) = parse_sse_frame(frame) else {
            return Ok(());
        };
        let event = event.as_str();
        let data = Some(&data);
        let heartbeat = || {
            if let Some(on_chunk) = &call.on_chunk {
                on_chunk(JsString::new());
            }
        };
        if event == "response.failed" || event == "error" {
            let failure = jsv::present(opt(prop_response(data)?, "error")).or(data);
            let mut message: JsString = format!("{} stream failed: ", self.name).into();
            message.push(&jsv::text_or(prop(failure, "code")?, event));
            message.push_str(" ");
            message.push(&jsv::text_or(prop(failure, "message")?, "(no detail)"));
            return Err(AppError::new(message.to_string_lossy()));
        }
        if event == "keepalive" || event == "response.reasoning_summary_text.delta" {
            heartbeat();
            return Ok(());
        }
        if event == "response.output_text.delta"
            && let Some(Value::String(delta)) = prop(data, "delta")?
        {
            state.borrow_mut().text.push(delta);
            if let Some(on_chunk) = &call.on_chunk {
                on_chunk(delta.clone());
            }
            return Ok(());
        }
        if event == "response.output_item.added" || event == "response.output_item.done" {
            let item = prop(data, "item")?;
            if is_function_call(item) {
                heartbeat();
                state.borrow_mut().set_call(item);
                return Ok(());
            }
        }
        if event == "response.function_call_arguments.delta"
            && let (Some(Value::String(id)), Some(Value::String(delta))) =
                (prop(data, "item_id")?, opt(data, "delta"))
        {
            heartbeat();
            state.borrow_mut().add_arguments(id, delta);
            return Ok(());
        }
        if (event == "response.completed" || event == "response.incomplete")
            && jsv::truthy(prop(data, "response")?)
        {
            state.borrow_mut().complete(event, opt(data, "response"))?;
        }
        Ok(())
    }
}

/// `data.response`, which throws where `data` is `null`.
fn prop_response(data: Option<&Value>) -> Result<Option<&Value>, AppError> {
    prop(data, "response")
}

fn is_function_call(item: Option<&Value>) -> bool {
    opt(item, "type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.to_utf8().as_deref() == Some("function_call"))
}

/// A frame's event name and data, or nothing.
fn parse_sse_frame(frame: &str) -> Option<(String, Value)> {
    let mut event = "";
    let mut data: Vec<&str> = Vec::new();
    for line in frame
        .split('\n')
        .map(sb_js::trim_end)
        .filter(|l| !l.is_empty())
    {
        if let Some(name) = line.strip_prefix("event:") {
            event = sb_js::trim(name);
        } else if let Some(rest) = line.strip_prefix("data:") {
            data.push(sb_js::trim_start(rest));
        }
    }
    if event.is_empty() || data.is_empty() {
        return None;
    }
    let parsed = sb_js::json::parse(&data.join("\n")).ok()?;
    Some((event.to_owned(), parsed))
}

struct ResponsesCallState {
    id: Value,
    name: Value,
    arguments: Value,
}

#[derive(Default)]
struct ResponsesStream {
    text: JsString,
    calls: Vec<(Value, ResponsesCallState)>,
    usage: TokenUsage,
    incomplete: Option<JsString>,
}

impl ResponsesStream {
    /// `Map.set`: a key already there keeps its place.
    fn set(&mut self, key: Value, call: ResponsesCallState) {
        match self.calls.iter_mut().find(|(k, _)| *k == key) {
            Some((_, old)) => *old = call,
            None => self.calls.push((key, call)),
        }
    }

    fn set_call(&mut self, item: Option<&Value>) {
        let id = opt(item, "id").cloned().unwrap_or(Value::Undefined);
        let call = ResponsesCallState {
            id: jsv::present(opt(item, "call_id"))
                .cloned()
                .unwrap_or_else(|| id.clone()),
            name: jsv::present(opt(item, "name"))
                .cloned()
                .unwrap_or_else(|| "".into()),
            arguments: jsv::present(opt(item, "arguments"))
                .cloned()
                .unwrap_or_else(|| "".into()),
        };
        self.set(id, call);
    }

    fn add_arguments(&mut self, id: &JsString, delta: &JsString) {
        let key = Value::String(id.clone());
        match self.calls.iter_mut().find(|(k, _)| *k == key) {
            Some((_, call)) => {
                let mut joined = jsv::text_of(&call.arguments);
                joined.push(delta);
                call.arguments = joined.into();
            }
            None => self.calls.push((
                key.clone(),
                ResponsesCallState {
                    id: key,
                    name: "".into(),
                    arguments: delta.clone().into(),
                },
            )),
        }
    }

    fn complete(&mut self, event: &str, response: Option<&Value>) -> Result<(), AppError> {
        if event == "response.incomplete" {
            self.incomplete = Some(jsv::text_or(
                opt(opt(response, "incomplete_details"), "reason"),
                "unknown",
            ));
        }
        let usage = opt(response, "usage");
        let cached =
            opt(opt(usage, "input_tokens_details"), "cached_tokens").and_then(Value::as_number);
        self.usage = TokenUsage {
            input_tokens: jsv::count(opt(usage, "input_tokens")),
            output_tokens: jsv::count(opt(usage, "output_tokens")),
            total_tokens: jsv::count(opt(usage, "total_tokens")),
            cache_read_input_tokens: cached,
            ..TokenUsage::default()
        };
        let output = jsv::present(opt(response, "output"));
        if self.text.is_empty() {
            self.text = response_text(output)?;
        }
        for item in iterate(output, None)? {
            let kind = prop(Some(item), "type")?;
            if kind
                .and_then(Value::as_str)
                .and_then(JsString::to_utf8)
                .as_deref()
                != Some("function_call")
            {
                continue;
            }
            let id = opt(Some(item), "id").cloned().unwrap_or(Value::Undefined);
            let call = ResponsesCallState {
                id: opt(Some(item), "call_id")
                    .cloned()
                    .unwrap_or(Value::Undefined),
                name: opt(Some(item), "name").cloned().unwrap_or(Value::Undefined),
                arguments: jsv::present(opt(Some(item), "arguments"))
                    .cloned()
                    .unwrap_or_else(|| "".into()),
            };
            self.set(id, call);
        }
        Ok(())
    }

    fn finish(self) -> ProviderResponse {
        let tool_calls: Vec<ToolCall> = self
            .calls
            .into_iter()
            .map(|(_, call)| call)
            .filter(|call| jsv::truthy(Some(&call.id)) && jsv::truthy(Some(&call.name)))
            .map(|call| ToolCall {
                id: jsv::text_of(&call.id).to_string_lossy(),
                name: jsv::text_of(&call.name).to_string_lossy(),
                input: super::parse_tool_arguments(Some(&call.arguments)),
                provider_metadata: None,
            })
            .collect();
        let truncated = self
            .incomplete
            .is_some_and(|r| r.to_utf8().as_deref() == Some("max_output_tokens"));
        let stop_reason = if truncated {
            StopReason::MaxTokens
        } else if !tool_calls.is_empty() {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        };
        super::response(self.text, tool_calls, stop_reason, self.usage)
    }
}

/// `for (const item of value ?? [])`: an array, or a string's characters.
/// `what` names a plain variable; an expression is described by its value.
fn iterate<'a>(value: Option<&'a Value>, what: Option<&str>) -> Result<&'a [Value], AppError> {
    match value {
        None => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        // A string's characters have no `type`, so none of them is an item.
        Some(Value::String(_)) => Ok(&[]),
        Some(value) => Err(jsv::type_error(match (what, value) {
            (Some(what), _) => format!("{what} is not iterable"),
            (None, Value::Number(n)) => unlisted(&format!("number {}", number_to_string(*n))),
            (None, Value::Bool(b)) => unlisted(&format!("boolean {b}")),
            (None, _) => unlisted("object"),
        })),
    }
}

fn unlisted(value: &str) -> String {
    format!("{value} is not iterable (cannot read property Symbol(Symbol.iterator))")
}

/// `extractChatGptResponseText`.
fn response_text(output: Option<&Value>) -> Result<JsString, AppError> {
    let mut text = JsString::new();
    for item in iterate(output.filter(|o| jsv::truthy(Some(o))), Some("output"))? {
        let kind = prop(Some(item), "type")?;
        if kind
            .and_then(Value::as_str)
            .and_then(JsString::to_utf8)
            .as_deref()
            != Some("message")
        {
            continue;
        }
        for part in iterate(jsv::present(opt(Some(item), "content")), None)? {
            let kind = prop(Some(part), "type")?;
            if kind
                .and_then(Value::as_str)
                .and_then(JsString::to_utf8)
                .as_deref()
                == Some("output_text")
                && let Some(Value::String(t)) = opt(Some(part), "text")
            {
                text.push(t);
            }
        }
    }
    Ok(text)
}

/// `buildChatGptInput`.
fn input_items(messages: &[ConversationMessage]) -> Result<Vec<Value>, AppError> {
    let mut items = Vec::new();
    for msg in &repair_conversation_tool_pairing(messages) {
        let user = match msg {
            ConversationMessage::Assistant(assistant) => {
                if !assistant.content.is_empty() {
                    items.push(jsv::value([
                        ("role", "assistant".into()),
                        (
                            "content",
                            Value::Array(vec![jsv::value([
                                ("type", "output_text".into()),
                                ("text", assistant.content.clone().into()),
                            ])]),
                        ),
                    ]));
                }
                for call in assistant.tool_calls.as_deref().unwrap_or_default() {
                    let arguments = jsv::json_stringify(&Value::Object(call.input.clone()))?;
                    items.push(jsv::value([
                        ("type", "function_call".into()),
                        ("call_id", call.id.clone().into()),
                        ("name", call.name.clone().into()),
                        ("arguments", arguments.into()),
                    ]));
                }
                continue;
            }
            ConversationMessage::User(user) => user,
        };
        let blocks = match &user.content {
            UserContent::Text(text) => {
                items.push(jsv::value([
                    ("role", "user".into()),
                    (
                        "content",
                        Value::Array(vec![jsv::value([
                            ("type", "input_text".into()),
                            ("text", text.clone().into()),
                        ])]),
                    ),
                ]));
                continue;
            }
            UserContent::Blocks(blocks) => blocks,
        };
        let mut parts = Vec::new();
        for block in blocks {
            match block {
                MessageContent::Text { text } => parts.push(jsv::value([
                    ("type", "input_text".into()),
                    ("text", text.clone().into()),
                ])),
                MessageContent::Image { source } => parts.push(jsv::value([
                    ("type", "input_image".into()),
                    ("image_url", image_url(source).into()),
                ])),
                MessageContent::ToolResult {
                    tool_use_id,
                    content,
                    ..
                } => items.push(jsv::value([
                    ("type", "function_call_output".into()),
                    ("call_id", tool_use_id.clone().into()),
                    ("output", content.clone().into()),
                ])),
                MessageContent::ToolUse { .. } => {}
            }
        }
        if !parts.is_empty() {
            items.push(jsv::value([
                ("role", "user".into()),
                ("content", Value::Array(parts)),
            ]));
        }
    }
    Ok(items)
}

/// A `fetchWithRetry` error for an HTTP 401/403.
fn is_auth_status_error(message: &str) -> Result<bool, AppError> {
    let mut re = sb_js::Regex::new(r"\bAPI error 40[13]\b", "u").map_err(jsv::js_error)?;
    re.test(message).map_err(jsv::js_error)
}
