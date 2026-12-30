//! The terminal interview's tables.

use std::collections::HashMap;
use std::sync::LazyLock;

use sb_js::{to_lower_case, trim};
use sb_providers::agents::providers::opencode::{OPENCODE_GO_BASE_URL, OPENCODE_ZEN_BASE_URL};

use super::answers::ChannelCredentialField;
use crate::core::setup_wizard::SETUP_DEFAULT_ENV_KEYS;

pub(super) const RESPONSE_PROVIDER_CHOICES: [&str; 13] = [
    "claude",
    "openai",
    "deepseek",
    "kimi",
    "qwen",
    "gemini",
    "groq",
    "mistral",
    "together",
    "fireworks",
    "minimax",
    "opencode",
    "ollama",
];
pub(super) const EMBEDDING_PROVIDER_CHOICES: [&str; 8] = [
    "auto",
    "gemini",
    "openai",
    "mistral",
    "together",
    "fireworks",
    "qwen",
    "ollama",
];
pub(super) const CHANNEL_CHOICES: [&str; 5] = ["web", "telegram", "discord", "slack", "cli"];
pub(super) const LANGUAGE_CHOICES: [&str; 8] = ["en", "tr", "ja", "ko", "zh", "de", "es", "fr"];

/// `PROVIDER_ENV_KEY_MAP`, in its order.
const PROVIDER_ENV_KEYS: [(&str, &str); 12] = [
    ("claude", "ANTHROPIC_API_KEY"),
    ("openai", "OPENAI_API_KEY"),
    ("deepseek", "DEEPSEEK_API_KEY"),
    ("kimi", "KIMI_API_KEY"),
    ("qwen", "QWEN_API_KEY"),
    ("gemini", "GEMINI_API_KEY"),
    ("groq", "GROQ_API_KEY"),
    ("mistral", "MISTRAL_API_KEY"),
    ("together", "TOGETHER_API_KEY"),
    ("fireworks", "FIREWORKS_API_KEY"),
    ("minimax", "MINIMAX_API_KEY"),
    ("opencode", "OPENCODE_API_KEY"),
];

pub(super) fn provider_env_key(provider: &str) -> Option<&'static str> {
    PROVIDER_ENV_KEYS
        .iter()
        .find(|(name, _)| *name == provider)
        .map(|(_, key)| *key)
}

/// The label of a provider, for responses and embeddings alike; the name itself without one.
pub(super) fn provider_label(provider: &str) -> &str {
    match provider {
        "claude" => "Claude",
        "openai" => "OpenAI",
        "deepseek" => "DeepSeek",
        "kimi" => "Kimi",
        "qwen" => "Qwen",
        "gemini" => "Gemini",
        "groq" => "Groq",
        "mistral" => "Mistral",
        "together" => "Together",
        "fireworks" => "Fireworks",
        "minimax" => "MiniMax",
        "opencode" => "OpenCode",
        "ollama" => "Ollama",
        _ => provider,
    }
}

pub(super) const DEFAULT_EMBEDDING_PROVIDERS: [&str; 7] = [
    "gemini",
    "openai",
    "mistral",
    "together",
    "fireworks",
    "qwen",
    "ollama",
];

/// `/^[A-Za-z0-9._:/-]+$/`.
pub(super) fn is_model_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:/-".contains(&b))
}

/// An OpenCode hosted platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpencodePlatform {
    Zen,
    Go,
}

impl OpencodePlatform {
    pub fn base_url(self) -> &'static str {
        match self {
            Self::Zen => OPENCODE_ZEN_BASE_URL,
            Self::Go => OPENCODE_GO_BASE_URL,
        }
    }
}

pub fn get_opencode_base_url(platform: Option<&str>) -> &'static str {
    let platform = match to_lower_case(trim(platform.unwrap_or_default())).as_str() {
        "go" => OpencodePlatform::Go,
        _ => OpencodePlatform::Zen,
    };
    platform.base_url()
}

const fn field(
    env_key: &'static str,
    label: &'static str,
    hint: &'static str,
) -> ChannelCredentialField {
    ChannelCredentialField {
        env_key,
        label,
        required: true,
        hint: Some(hint),
    }
}

/// What a chosen channel must carry before setup may be written.
const TELEGRAM_FIELDS: [ChannelCredentialField; 2] = [
    field(
        "TELEGRAM_BOT_TOKEN",
        "Telegram bot token",
        "from @BotFather, e.g. 123456:ABC-DEF...",
    ),
    field(
        "ALLOWED_TELEGRAM_USER_IDS",
        "Allowed Telegram user IDs",
        "comma-separated numeric ids; an empty list denies everyone",
    ),
];
const DISCORD_FIELDS: [ChannelCredentialField; 1] = [field(
    "DISCORD_BOT_TOKEN",
    "Discord bot token",
    "Discord developer portal -> Bot -> Reset Token",
)];
const SLACK_FIELDS: [ChannelCredentialField; 2] = [
    field("SLACK_BOT_TOKEN", "Slack bot token", "xoxb-..."),
    field(
        "SLACK_APP_TOKEN",
        "Slack app token",
        "xapp-... (socket mode)",
    ),
];

pub fn get_channel_credential_fields(channel: &str) -> &'static [ChannelCredentialField] {
    match to_lower_case(trim(channel)).as_str() {
        "telegram" => &TELEGRAM_FIELDS,
        "discord" => &DISCORD_FIELDS,
        "slack" => &SLACK_FIELDS,
        _ => &[],
    }
}

/// What the TERMINAL wizard is the authority for: only what it asks about. A key it owns but
/// does not emit is removed; everything else survives.
pub static TERMINAL_WIZARD_OWNED_ENV_KEYS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut keys = vec!["UNITY_PROJECT_PATH"];
    keys.extend(PROVIDER_ENV_KEYS.iter().map(|(_, key)| *key));
    keys.extend([
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_AUTH_MODE",
        "OPENAI_AUTH_MODE",
        "OPENCODE_BASE_URL",
        "OPENCODE_DEFAULT_MODEL",
        "PROVIDER_CHAIN",
        "RAG_ENABLED",
        "EMBEDDING_PROVIDER",
        "DEFAULT_CHANNEL",
    ]);
    keys.extend(
        [&TELEGRAM_FIELDS[..], &DISCORD_FIELDS, &SLACK_FIELDS]
            .into_iter()
            .flatten()
            .map(|field| field.env_key),
    );
    keys.push("LANGUAGE_PREFERENCE");
    keys
});

/// Written only when absent: the wizard never asks for ports.
pub static TERMINAL_WIZARD_DEFAULT_ENV_KEYS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut keys = SETUP_DEFAULT_ENV_KEYS.to_vec();
    for key in ["WEB_CHANNEL_PORT", "DASHBOARD_PORT"] {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
});

/// `EMBEDDING_MODEL` is a pick for one embedding provider: kept while that choice stands,
/// removed when this run switches it.
pub fn terminal_wizard_owned_env_keys_for(
    existing: &HashMap<String, String>,
    generated: &HashMap<String, String>,
) -> Vec<&'static str> {
    fn embedding_choice(env: &HashMap<String, String>) -> &str {
        let value = |key: &str| env.get(key).map(|v| trim(v));
        if value("RAG_ENABLED") == Some("false") {
            return "off";
        }
        value("EMBEDDING_PROVIDER")
            .filter(|v| !v.is_empty())
            .unwrap_or("auto")
    }
    let mut keys = TERMINAL_WIZARD_OWNED_ENV_KEYS.clone();
    if embedding_choice(existing) != embedding_choice(generated) {
        keys.push("EMBEDDING_MODEL");
    }
    keys
}
