//! `agents/providers/minimax.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ProviderResponse,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::jsv::{self, opt, prop};
use super::openai::{
    CapArgs, Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, StreamParseState, choice_of,
    features, openai_stop_reason, reasoning_block, reply_usage, response, strip_reasoning_blocks,
    tool_call_list, tool_call_of, truthy_text,
};

/// `(contextWindow, maxTokens)`; any other model takes MiniMax-M2.7's.
fn model_spec(model: &str) -> (f64, f64) {
    match model {
        "MiniMax-M2.5" | "MiniMax-M2.5-highspeed" => (196_608.0, 65_536.0),
        _ => (204_800.0, 131_072.0),
    }
}

const NO_THINKING: &str = "\n\n[IMPORTANT: Respond directly and concisely. Do NOT use extended thinking or reasoning. Keep your answer brief.]";

const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

struct MiniMaxDialect;

impl Dialect for MiniMaxDialect {
    fn system_prompt(&self, system_prompt: &JsString, disable_thinking: bool) -> JsString {
        let mut prompt = system_prompt.clone();
        if disable_thinking {
            prompt.push_str(NO_THINKING);
        }
        prompt
    }

    /// `reasoning_details` must not be sent back.
    fn adapt_messages(&self, messages: &mut Vec<Value>) -> Result<(), AppError> {
        strip_reasoning_blocks(messages);
        Ok(())
    }

    /// With thinking off, the output is capped to discourage long reasoning.
    fn adapt_request_body(&self, body: &mut Object, cap: CapArgs<'_>) {
        if !cap.disable_thinking {
            return;
        }
        let current = jsv::present(body.get(cap.cap_key))
            .and_then(Value::as_number)
            .unwrap_or(cap.max_tokens);
        let capped = if current.is_nan() {
            current
        } else {
            current.min(4096.0)
        };
        body.insert(cap.cap_key, capped);
    }

    /// `<think>` blocks in the content stay out of the visible stream. The state is the
    /// stream's, never the provider's: chains share a provider across streams.
    fn stream_text(&self, delta: Option<&Value>, state: &mut StreamParseState) -> Option<JsString> {
        let text = truthy_text(opt(delta, "content"))?;
        let lossy = text.to_string_lossy();
        let was_in_think = state.in_think_block;
        let opens = lossy.contains(OPEN);
        let closes = lossy.contains(CLOSE);
        if opens {
            state.in_think_block = true;
        }
        if closes {
            state.in_think_block = false;
        }
        if was_in_think && !closes {
            return None;
        }
        // Closed here: only what follows the last `</think>` is visible.
        if closes {
            let close: Vec<u16> = CLOSE.encode_utf16().collect();
            let units = text.units();
            let after = units
                .windows(close.len())
                .enumerate()
                .fold((0, 0), |(found, next), (at, window)| {
                    if at >= next && window == close {
                        (at + close.len(), at + close.len())
                    } else {
                        (found, next)
                    }
                })
                .0;
            let tail = sb_js::trim_units(units.get(after..).unwrap_or_default());
            return (!tail.is_empty()).then(|| JsString::from_units(tail.to_vec()));
        }
        if opens {
            return None;
        }
        Some(text)
    }

    fn stream_reasoning(
        &self,
        delta: Option<&Value>,
        state: &mut StreamParseState,
    ) -> Option<JsString> {
        if let Some(details) = truthy_text(opt(delta, "reasoning_details")) {
            return Some(details);
        }
        let text = truthy_text(opt(delta, "content"))?;
        if !state.in_think_block && !text.to_string_lossy().contains(OPEN) {
            return None;
        }
        // Up to and including `</think>`; what follows is the visible text's.
        let close: JsString = CLOSE.into();
        Some(match text.last_index_of(&close, None) {
            Some(at) => JsString::from_units(
                text.units()
                    .get(..at + close.len())
                    .unwrap_or_default()
                    .to_vec(),
            ),
            None => text,
        })
    }

    /// MiniMax has no `/models`.
    fn health_by_completion(&self) -> bool {
        true
    }

    fn parse_response(&self, _name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        let (choice, message) = choice_of("MiniMax", data)?;
        let reasoning = prop(message, "reasoning_details")?;
        let content = jsv::text_or(opt(message, "content"), "");
        let text = match reasoning.filter(|r| jsv::truthy(Some(r))) {
            Some(reasoning) => {
                let mut text = reasoning_block(&jsv::text_of(reasoning));
                text.push(&content);
                text
            }
            None => content,
        };
        let tool_calls = tool_call_list(message)?
            .iter()
            .map(|tc| tool_call_of(tc, None))
            .collect::<Result<Vec<_>, _>>()?;
        let stop_reason =
            openai_stop_reason(opt(Some(choice), "finish_reason").and_then(Value::as_str));
        Ok(response(
            text,
            tool_calls,
            stop_reason,
            reply_usage(data, true),
        ))
    }
}

/// `new MiniMaxProvider(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    let (context_window, max_tokens) = model_spec(model);
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "MiniMax".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: false,
                system_prompt: true,
                context_window: Some(context_window),
                thinking_supported: Some(true),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["reasoning_details"])),
            }),
            dialect: Box::new(MiniMaxDialect),
            raw_effort: None,
        },
        deps,
    )
}
