//! One definition of which providers have a credential. `ollama` needs none and is absent.

use crate::config::config_types::Config;
use crate::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

/// Every known provider name and its credential, in the record's order. Subscription auth counts.
pub fn get_provider_credential_map(config: &Config) -> Vec<(&'static str, Option<String>)> {
    let anthropic = config.anthropic_api_key.clone().or_else(|| {
        (config.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription))
            .then(|| config.anthropic_auth_token.clone())
            .flatten()
    });
    let openai = config.openai_api_key.clone().or_else(|| {
        (config.openai_auth_mode == OpenAiAuthMode::ChatgptSubscription
            || (set(&config.openai_subscription_access_token)
                && set(&config.openai_subscription_account_id))
            || set(&config.openai_chatgpt_auth_file))
        .then(|| "[chatgpt-subscription]".to_owned())
    });
    vec![
        ("claude", anthropic.clone()),
        ("anthropic", anthropic),
        ("openai", openai),
        ("deepseek", config.deepseek_api_key.clone()),
        ("qwen", config.qwen_api_key.clone()),
        ("kimi", config.kimi_api_key.clone()),
        ("minimax", config.minimax_api_key.clone()),
        ("groq", config.groq_api_key.clone()),
        ("mistral", config.mistral_api_key.clone()),
        ("together", config.together_api_key.clone()),
        ("fireworks", config.fireworks_api_key.clone()),
        ("gemini", config.gemini_api_key.clone()),
        ("opencode", config.opencode_api_key.clone()),
        // A second OpenCode account is a distinct provider.
        ("opencode2", config.opencode2_api_key.clone()),
        ("opencode3", config.opencode3_api_key.clone()),
        ("openrouter", config.openrouter_api_key.clone()),
    ]
}

/// Every provider with a credential, plus `ollama`.
pub fn get_available_provider_names(config: &Config) -> Vec<String> {
    let mut names: Vec<String> = get_provider_credential_map(config)
        .into_iter()
        .filter(|(_, credential)| set(credential))
        .map(|(name, _)| name.to_owned())
        .collect();
    names.push("ollama".to_owned());
    names
}
