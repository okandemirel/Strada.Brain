//! The answers of the terminal interview and what follows from them.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use sb_config::config::config::realpath_sync;
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_js::{path, to_lower_case, trim};
use sb_providers::agents::providers::provider_registry::ProviderCredential;

use super::catalog::{
    DEFAULT_EMBEDDING_PROVIDERS, RESPONSE_PROVIDER_CHOICES, get_channel_credential_fields,
    provider_label,
};
use crate::core::provider_config::ProviderCredentialMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderAuthMode {
    ApiKey,
    ChatgptSubscription,
    ClaudeSubscription,
}

impl ProviderAuthMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api-key",
            Self::ChatgptSubscription => "chatgpt-subscription",
            Self::ClaudeSubscription => "claude-subscription",
        }
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "api-key" => Some(Self::ApiKey),
            "chatgpt-subscription" => Some(Self::ChatgptSubscription),
            "claude-subscription" => Some(Self::ClaudeSubscription),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct WizardAnswers {
    pub unity_project_path: String,
    pub provider_chain: Option<Vec<String>>,
    pub provider_credentials: HashMap<String, String>,
    pub provider_auth_modes: HashMap<String, ProviderAuthMode>,
    pub api_key: Option<String>,
    pub provider: String,
    pub openai_auth_mode: Option<ProviderAuthMode>,
    pub embedding_provider: Option<String>,
    pub embedding_api_key: Option<String>,
    pub channel: String,
    /// Channel credentials keyed by env key.
    pub channel_credentials: HashMap<String, String>,
    /// `zen` (the default) or `go`.
    pub opencode_platform: Option<String>,
    /// Blank leaves the provider's default.
    pub opencode_default_model: Option<String>,
    pub language: String,
    /// The answer on loading the Strada.MCP copy inside the Unity project; absent when the
    /// question was not asked.
    pub strada_mcp_allow_project_local: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationResult {
    pub valid: bool,
    pub error: Option<String>,
}

impl ValidationResult {
    pub(super) fn ok() -> Self {
        Self {
            valid: true,
            error: None,
        }
    }

    pub(super) fn refused(error: impl Into<String>) -> Self {
        Self {
            valid: false,
            error: Some(error.into()),
        }
    }
}

/// An absolute path of a folder that is there.
pub fn validate_unity_path(input_path: &str) -> ValidationResult {
    let trimmed = trim(input_path);
    if trimmed.is_empty() {
        return ValidationResult::refused("Path cannot be empty.");
    }
    let absolute = if cfg!(windows) {
        path::win32::is_absolute(trimmed)
    } else {
        path::is_absolute(trimmed)
    };
    if !absolute {
        return ValidationResult::refused("Path must be absolute (e.g. /path/to/MyGame).");
    }
    // `realpathSync`: on Windows it takes `..` out of the text first, elsewhere out of the real
    // path walked so far.
    let cwd = || String::from("/");
    let real = if cfg!(windows) {
        std::fs::canonicalize(path::win32::resolve(&[trimmed], cwd)).ok()
    } else {
        realpath_sync(trimmed, "/").ok().map(PathBuf::from)
    };
    match real.map(std::fs::metadata) {
        None | Some(Err(_)) => ValidationResult::refused(format!("Path does not exist: {trimmed}")),
        Some(Ok(entry)) if !entry.is_dir() => {
            ValidationResult::refused("Path must be a directory.")
        }
        Some(Ok(_)) => ValidationResult::ok(),
    }
}

/// No answer may span two `.env` lines.
pub fn sanitize_env_value(value: &str) -> String {
    trim(&value.replace(['\r', '\n'], "")).to_owned()
}

/// Names lower-cased and trimmed, blank ones dropped.
fn normalized<'a>(names: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    names
        .into_iter()
        .map(|v| to_lower_case(trim(v)))
        .filter(|v| !v.is_empty())
        .collect()
}

pub fn get_remaining_response_provider_choices(provider_chain: &[String]) -> Vec<&'static str> {
    let selected: HashSet<String> = normalized(provider_chain).into_iter().collect();
    RESPONSE_PROVIDER_CHOICES
        .into_iter()
        .filter(|provider| !selected.contains(*provider))
        .collect()
}

pub(super) fn get_normalized_provider_chain(answers: &WizardAnswers) -> Vec<String> {
    let mut configured = normalized(answers.provider_chain.iter().flatten());
    if configured.is_empty() {
        return vec![to_lower_case(trim(&answers.provider))];
    }
    let mut seen = HashSet::new();
    configured.retain(|name| seen.insert(name.clone()));
    configured
}

pub(super) fn get_provider_auth_mode(
    answers: &WizardAnswers,
    provider: &str,
) -> Option<ProviderAuthMode> {
    answers
        .provider_auth_modes
        .get(provider)
        .copied()
        .or_else(|| answers.openai_auth_mode.filter(|_| provider == "openai"))
}

pub(super) fn get_provider_credential<'a>(
    answers: &'a WizardAnswers,
    provider: &str,
) -> Option<&'a str> {
    answers
        .provider_credentials
        .get(provider)
        .or_else(|| {
            answers
                .api_key
                .as_ref()
                .filter(|_| provider == answers.provider)
        })
        .map(String::as_str)
}

/// Every chain provider's credential as the wizard collected it.
pub(super) fn get_chain_credentials(
    answers: &WizardAnswers,
    provider_chain: &[String],
) -> HashMap<String, String> {
    provider_chain
        .iter()
        .filter_map(|provider| {
            let credential = trim(get_provider_credential(answers, provider)?);
            (!credential.is_empty()).then(|| (provider.clone(), credential.to_owned()))
        })
        .collect()
}

/// The same credentials in the shape the preflight probes with: the auth mode travels with the
/// key.
pub(super) fn to_preflight_credentials(
    answers: &WizardAnswers,
    provider_chain: &[String],
) -> ProviderCredentialMap {
    let mut out = ProviderCredentialMap::new();
    for provider in provider_chain {
        let api_key = get_provider_credential(answers, provider).map(trim);
        let mode = get_provider_auth_mode(answers, provider);
        if api_key.is_none() && mode.is_none() {
            continue;
        }
        let credential = ProviderCredential {
            api_key: api_key.filter(|k| !k.is_empty()).map(str::to_owned),
            openai_auth_mode: match mode {
                Some(ProviderAuthMode::ApiKey) if provider == "openai" => {
                    Some(OpenAiAuthMode::ApiKey)
                }
                Some(ProviderAuthMode::ChatgptSubscription) if provider == "openai" => {
                    Some(OpenAiAuthMode::ChatgptSubscription)
                }
                _ => None,
            },
            anthropic_auth_mode: match mode {
                Some(ProviderAuthMode::ApiKey) if provider == "claude" => {
                    Some(AnthropicAuthMode::ApiKey)
                }
                Some(ProviderAuthMode::ClaudeSubscription) if provider == "claude" => {
                    Some(AnthropicAuthMode::ClaudeSubscription)
                }
                _ => None,
            },
            ..ProviderCredential::default()
        };
        out.insert(provider.clone(), credential);
    }
    out
}

pub(super) fn get_default_embedding_provider_for_chain(provider_chain: &[String]) -> &str {
    provider_chain
        .iter()
        .find(|p| DEFAULT_EMBEDDING_PROVIDERS.contains(&p.as_str()))
        .map_or("auto", String::as_str)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelCredentialField {
    pub env_key: &'static str,
    pub label: &'static str,
    pub required: bool,
    pub hint: Option<&'static str>,
}

/// Every required credential of the chosen channel is there, not blank.
pub fn validate_channel_credentials(
    channel: &str,
    values: &HashMap<String, String>,
) -> ValidationResult {
    let missing: Vec<&str> = get_channel_credential_fields(channel)
        .iter()
        .filter(|field| {
            field.required
                && sanitize_env_value(values.get(field.env_key).map_or("", String::as_str))
                    .is_empty()
        })
        .map(|field| field.env_key)
        .collect();
    if missing.is_empty() {
        return ValidationResult::ok();
    }
    ValidationResult::refused(format!(
        "The {channel} channel needs {}. Nothing was written.",
        missing.join(" and ")
    ))
}

/// Whether a provider of the chain can embed with the credential given (Ollama needs none).
pub fn has_auto_embedding_candidate(
    provider_chain: &[String],
    credentials: &HashMap<String, String>,
) -> bool {
    provider_chain.iter().any(|raw| {
        let provider = to_lower_case(trim(raw));
        DEFAULT_EMBEDDING_PROVIDERS.contains(&provider.as_str())
            && (provider == "ollama"
                || credentials
                    .get(&provider)
                    .is_some_and(|c| !trim(c).is_empty()))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RagDecision {
    pub rag_enabled: bool,
    /// `auto` only when RAG is off; otherwise the provider that will embed.
    pub embedding_provider: String,
    /// Why RAG is off.
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RagInput {
    pub provider_chain: Vec<String>,
    pub provider_credentials: HashMap<String, String>,
    pub embedding_provider: Option<String>,
    pub embedding_api_key: Option<String>,
}

/// RAG follows the embedding candidate, never the other way round.
pub fn resolve_rag_setup(input: &RagInput) -> RagDecision {
    let chain = normalized(&input.provider_chain);
    let credentials = &input.provider_credentials;
    let requested = to_lower_case(trim(input.embedding_provider.as_deref().unwrap_or("auto")));
    let requested = if requested.is_empty() {
        "auto".to_owned()
    } else {
        requested
    };
    let on = |embedding_provider: String| RagDecision {
        rag_enabled: true,
        embedding_provider,
        reason: None,
    };
    let off = |reason: String| RagDecision {
        rag_enabled: false,
        embedding_provider: "auto".to_owned(),
        reason: Some(reason),
    };

    if requested != "auto" {
        if requested == "ollama" {
            return on(requested);
        }
        let credential = input
            .embedding_api_key
            .as_ref()
            .or_else(|| credentials.get(&requested));
        if credential.is_some_and(|c| !trim(c).is_empty()) {
            return on(requested);
        }
        return off(format!(
            "RAG is off: {} embeddings need an API key and none was given.",
            provider_label(&requested)
        ));
    }

    if has_auto_embedding_candidate(&chain, credentials) {
        return on(get_default_embedding_provider_for_chain(&chain).to_owned());
    }
    off(
        "RAG is off: none of the chosen providers can embed. Add a key for gemini, openai, \
         mistral, together, fireworks or qwen (or run a local ollama) and rerun setup to turn \
         it on."
            .to_owned(),
    )
}
