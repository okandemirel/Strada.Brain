//! `agents/providers/gemini.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ProviderCapabilities, ProviderResponse, ServedModel,
};
use sb_js::json::{Object, Value};

use super::jsv::{self, opt, prop};
use super::openai::{
    Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, StreamStyle, assistant_tool_call_message,
    choice_of, features, openai_stop_reason, reply_usage, response, tool_call_list, tool_call_of,
};

/// Echoed where a call kept no `extra_content`: Gemini refuses a replay without a signature.
fn skip_signature() -> Value {
    jsv::value([(
        "google",
        jsv::value([(
            "thought_signature",
            "skip_thought_signature_validator".into(),
        )]),
    )])
}

struct GeminiDialect;

impl Dialect for GeminiDialect {
    fn parse_response(&self, _name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        let (choice, message) = choice_of("Google Gemini", data)?;
        let text = jsv::text_or(prop(message, "content")?, "");
        let tool_calls = tool_call_list(message)?
            .iter()
            .map(|tc| {
                // The other keys (`extra_content`, the signature) are the metadata.
                let rest: Object = match tc {
                    Value::Object(fields) => {
                        let mut rest = Object::new();
                        for (key, value) in fields.iter() {
                            if !matches!(key.to_utf8().as_deref(), Some("id" | "type" | "function"))
                            {
                                rest.insert(key.clone(), value.clone());
                            }
                        }
                        rest
                    }
                    _ => Object::new(),
                };
                tool_call_of(tc, (!rest.is_empty()).then_some(rest))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let stop_reason =
            openai_stop_reason(opt(Some(choice), "finish_reason").and_then(Value::as_str));
        Ok(response(
            text,
            tool_calls,
            stop_reason,
            reply_usage(data, false),
        ))
    }

    fn stream_style(&self) -> StreamStyle {
        StreamStyle::Gemini
    }

    fn overrides_served_models(&self) -> bool {
        true
    }

    /// The endpoint may spell ids "models/<id>"; requests and config use the bare id.
    fn adapt_served_models(&self, models: &mut [ServedModel]) {
        for model in models {
            if let Some(bare) = model.id.strip_prefix("models/") {
                model.id = bare.to_owned();
            }
        }
    }

    fn fallback_models(&self) -> Option<&'static [&'static str]> {
        Some(&[
            "gemini-3-flash-preview",
            "gemini-2.5-pro",
            "gemini-2.5-flash",
            "gemini-2.0-flash",
        ])
    }

    /// Echoes `extra_content` back on assistant tool calls.
    fn assistant_tool_call_message(&self, msg: &AssistantMessage, _model: &str) -> Object {
        assistant_tool_call_message(msg, |call, entry| {
            let metadata = call.provider_metadata.as_ref();
            for (key, value) in metadata.into_iter().flat_map(Object::iter) {
                entry.insert(key.clone(), value.clone());
            }
            let kept = metadata.and_then(|m| m.get("extra_content"));
            if kept.is_none_or(|v| matches!(v, Value::Undefined)) {
                entry.insert("extra_content", skip_signature());
            }
        })
    }
}

/// `new GeminiDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Google Gemini".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens: 4096.0,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: true,
                system_prompt: true,
                context_window: Some(1_000_000.0),
                thinking_supported: Some(true),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["grounding", "thinking_level", "code_execution"])),
            }),
            dialect: Box::new(GeminiDialect),
            raw_effort: None,
        },
        deps,
    )
}
