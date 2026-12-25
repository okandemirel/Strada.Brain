//! `agents/providers/fireworks.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;

use super::openai::{OpenAiProvider, ProviderDeps, ProviderSpec, features};
use super::together::TotalFromReply;

/// `new FireworksProvider(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Fireworks AI".to_owned(),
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
                special_features: Some(features(["fast_inference", "open_models"])),
            }),
            dialect: Box::new(TotalFromReply),
            raw_effort: None,
        },
        deps,
    )
}
