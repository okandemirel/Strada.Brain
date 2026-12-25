//! `agents/providers/groq.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ProviderResponse,
};
use sb_js::json::Value;
use sb_log::{Meta, MetaValue, get_logger};

use super::jsv::{self, opt, prop};
use super::openai::{
    Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, features, parse_openai_response,
};

struct GroqDialect;

impl Dialect for GroqDialect {
    fn parse_response(&self, name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        // The request id, for tracing.
        let id = opt(prop(Some(data), "x_groq")?, "id");
        if let Some(id) = id.filter(|id| jsv::truthy(Some(id))) {
            let mut meta = Meta::new();
            meta.insert("requestId", MetaValue::Data(id.clone()));
            get_logger()
                .map_err(|e| AppError::new(e.to_string()))?
                .debug("Groq request", Some(meta))
                .map_err(jsv::js_error)?;
        }
        parse_openai_response(name, data)
    }
}

/// `new GroqDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Groq".to_owned(),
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
                context_window: Some(128_000.0),
                thinking_supported: Some(false),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["fast_inference"])),
            }),
            dialect: Box::new(GroqDialect),
            raw_effort: None,
        },
        deps,
    )
}
