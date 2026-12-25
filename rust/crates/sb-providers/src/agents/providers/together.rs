//! `agents/providers/together.ts`; its `parseResponse` is Fireworks' too.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderCapabilities, ProviderResponse,
};
use sb_js::json::Value;

use super::jsv::opt;
use super::openai::{
    Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, features, parse_openai_response,
};

/// The API's `total_tokens` stands in place of the sum when the reply states one.
pub(crate) struct TotalFromReply;

impl Dialect for TotalFromReply {
    fn parse_response(&self, name: &str, data: &Value) -> Result<ProviderResponse, AppError> {
        let mut response = parse_openai_response(name, data)?;
        // `!== undefined`: a stated `null` is kept, which prints as the NaN here does.
        if let Some(total) = opt(opt(Some(data), "usage"), "total_tokens")
            && let Some(usage) = response.usage.as_mut()
        {
            usage.total_tokens = total.as_number().unwrap_or(f64::NAN);
        }
        Ok(response)
    }
}

/// `new TogetherProvider(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Together AI".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens: 4096.0,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: false,
                system_prompt: true,
                context_window: Some(1_000_000.0),
                thinking_supported: Some(false),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["open_models"])),
            }),
            dialect: Box::new(TotalFromReply),
            raw_effort: None,
        },
        deps,
    )
}
