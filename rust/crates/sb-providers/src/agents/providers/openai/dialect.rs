//! What a vendor's subclass overrides. Every method defaults to the base class's behaviour.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ProviderResponse, ServedModel, TokenUsage,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::history;
use super::wire_types::{StreamParseState, openai_stop_reason};
use crate::agents::providers::jsv::{self, opt, prop};
use crate::agents::providers::openai_compat::prompt_cache_usage;

/// Which `chatStream` loop a class has.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StreamStyle {
    Base,
    /// Gemini's override: `data: ` lines only, the extra keys of a tool call kept.
    Gemini,
}

pub trait Dialect {
    /// `buildAssistantToolCallMessage`.
    fn assistant_tool_call_message(&self, msg: &AssistantMessage, _model: &str) -> Object {
        history::assistant_tool_call_message(msg, |_, _| {})
    }

    /// What `buildMessages` does before calling the base.
    fn system_prompt(&self, system_prompt: &JsString, _disable_thinking: bool) -> JsString {
        system_prompt.clone()
    }

    /// What `buildMessages` does to the base's result.
    fn adapt_messages(&self, _messages: &mut Vec<Value>) -> Result<(), AppError> {
        Ok(())
    }

    /// Whether the class overrides `buildHeaders`: its own `await` of the base's.
    fn overrides_headers(&self) -> bool {
        false
    }

    fn overrides_served_models(&self) -> bool {
        false
    }

    /// Headers added after the base's (object spread: a key already there keeps its place).
    fn adapt_headers(&self, _headers: &mut Vec<(String, String)>) {}

    /// What `buildRequestBody` does after calling the base.
    fn adapt_request_body(&self, _body: &mut Object, _cap: CapArgs<'_>) {}

    fn stream_text(
        &self,
        delta: Option<&Value>,
        _state: &mut StreamParseState,
    ) -> Option<JsString> {
        truthy_text(opt(delta, "content"))
    }

    fn stream_reasoning(
        &self,
        delta: Option<&Value>,
        _state: &mut StreamParseState,
    ) -> Option<JsString> {
        jsv::present(opt(delta, "reasoning_content"))
            .or_else(|| opt(delta, "reasoning"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .cloned()
    }

    /// `parseResponse`.
    fn parse_response(&self, name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        parse_openai_response(name, data)
    }

    fn stream_style(&self) -> StreamStyle {
        StreamStyle::Base
    }

    /// MiniMax has no `/models`: its health check is a one-token completion.
    fn health_by_completion(&self) -> bool {
        false
    }

    /// What `listServedModels` does to the base's list.
    fn adapt_served_models(&self, _models: &mut [ServedModel]) {}

    /// `listModels`' static list, taken when the base gives one entry or none.
    fn fallback_models(&self) -> Option<&'static [&'static str]> {
        None
    }
}

/// What `buildRequestBody` of a subclass reads besides the body.
pub struct CapArgs<'a> {
    /// `this.maxTokensParam()`.
    pub cap_key: &'a str,
    pub max_tokens: f64,
    pub disable_thinking: bool,
}

/// The class itself: no overrides.
pub struct OpenAiDialect;

impl Dialect for OpenAiDialect {}

/// `(delta?.content as string) || undefined`.
pub(crate) fn truthy_text(value: Option<&Value>) -> Option<JsString> {
    value.filter(|v| jsv::truthy(Some(v))).map(jsv::text_of)
}

/// A response's `choices[0]` and its `message`, read the way every `parseResponse` reads them.
pub(crate) fn choice_of<'a>(
    name: &str,
    data: &'a Value,
) -> Result<(&'a Value, Option<&'a Value>), AppError> {
    let choices = prop(Some(data), "choices")?;
    let choice = prop(choices, "0")?.or_else(|| jsv::first(choices));
    // A string has a first character, which has no `message`.
    let choice = choice.or_else(|| choices.filter(|c| matches!(c, Value::String(_))));
    let Some(choice) = choice.filter(|c| jsv::truthy(Some(c))) else {
        return Err(AppError::new(format!("{name} returned empty choices")));
    };
    Ok((choice, opt(Some(choice), "message")))
}

/// `(message.tool_calls ?? [])`, as something `.map` can be called on.
pub(crate) fn tool_call_list(message: Option<&Value>) -> Result<&[Value], AppError> {
    let calls = prop(message, "tool_calls")?;
    match jsv::present(calls) {
        None => Ok(&[]),
        Some(Value::Array(calls)) => Ok(calls),
        Some(_) => Err(jsv::type_error(
            "(message.tool_calls ?? []).map is not a function",
        )),
    }
}

/// The `usage` of a parsed reply as the OpenAI shape states it; `total` when the vendor's
/// `total_tokens` stands for the sum.
pub(crate) fn reply_usage(data: &Value, prefer_total: bool) -> TokenUsage {
    let usage = opt(Some(data), "usage");
    let input = jsv::count(opt(usage, "prompt_tokens"));
    let output = jsv::count(opt(usage, "completion_tokens"));
    let total = prefer_total
        .then(|| jsv::present(opt(usage, "total_tokens")))
        .flatten()
        .map_or(input + output, |total| jsv::count(Some(total)));
    let mut out = TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: total,
        ..TokenUsage::default()
    };
    prompt_cache_usage(usage, &mut out);
    out
}

/// `OpenAIProvider.parseResponse`.
pub(crate) fn parse_openai_response(
    name: &str,
    data: &Value,
) -> Result<ProviderResponse, AppError> {
    let (choice, message) = choice_of(name, data)?;
    let text = jsv::text_or(prop(message, "content")?, "");
    let tool_calls = tool_call_list(message)?
        .iter()
        .map(|tc| super::tool_call_of(tc, None))
        .collect::<Result<Vec<_>, _>>()?;
    let stop_reason =
        openai_stop_reason(opt(Some(choice), "finish_reason").and_then(Value::as_str));
    Ok(super::response(
        text,
        tool_calls,
        stop_reason,
        reply_usage(data, false),
    ))
}
