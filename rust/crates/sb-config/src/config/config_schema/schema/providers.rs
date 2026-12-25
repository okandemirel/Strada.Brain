//! The fields of AI providers.

use sb_js::zod::{self, Schema};

pub(super) fn fields() -> Vec<(&'static str, Schema)> {
    vec![
        ("anthropicApiKey", zod::string().optional()),
        (
            "anthropicAuthMode",
            zod::enumeration(["api-key", "claude-subscription"]).default_value("api-key"),
        ),
        ("anthropicAuthToken", zod::string().optional()),
        ("openaiApiKey", zod::string().optional()),
        (
            "openaiAuthMode",
            zod::enumeration(["api-key", "chatgpt-subscription"]).default_value("api-key"),
        ),
        ("openaiChatgptAuthFile", zod::string().optional()),
        ("openaiSubscriptionAccessToken", zod::string().optional()),
        ("openaiSubscriptionAccountId", zod::string().optional()),
        ("deepseekApiKey", zod::string().optional()),
        ("qwenApiKey", zod::string().optional()),
        ("kimiApiKey", zod::string().optional()),
        ("minimaxApiKey", zod::string().optional()),
        ("groqApiKey", zod::string().optional()),
        ("mistralApiKey", zod::string().optional()),
        ("togetherApiKey", zod::string().optional()),
        ("fireworksApiKey", zod::string().optional()),
        ("geminiApiKey", zod::string().optional()),
        ("opencodeApiKey", zod::string().optional()),
        ("opencode2ApiKey", zod::string().optional()),
        ("opencode3ApiKey", zod::string().optional()),
        ("opencodeBaseUrl", zod::string().optional()),
        ("opencode2BaseUrl", zod::string().optional()),
        ("opencode2DefaultModel", zod::string().optional()),
        ("opencode3BaseUrl", zod::string().optional()),
        ("opencode3DefaultModel", zod::string().optional()),
        ("opencodeDefaultModel", zod::string().optional()),
        ("openrouterApiKey", zod::string().optional()),
        ("providerChain", zod::string().optional()),
        ("ollamaBaseUrl", zod::string().optional()),
    ]
}
