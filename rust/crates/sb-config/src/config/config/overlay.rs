//! What `loadConfig` lays over the validated configuration: the per-provider models and base
//! URLs, and the parts of the system preset the environment did not set itself.

use sb_log::runtime_paths::Env;

use crate::config::config_types::Config;
use crate::config::config_types::types::providers::EmbeddingProvider;
use crate::presets::SystemPreset;

type Record = Vec<(String, String)>;

fn get<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    record
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// `record[key] = value`: an existing key keeps its place.
fn set(record: &mut Record, key: &str, value: &str) {
    match record.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => value.clone_into(&mut slot.1),
        None => record.push((key.to_owned(), value.to_owned())),
    }
}

/// `env[name]` is truthy.
fn named<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name).map(String::as_str).filter(|v| !v.is_empty())
}

fn filled(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// Manual environment over preset over defaults.
pub(super) fn provider_models(env: &Env, preset: Option<&SystemPreset>, config: &Config) -> Record {
    let mut models = Record::new();
    for (provider, model) in preset.map(|p| p.provider_models).unwrap_or_default() {
        set(&mut models, provider, model);
    }
    for provider in [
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
        "openrouter",
        "claude",
        "ollama",
    ] {
        if let Some(model) = named(env, &format!("{}_MODEL", provider.to_ascii_uppercase())) {
            set(&mut models, provider, model);
        }
    }
    // OpenCode's variable is OPENCODE_DEFAULT_MODEL, so the loop above never reaches it.
    if let Some(model) = filled(&config.opencode_default_model)
        && get(&models, "opencode").is_none_or(str::is_empty)
    {
        set(&mut models, "opencode", model);
    }
    // A sibling seat's own setting wins; opencode's is the fallback.
    for (alias, own) in [
        ("opencode2", &config.opencode2_default_model),
        ("opencode3", &config.opencode3_default_model),
    ] {
        if let Some(own) = filled(own) {
            set(&mut models, alias, own);
        } else if get(&models, alias).is_none_or(str::is_empty)
            && let Some(shared) = get(&models, "opencode").filter(|m| !m.is_empty())
        {
            let shared = shared.to_owned();
            set(&mut models, alias, &shared);
        }
    }
    // `anthropic` and `claude` are aliases for one provider.
    let claude = get(&models, "claude")
        .or_else(|| get(&models, "anthropic"))
        .filter(|m| !m.is_empty())
        .map(str::to_owned);
    if let Some(claude) = claude {
        set(&mut models, "claude", &claude);
        set(&mut models, "anthropic", &claude);
    }
    models
}

pub(super) fn provider_base_urls(config: &Config) -> Record {
    let mut urls = Record::new();
    if let Some(url) = filled(&config.opencode_base_url) {
        for seat in ["opencode", "opencode2", "opencode3"] {
            set(&mut urls, seat, url);
        }
    }
    // A seat that names its own endpoint overrides the inherited one.
    if let Some(url) = filled(&config.opencode2_base_url) {
        set(&mut urls, "opencode2", url);
    }
    if let Some(url) = filled(&config.opencode3_base_url) {
        set(&mut urls, "opencode3", url);
    }
    urls
}

/// The preset's embedding settings and delegation tiers, where the environment says nothing.
pub(super) fn apply_preset(config: &mut Config, env: &Env, preset: &SystemPreset) {
    if named(env, "PROVIDER_CHAIN").is_none() {
        config.provider_chain = Some(preset.provider_chain.to_owned());
    }
    // A preset model or URL belongs to the preset's provider, so a user's own provider is never
    // paired with them.
    if named(env, "EMBEDDING_PROVIDER").is_none() {
        if let Some(provider) = EmbeddingProvider::parse(preset.embedding_provider) {
            config.rag.provider = provider;
        }
        if named(env, "EMBEDDING_MODEL").is_none() {
            config.rag.model = Some(preset.embedding_model.to_owned());
        }
        if named(env, "EMBEDDING_BASE_URL").is_none()
            && let Some(url) = preset.embedding_base_url.filter(|u| !u.is_empty())
        {
            config.rag.base_url = Some(url.to_owned());
        }
    }
    let tiers = [
        (
            "local",
            "DELEGATION_TIER_LOCAL",
            preset.delegation_tier_local,
        ),
        (
            "cheap",
            "DELEGATION_TIER_CHEAP",
            preset.delegation_tier_cheap,
        ),
        (
            "standard",
            "DELEGATION_TIER_STANDARD",
            preset.delegation_tier_standard,
        ),
        (
            "premium",
            "DELEGATION_TIER_PREMIUM",
            preset.delegation_tier_premium,
        ),
    ];
    for (tier, variable, model) in tiers {
        if named(env, variable).is_some() {
            continue;
        }
        for slot in &mut config.delegation.tiers {
            if slot.0.as_str() == tier {
                model.clone_into(&mut slot.1);
            }
        }
    }
}
