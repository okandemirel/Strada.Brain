use super::Fields;
use crate::config::config_types::types::providers::{
    AnthropicAuthMode, Language, LogLevel, OpenAiAuthMode,
};

pub(super) fn anthropic_auth_mode(f: &Fields) -> Option<AnthropicAuthMode> {
    f.opt_pick("anthropicAuthMode", AnthropicAuthMode::parse)
}

pub(super) fn openai_auth_mode(f: &Fields) -> OpenAiAuthMode {
    f.pick(
        "openaiAuthMode",
        OpenAiAuthMode::parse,
        OpenAiAuthMode::ApiKey,
    )
}

pub(super) fn log_level(f: &Fields) -> LogLevel {
    f.pick("logLevel", LogLevel::parse, LogLevel::Info)
}

pub(super) fn language(f: &Fields) -> Language {
    f.pick("language", Language::parse, Language::En)
}
