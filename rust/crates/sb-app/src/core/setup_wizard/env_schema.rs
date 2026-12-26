//! The names the wizard knows: languages, providers, channels and the keys of `.env`.

use sb_js::json::Object;

use super::env_lines::chosen_unlimited_budget;
use super::js::{Thrown, member};

pub(super) const KNOWN_LANGUAGES: [&str; 8] = ["en", "tr", "ja", "ko", "zh", "de", "es", "fr"];

pub(super) const KNOWN_PROVIDERS: [&str; 13] = [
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

pub(super) const KNOWN_EMBEDDING_PROVIDERS: [&str; 9] = [
    "auto",
    "openai",
    "deepseek",
    "mistral",
    "together",
    "fireworks",
    "qwen",
    "gemini",
    "ollama",
];

pub(super) const KNOWN_PROVIDER_MODEL_ORDER: [&str; 12] = [
    "claude",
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
    "ollama",
];

/// First-run defaults of the providers that have no preset.
pub(super) fn default_provider_model(provider: &str) -> Option<&'static str> {
    match provider {
        "claude" => Some("claude-sonnet-5"),
        "ollama" => Some("llama3.3"),
        _ => None,
    }
}

pub(super) const MODEL_NAME_RE: &str = r"^[A-Za-z0-9._:/-]+$";
pub(super) const HTTP_URL_RE: &str = r"^https?:\/\/[^\s]+$";

pub(super) const KNOWN_ANTHROPIC_AUTH_MODES: [&str; 2] = ["api-key", "claude-subscription"];
pub(super) const KNOWN_OPENAI_AUTH_MODES: [&str; 2] = ["api-key", "chatgpt-subscription"];

pub(super) const PROVIDER_ENV_KEYS: [&str; 13] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "QWEN_API_KEY",
    "KIMI_API_KEY",
    "MINIMAX_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "TOGETHER_API_KEY",
    "FIREWORKS_API_KEY",
    "GEMINI_API_KEY",
    "OPENCODE_API_KEY",
];

/// `PROVIDER_ID_TO_ENV_KEY`, in the original's order.
pub(super) const PROVIDER_ID_TO_ENV_KEY: [(&str, &str); 12] = [
    ("claude", "ANTHROPIC_API_KEY"),
    ("openai", "OPENAI_API_KEY"),
    ("deepseek", "DEEPSEEK_API_KEY"),
    ("qwen", "QWEN_API_KEY"),
    ("kimi", "KIMI_API_KEY"),
    ("gemini", "GEMINI_API_KEY"),
    ("groq", "GROQ_API_KEY"),
    ("mistral", "MISTRAL_API_KEY"),
    ("together", "TOGETHER_API_KEY"),
    ("fireworks", "FIREWORKS_API_KEY"),
    ("minimax", "MINIMAX_API_KEY"),
    ("opencode", "OPENCODE_API_KEY"),
];

pub(super) const CHANNEL_ENV_KEYS: [&str; 5] = [
    "TELEGRAM_BOT_TOKEN",
    "ALLOWED_TELEGRAM_USER_IDS",
    "DISCORD_BOT_TOKEN",
    "SLACK_BOT_TOKEN",
    "SLACK_APP_TOKEN",
];

pub(super) const KNOWN_CHANNELS: [&str; 5] = ["web", "telegram", "discord", "slack", "cli"];

/// `EMBEDDING_PROVIDER_ENV_KEYS`: `Some(None)` is a provider that needs no key.
pub(super) const EMBEDDING_PROVIDER_ENV_KEYS: [(&str, Option<&str>); 7] = [
    ("openai", Some("OPENAI_API_KEY")),
    ("mistral", Some("MISTRAL_API_KEY")),
    ("together", Some("TOGETHER_API_KEY")),
    ("fireworks", Some("FIREWORKS_API_KEY")),
    ("qwen", Some("QWEN_API_KEY")),
    ("gemini", Some("GEMINI_API_KEY")),
    ("ollama", None),
];

/// Setup-owned keys: on Save the wizard is the authority for these, so one it no longer emits is
/// removed from the file. Every key outside this list is a person's own and survives.
pub const SETUP_OWNED_ENV_KEYS: [&str; 53] = [
    "UNITY_PROJECT_PATH",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "QWEN_API_KEY",
    "KIMI_API_KEY",
    "MINIMAX_API_KEY",
    "GROQ_API_KEY",
    "MISTRAL_API_KEY",
    "TOGETHER_API_KEY",
    "FIREWORKS_API_KEY",
    "GEMINI_API_KEY",
    "OPENCODE_API_KEY",
    "OPENAI_AUTH_MODE",
    "ANTHROPIC_AUTH_MODE",
    "OPENAI_CHATGPT_AUTH_FILE",
    "OPENCODE_BASE_URL",
    "OPENCODE_DEFAULT_MODEL",
    "PROVIDER_CHAIN",
    "CLAUDE_MODEL",
    "OPENAI_MODEL",
    "DEEPSEEK_MODEL",
    "QWEN_MODEL",
    "KIMI_MODEL",
    "MINIMAX_MODEL",
    "GROQ_MODEL",
    "MISTRAL_MODEL",
    "TOGETHER_MODEL",
    "FIREWORKS_MODEL",
    "GEMINI_MODEL",
    "OLLAMA_MODEL",
    "TELEGRAM_BOT_TOKEN",
    "ALLOWED_TELEGRAM_USER_IDS",
    "DISCORD_BOT_TOKEN",
    "SLACK_BOT_TOKEN",
    "SLACK_APP_TOKEN",
    "RAG_ENABLED",
    "EMBEDDING_PROVIDER",
    "EMBEDDING_MODEL",
    "LANGUAGE_PREFERENCE",
    "SYSTEM_PRESET",
    "DEFAULT_CHANNEL",
    "STRADA_BUDGET_DAILY_USD",
    "STRADA_DAEMON_ENABLED",
    "STRADA_DAEMON_DAILY_BUDGET",
    "AUTONOMOUS_DEFAULT_ENABLED",
    "AUTONOMOUS_DEFAULT_HOURS",
    "AUTO_UPDATE_ENABLED",
    "AUTO_UPDATE_CHANNEL",
    "OBSIDIAN_ENABLED",
    "OBSIDIAN_VAULT_PATH",
    "OBSIDIAN_API_KEY",
];

/// Written only when absent: a hand-edited value is never reset, a configured port never moved.
pub const SETUP_DEFAULT_ENV_KEYS: [&str; 9] = [
    "STREAMING_ENABLED",
    "REQUIRE_EDIT_CONFIRMATION",
    "DASHBOARD_ENABLED",
    "MULTI_AGENT_ENABLED",
    "TASK_DELEGATION_ENABLED",
    "LOG_LEVEL",
    "STRADA_VAULT_ENABLED",
    "WEB_CHANNEL_PORT",
    "DASHBOARD_PORT",
];

/// The keys the wizard is the authority for in this request: a budget it does not state stays
/// as the file has it.
pub fn setup_owned_env_keys_for(config: &Object) -> Result<Vec<&'static str>, Thrown> {
    let states_a_budget =
        chosen_unlimited_budget(config)? || member(config, "STRADA_BUDGET_DAILY_USD").is_some();
    Ok(SETUP_OWNED_ENV_KEYS
        .into_iter()
        .filter(|key| states_a_budget || *key != "STRADA_BUDGET_DAILY_USD")
        .collect())
}
