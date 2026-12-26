//! `agents/providers/mistral.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_js::json::{Object, Value};
use sha2::{Digest, Sha256};

use super::jsv;
use super::openai::{CapArgs, Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, features};

const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// A Mistral-legal tool-call id: kept when already legal, else nine characters of its hash.
pub fn to_mistral_tool_id(id: &Value) -> Result<Value, AppError> {
    let text = jsv::text_of(id).to_string_lossy();
    if sb_js::len16(&text) == 9 && text.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Ok(id.clone());
    }
    let Value::String(_) = id else {
        return Err(jsv::hash_data_error(id));
    };
    Ok(Sha256::digest(text.as_bytes())
        .iter()
        .take(9)
        .filter_map(|b| BASE62.get(usize::from(*b) % 62))
        .map(|b| char::from(*b))
        .collect::<String>()
        .into())
}

struct MistralDialect;

impl Dialect for MistralDialect {
    /// Mistral rejects any tool-call id that is not nine alphanumerics.
    fn adapt_messages(&self, messages: &mut Vec<Value>) -> Result<(), AppError> {
        for msg in messages {
            let Value::Object(object) = msg else {
                continue;
            };
            if let Some(Value::Array(calls)) = object.get("tool_calls") {
                let calls = calls
                    .iter()
                    .map(|call| match call {
                        Value::Object(call) => {
                            let mut call = call.clone();
                            let id =
                                to_mistral_tool_id(call.get("id").unwrap_or(&Value::Undefined))?;
                            call.insert("id", id);
                            Ok(Value::Object(call))
                        }
                        other => Ok(other.clone()),
                    })
                    .collect::<Result<Vec<_>, AppError>>()?;
                object.insert("tool_calls", Value::Array(calls));
            } else if let Some(id @ Value::String(_)) = object.get("tool_call_id") {
                let id = to_mistral_tool_id(id)?;
                object.insert("tool_call_id", id);
            }
        }
        Ok(())
    }

    fn adapt_request_body(&self, body: &mut Object, _cap: CapArgs<'_>) {
        // The safety system prompt stays off, so the user's own prompt is kept as it is.
        body.insert("safe_prompt", false);
    }
}

/// `new MistralDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Mistral".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens: 8192.0,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: false,
                system_prompt: true,
                context_window: Some(262_000.0),
                thinking_supported: Some(false),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["safe_prompt", "code_generation"])),
            }),
            dialect: Box::new(MistralDialect),
            raw_effort: None,
        },
        deps,
    )
}
