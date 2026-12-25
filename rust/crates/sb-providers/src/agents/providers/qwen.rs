//! `agents/providers/qwen.ts`.

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ProviderCapabilities;
use sb_js::json::Object;

use super::openai::{CapArgs, Dialect, OpenAiProvider, ProviderDeps, ProviderSpec, features};

struct QwenDialect;

impl Dialect for QwenDialect {
    fn adapt_request_body(&self, body: &mut Object, _cap: CapArgs<'_>) {
        // DashScope's OpenAI-compatible response format; web search stays off.
        body.insert("result_format", "message");
        body.insert("enable_search", false);
    }
}

/// `new QwenDialect(apiKey, model, baseUrl)`.
pub fn new(
    api_key: &str,
    model: &str,
    base_url: &str,
    deps: ProviderDeps,
) -> Result<OpenAiProvider, AppError> {
    OpenAiProvider::with_spec(
        ProviderSpec {
            name: "Qwen (Alibaba)".to_owned(),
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
                context_window: Some(1_000_000.0),
                thinking_supported: Some(false),
                structured_output: None,
                reasoning_effort: None,
                first_response_timeout_ms: None,
                special_features: Some(features(["web_search", "multilingual"])),
            }),
            dialect: Box::new(QwenDialect),
            raw_effort: None,
        },
        deps,
    )
}
