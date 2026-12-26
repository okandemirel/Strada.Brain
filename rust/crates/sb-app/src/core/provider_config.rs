//! `core/provider-config.ts`: which providers a configuration names and what they sign in with.

use std::collections::{HashMap, HashSet};

use sb_config::config::config_types::Config;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_js::{to_lower_case, trim};
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_retrieval::rag::embeddings::embedding_resolver::collect_api_keys;

/// `ProviderCredentialMap`.
pub type ProviderCredentialMap = HashMap<String, ProviderCredential>;

/// The names every plain object answers for: a lookup under one of them finds something.
const OBJECT_PROTOTYPE: [&str; 12] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "__proto__",
    "toLocaleString",
];

pub fn normalize_provider_names(provider_chain: Option<&str>) -> Vec<String> {
    let Some(chain) = provider_chain.filter(|c| !c.is_empty()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for raw in chain.split(',') {
        let normalized = to_lower_case(trim(raw));
        if normalized.is_empty() || !seen.insert(normalized.clone()) {
            continue;
        }
        names.push(normalized);
    }
    names
}

/// `!!apiKeys[name]`, of the record `collectApiKeys` or a caller makes.
fn has_key(api_keys: &[(&str, Option<String>)], name: &str) -> bool {
    match api_keys.iter().find(|(key, _)| *key == name) {
        Some((_, value)) => value.as_deref().is_some_and(|v| !v.is_empty()),
        None => OBJECT_PROTOTYPE.contains(&name),
    }
}

pub fn has_usable_provider_config(
    name: &str,
    api_keys: &[(&str, Option<String>)],
    config: Option<&Config>,
) -> bool {
    if name == "ollama" {
        return true;
    }
    if name == "claude" || name == "anthropic" {
        return has_key(api_keys, "claude")
            || has_key(api_keys, "anthropic")
            || config.is_some_and(has_configured_anthropic_subscription);
    }
    has_key(api_keys, name)
}

pub fn collect_provider_credentials(config: &Config) -> ProviderCredentialMap {
    let claude = ProviderCredential {
        api_key: config.anthropic_api_key.clone(),
        anthropic_auth_mode: config.anthropic_auth_mode,
        anthropic_auth_token: config.anthropic_auth_token.clone(),
        ..ProviderCredential::default()
    };
    let openai = ProviderCredential {
        api_key: config.openai_api_key.clone(),
        openai_auth_mode: Some(config.openai_auth_mode),
        openai_chatgpt_auth_file: config.openai_chatgpt_auth_file.clone(),
        openai_subscription_access_token: config.openai_subscription_access_token.clone(),
        openai_subscription_account_id: config.openai_subscription_account_id.clone(),
        ..ProviderCredential::default()
    };
    let mut out = ProviderCredentialMap::from([
        ("claude".to_owned(), claude.clone()),
        ("anthropic".to_owned(), claude),
        ("openai".to_owned(), openai),
    ]);
    for (name, key) in [
        ("deepseek", &config.deepseek_api_key),
        ("qwen", &config.qwen_api_key),
        ("kimi", &config.kimi_api_key),
        ("minimax", &config.minimax_api_key),
        ("groq", &config.groq_api_key),
        ("mistral", &config.mistral_api_key),
        ("together", &config.together_api_key),
        ("fireworks", &config.fireworks_api_key),
        ("gemini", &config.gemini_api_key),
        ("opencode", &config.opencode_api_key),
        ("opencode2", &config.opencode2_api_key),
        ("opencode3", &config.opencode3_api_key),
        ("openrouter", &config.openrouter_api_key),
    ] {
        out.insert(
            name.to_owned(),
            ProviderCredential {
                api_key: key.clone(),
                ..ProviderCredential::default()
            },
        );
    }
    out
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

pub fn has_configured_anthropic_subscription(config: &Config) -> bool {
    config.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription)
        && set(&config.anthropic_auth_token)
}

pub fn has_configured_openai_subscription(config: &Config) -> bool {
    config.openai_auth_mode == OpenAiAuthMode::ChatgptSubscription
        || (set(&config.openai_subscription_access_token)
            && set(&config.openai_subscription_account_id))
        || set(&config.openai_chatgpt_auth_file)
}

pub fn detect_configured_provider_names(api_keys: &[(&str, Option<String>)]) -> Vec<String> {
    let mut names = Vec::new();
    if has_key(api_keys, "claude") || has_key(api_keys, "anthropic") {
        names.push("claude".to_owned());
    }
    for name in [
        "openai",
        "deepseek",
        "qwen",
        "kimi",
        "minimax",
        "groq",
        "mistral",
        "together",
        "fireworks",
        "gemini",
        "opencode",
        "opencode2",
        "opencode3",
        "openrouter",
    ] {
        if has_key(api_keys, name) {
            names.push(name.to_owned());
        }
    }
    names
}

pub fn detect_configured_response_providers(config: &Config) -> Vec<String> {
    let api_keys = collect_api_keys(config);
    let mut names = detect_configured_provider_names(&api_keys);
    if has_configured_anthropic_subscription(config) && !names.iter().any(|n| n == "claude") {
        names.insert(0, "claude".to_owned());
    }
    if has_configured_openai_subscription(config) && !names.iter().any(|n| n == "openai") {
        names.insert(0, "openai".to_owned());
    }
    names
}
