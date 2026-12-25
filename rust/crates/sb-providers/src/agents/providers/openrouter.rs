//! `agents/providers/openrouter.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;

use super::openai::{Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, features, set_header};

struct OpenRouterDialect;

impl Dialect for OpenRouterDialect {
    fn overrides_headers(&self) -> bool {
        true
    }

    /// The ranking headers OpenRouter recommends.
    fn adapt_headers(&self, headers: &mut Vec<(String, String)>) {
        set_header(
            headers,
            "HTTP-Referer",
            "https://github.com/okandemirel/Strada.Brain",
        );
        set_header(headers, "X-Title", "Strada.Brain");
    }
}

/// `new OpenRouterDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "OpenRouter".to_owned(),
            auth: api_key.into(),
            model: model.to_owned(),
            base_url: base_url.to_owned(),
            capabilities: Some(ProviderCapabilities {
                max_tokens: 8192.0,
                streaming: true,
                structured_streaming: false,
                tool_calling: true,
                vision: true,
                system_prompt: true,
                context_window: Some(128_000.0),
                thinking_supported: Some(false),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["function_calling", "json_mode"])),
            }),
            dialect: Box::new(OpenRouterDialect),
            raw_effort: None,
        },
        deps,
    )
}
