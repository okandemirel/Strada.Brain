//! `agents/providers/kimi.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ProviderCapabilities, ProviderResponse,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};

use super::jsv::{self, opt, prop};
use super::openai::{
    Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, StreamParseState,
    assistant_tool_call_message, choice_of, features, openai_stop_reason, reasoning_block,
    remove_all, reply_usage, response, set_header, tool_call_list, tool_call_of, truthy_text,
};
use crate::re;

re::fixed!(REASONING, r"<reasoning>\s*([\s\S]*?)\s*<\/reasoning>", "g");
re::fixed!(
    REASONING_AFTER,
    r"<reasoning>\s*[\s\S]*?\s*<\/reasoning>\s*\n*",
    "g"
);

/// The captures of every `<reasoning>` block, joined by newlines.
fn reasoning_of(content: &JsString) -> Option<JsString> {
    let units = content.units();
    let mut re = REASONING.clone();
    let mut joined: Option<JsString> = None;
    while let Ok(Some(found)) = re.try_exec(units) {
        let inner = JsString::from_units(found.group(units, 1).unwrap_or_default().to_vec());
        match &mut joined {
            Some(all) => {
                all.push_str("\n");
                all.push(&inner);
            }
            None => joined = Some(inner),
        }
    }
    joined
}

struct KimiDialect;

impl Dialect for KimiDialect {
    fn overrides_headers(&self) -> bool {
        true
    }

    /// The coding endpoint only allows agents it knows.
    fn adapt_headers(&self, headers: &mut Vec<(String, String)>) {
        set_header(headers, "User-Agent", "claude-code/0.1.0");
    }

    fn parse_response(&self, _name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        let (choice, message) = choice_of("Kimi", data)?;
        let reasoning = prop(message, "reasoning_content")?.filter(|r| jsv::truthy(Some(r)));
        let raw = jsv::text_or(opt(message, "content"), "");
        // Embedded in the text so it survives the round trip; `buildMessages` takes it out.
        let text = match reasoning {
            Some(reasoning) => {
                let mut text = reasoning_block(&jsv::text_of(reasoning));
                text.push(&raw);
                text
            }
            None => raw,
        };
        let tool_calls = tool_call_list(message)?
            .iter()
            .enumerate()
            .map(|(index, tc)| {
                // A turn's reasoning goes with its first tool call.
                let metadata = reasoning
                    .filter(|_| index == 0)
                    .map(|reasoning| jsv::object([("reasoning_content", reasoning.clone())]));
                tool_call_of(tc, metadata)
            })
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

    /// Only `reasoning_content` is the reasoning here; the content streams to the user.
    fn stream_reasoning(
        &self,
        delta: Option<&Value>,
        _state: &mut StreamParseState,
    ) -> Option<JsString> {
        truthy_text(opt(delta, "reasoning_content"))
    }

    /// Thinking mode needs `reasoning_content` on every tool-call message.
    fn adapt_messages(&self, messages: &mut Vec<Value>) -> Result<(), AppError> {
        for msg in messages {
            let Value::Object(object) = msg else {
                continue;
            };
            if opt_role(object) != Some("assistant".into()) {
                continue;
            }
            if let Some(Value::String(content)) = object.get("content")
                && let Some(reasoning) = reasoning_of(content)
            {
                let stripped = remove_all(&REASONING_AFTER, content);
                object.insert("reasoning_content", reasoning);
                if sb_js::trim_units(stripped.units()).is_empty() {
                    object.insert("content", Value::Null);
                } else {
                    object.insert("content", stripped);
                }
            }
            let has_reasoning = jsv::present(object.get("reasoning_content")).is_some();
            if !has_reasoning {
                let has_calls =
                    matches!(object.get("tool_calls"), Some(Value::Array(c)) if !c.is_empty());
                // "." stands in where reasoning was not captured.
                if has_calls {
                    object.insert("reasoning_content", ".");
                }
            }
        }
        Ok(())
    }

    fn assistant_tool_call_message(&self, msg: &AssistantMessage, _model: &str) -> Object {
        let reasoning = msg
            .tool_calls
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find_map(|call| {
                call.provider_metadata
                    .as_ref()
                    .and_then(|m| m.get("reasoning_content"))
                    .filter(|r| jsv::truthy(Some(r)))
            });
        let mut built = assistant_tool_call_message(msg, |_, _| {});
        if let Some(reasoning) = reasoning {
            built.insert("reasoning_content", reasoning.clone());
        }
        built
    }
}

fn opt_role(object: &Object) -> Option<JsString> {
    object.get("role").and_then(Value::as_str).cloned()
}

/// `new KimiDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Kimi (Moonshot)".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens: 16384.0,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: true,
                system_prompt: true,
                context_window: Some(262_000.0),
                thinking_supported: Some(true),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["coding", "reasoning"])),
            }),
            dialect: Box::new(KimiDialect),
            raw_effort: None,
        },
        deps,
    )
}
