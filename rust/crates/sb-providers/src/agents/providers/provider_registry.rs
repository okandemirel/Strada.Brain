//! `agents/providers/provider-registry.ts`: the presets, and building providers and chains.

use std::rc::Rc;

use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::{to_lower_case, trim};
use sb_log::{Meta, get_logger};

use crate::agents::providers::claude::{ClaudeAuth, ClaudeProvider, DEFAULT_CLAUDE_MODEL};
use crate::agents::providers::claude_model_catalog::is_listed_claude_model;
use crate::agents::providers::fallback_chain::{
    ChainAttemptMeta, FallbackChainOptions, FallbackChainProvider, ModelNotice, SilenceNotice,
};
use crate::agents::providers::ollama::OllamaProvider;
use crate::agents::providers::openai::{
    ChatGptSubscriptionAuth, OpenAiProvider, OpenAiProviderAuth, ProviderDeps,
};
use crate::agents::providers::provider_health::ProviderHealthRegistry;
use crate::agents::providers::selection::model_pins::pin_for;
use crate::agents::providers::selection::model_shape::CapabilityCell;
use crate::agents::providers::selection::model_shape::overlay_model_shape;
use crate::agents::providers::selection::seat_price::record_seat_endpoint;
use crate::agents::providers::subscription_credential::{
    SubscriptionCredentialFields, has_anthropic_subscription_credential,
    has_open_ai_subscription_credential,
};
use crate::agents::providers::{
    deepseek, fireworks, gemini, groq, kimi, minimax, mistral, opencode, openrouter, qwen, together,
};

/// A known provider's defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProviderPreset {
    pub name: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub label: &'static str,
}

const fn preset(
    name: &'static str,
    base_url: &'static str,
    default_model: &'static str,
    label: &'static str,
) -> ProviderPreset {
    ProviderPreset {
        name,
        base_url,
        default_model,
        label,
    }
}

const ZEN: &str = "https://opencode.ai/zen/v1";

/// `PROVIDER_PRESETS`, in the original's order.
#[rustfmt::skip]
pub const PROVIDER_PRESETS: [ProviderPreset; 14] = [
    preset("openai", "https://api.openai.com/v1", "gpt-5.2", "OpenAI"),
    preset("deepseek", "https://api.deepseek.com/v1", "deepseek-chat", "DeepSeek"),
    preset("qwen", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "qwen-max", "Qwen (Alibaba)"),
    preset("kimi", "https://api.kimi.com/coding/v1", "kimi-for-coding", "Kimi (Moonshot)"),
    preset("minimax", "https://api.minimax.io/v1", "MiniMax-M2.7", "MiniMax"),
    preset("groq", "https://api.groq.com/openai/v1", "openai/gpt-oss-120b", "Groq"),
    preset("mistral", "https://api.mistral.ai/v1", "mistral-large-latest", "Mistral"),
    preset("together", "https://api.together.xyz/v1", "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8", "Together AI"),
    preset("fireworks", "https://api.fireworks.ai/inference/v1", "accounts/fireworks/models/llama4-maverick-instruct-basic", "Fireworks AI"),
    preset("gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "gemini-3-flash-preview", "Google Gemini"),
    // A bare id: the API rejects the "opencode/" prefix.
    preset("opencode", ZEN, "qwen3.6-plus", "OpenCode (Zen/Go)"),
    preset("opencode2", ZEN, "qwen3.6-plus", "OpenCode #2 (Zen)"),
    preset("opencode3", ZEN, "qwen3.6-plus", "OpenCode #3 (Zen)"),
    preset("openrouter", "https://openrouter.ai/api/v1", "openai/gpt-5.2", "OpenRouter"),
];

/// `PROVIDER_PRESETS[name]`.
pub fn provider_preset(name: &str) -> Option<&'static ProviderPreset> {
    PROVIDER_PRESETS.iter().find(|p| p.name == name)
}

/// What a seat authenticates with.
#[derive(Clone, Debug, Default)]
pub struct ProviderCredential {
    pub api_key: Option<String>,
    pub anthropic_auth_mode: Option<AnthropicAuthMode>,
    pub anthropic_auth_token: Option<String>,
    pub openai_auth_mode: Option<OpenAiAuthMode>,
    pub openai_chatgpt_auth_file: Option<String>,
    pub openai_subscription_access_token: Option<String>,
    pub openai_subscription_account_id: Option<String>,
}

impl ProviderCredential {
    fn fields(&self) -> SubscriptionCredentialFields {
        SubscriptionCredentialFields {
            api_key: self.api_key.clone(),
            anthropic_auth_mode: self.anthropic_auth_mode,
            anthropic_auth_token: self.anthropic_auth_token.clone(),
            openai_auth_mode: self.openai_auth_mode,
            openai_chatgpt_auth_file: self.openai_chatgpt_auth_file.clone(),
            openai_subscription_access_token: self.openai_subscription_access_token.clone(),
            openai_subscription_account_id: self.openai_subscription_account_id.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProviderConfig {
    /// A preset key, or "claude" or "ollama".
    pub name: String,
    pub credential: ProviderCredential,
    pub model: Option<String>,
    pub base_url: Option<String>,
    /// The chooser picked `model` from this account's own served list.
    pub account_listed_model: Option<bool>,
}

fn set(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

fn is_claude(name: &str) -> bool {
    name == "claude" || name == "anthropic"
}

/// The model a provider runs when none is configured for it.
fn default_model_for(name: &str) -> Option<&'static str> {
    if is_claude(name) {
        return Some(DEFAULT_CLAUDE_MODEL);
    }
    if name == "ollama" {
        return Some("llama3.3");
    }
    provider_preset(name).map(|p| p.default_model)
}

/// Builds a provider, its request shape narrowed by what is known of the model it asks for.
pub fn create_provider(
    requested: &ProviderConfig,
    deps: &ProviderDeps,
) -> Result<Rc<dyn IAIProvider>, AppError> {
    create_probe_provider(requested, deps).map(|built| built.provider)
}

/// A provider with the capability cell of its own instance, which the probe writes.
pub struct ProbeProvider {
    pub provider: Rc<dyn IAIProvider>,
    /// `None` for a provider that keeps none (a fake).
    pub cell: Option<Rc<dyn HasCapabilityCell>>,
}

pub trait HasCapabilityCell {
    fn capability_cell(&self) -> &CapabilityCell;
}

impl HasCapabilityCell for ClaudeProvider {
    fn capability_cell(&self) -> &CapabilityCell {
        ClaudeProvider::capability_cell(self)
    }
}

impl HasCapabilityCell for OllamaProvider {
    fn capability_cell(&self) -> &CapabilityCell {
        OllamaProvider::capability_cell(self)
    }
}

impl HasCapabilityCell for OpenAiProvider {
    fn capability_cell(&self) -> &CapabilityCell {
        OpenAiProvider::capability_cell(self)
    }
}

fn shared<P: IAIProvider + HasCapabilityCell + 'static>(provider: P) -> ProbeProvider {
    let provider = Rc::new(provider);
    ProbeProvider {
        provider: provider.clone(),
        cell: Some(provider),
    }
}

/// [`create_provider`], keeping the way to the instance's capability cell.
pub fn create_probe_provider(
    requested: &ProviderConfig,
    deps: &ProviderDeps,
) -> Result<ProbeProvider, AppError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(provider) = crate::agents::providers::test_edges::whole() {
        return Ok(ProbeProvider {
            provider,
            cell: None,
        });
    }
    // A pinned seat's model is sent as written, also by a ChatGPT subscription.
    let pin = pin_for(&requested.name, requested.model.as_deref());
    let mut config = requested.clone();
    if let Some(pin) = &pin {
        config.model = Some(pin.clone());
        config.account_listed_model = Some(true);
    }
    let name = config.name.as_str();
    let model = config
        .model
        .clone()
        .or_else(|| default_model_for(name).map(str::to_owned))
        .unwrap_or_else(|| "gpt-4o".to_owned());
    // A Claude id the catalogue does not list runs on a guessed cap; a stated one replaces it.
    let cap_from_facts = is_claude(name) && !is_listed_claude_model(&model);
    // A ChatGPT subscription sends its own pinned model, so there is nothing to lay over it.
    let unshaped = name == "openai"
        && has_open_ai_subscription_credential(&config.credential.fields())
        && pin.is_none();
    let built = build_provider(&config, deps)?;
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(make) = crate::agents::providers::test_edges::seat(name) {
        let label = provider_preset(name).map_or(name, |p| p.label);
        let seat = make(label);
        overlay_model_shape(seat.capability_cell(), name, &model, cap_from_facts)?;
        return Ok(ProbeProvider {
            provider: seat,
            cell: None,
        });
    }
    Ok(match built {
        Built::Claude(provider) => {
            overlay_model_shape(provider.capability_cell(), name, &model, cap_from_facts)?;
            shared(provider)
        }
        Built::Ollama(provider) => {
            overlay_model_shape(provider.capability_cell(), name, &model, cap_from_facts)?;
            shared(provider)
        }
        Built::OpenAi(provider) => {
            if !unshaped {
                overlay_model_shape(provider.capability_cell(), name, &model, cap_from_facts)?;
            }
            shared(provider)
        }
    })
}

enum Built {
    Claude(ClaudeProvider),
    Ollama(OllamaProvider),
    OpenAi(OpenAiProvider),
}

fn build_provider(config: &ProviderConfig, deps: &ProviderDeps) -> Result<Built, AppError> {
    let name = config.name.as_str();
    let credential = &config.credential;
    let fields = credential.fields();
    let model = config.model.as_deref();

    if is_claude(name) {
        if credential.anthropic_auth_mode == Some(AnthropicAuthMode::ClaudeSubscription)
            && set(&credential.anthropic_auth_token).is_none()
        {
            return Err(AppError::new(
                "Claude subscription auth requires ANTHROPIC_AUTH_TOKEN",
            ));
        }
        let subscription = has_anthropic_subscription_credential(&fields);
        if set(&credential.api_key).is_none() && !subscription {
            return Err(AppError::new(
                "Claude provider requires an API key or Claude subscription auth token",
            ));
        }
        let auth = if subscription {
            ClaudeAuth::Subscription(credential.anthropic_auth_token.clone().unwrap_or_default())
        } else {
            ClaudeAuth::ApiKey(credential.api_key.clone().unwrap_or_default())
        };
        return Ok(Built::Claude(ClaudeProvider::new(
            auth,
            model,
            deps.http.clone(),
            &deps.env.now(),
        )));
    }

    if name == "ollama" {
        return Ok(Built::Ollama(OllamaProvider::new(
            model.unwrap_or("llama3.3"),
            config
                .base_url
                .as_deref()
                .unwrap_or("http://localhost:11434"),
            deps.http.clone(),
        )));
    }

    if name == "openai" {
        let subscription = has_open_ai_subscription_credential(&fields);
        if set(&credential.api_key).is_none() && !subscription {
            return Err(AppError::new(
                "OpenAI provider requires an API key or ChatGPT/Codex subscription auth",
            ));
        }
        let auth = if subscription {
            OpenAiProviderAuth::ChatGptSubscription(ChatGptSubscriptionAuth {
                access_token: credential.openai_subscription_access_token.clone(),
                account_id: credential.openai_subscription_account_id.clone(),
                auth_file: credential.openai_chatgpt_auth_file.clone(),
                account_listed_model: config.account_listed_model,
            })
        } else {
            OpenAiProviderAuth::ApiKey {
                api_key: credential.api_key.clone().unwrap_or_default(),
            }
        };
        let preset = provider_preset("openai");
        return Ok(Built::OpenAi(OpenAiProvider::new(
            auth,
            model
                .or(preset.map(|p| p.default_model))
                .unwrap_or_default(),
            config
                .base_url
                .as_deref()
                .or(preset.map(|p| p.base_url))
                .unwrap_or_default(),
            preset.map(|p| p.label).unwrap_or_default(),
            deps.clone(),
        )?));
    }

    // OpenAI-compatible provider (a preset or a configured URL).
    let preset = provider_preset(name);
    let base_url = config.base_url.as_deref().or(preset.map(|p| p.base_url));
    let model = model
        .or(preset.map(|p| p.default_model))
        .unwrap_or("gpt-4o");
    let Some(base_url) = base_url.filter(|u| !u.is_empty()) else {
        let names: Vec<&str> = PROVIDER_PRESETS.iter().map(|p| p.name).collect();
        return Err(AppError::new(format!(
            "Unknown provider \"{name}\". Available: claude, ollama, {}",
            names.join(", ")
        )));
    };
    let label = preset.map_or(name, |p| p.label);
    let Some(api_key) = set(&credential.api_key) else {
        return Err(AppError::new(format!(
            "{label} provider requires an API key"
        )));
    };
    // Which feed provider prices this seat depends on where it points. Only a configured URL
    // is recorded.
    if set(&config.base_url).is_some() {
        record_seat_endpoint(name, base_url);
    }
    // The original's class table is an object: under this name it finds its prototype, which
    // cannot be constructed.
    if name == "__proto__" {
        return Err(AppError {
            name: "TypeError".to_owned(),
            ..AppError::new("ProviderClass is not a constructor")
        });
    }
    let deps = deps.clone();
    let built = match name {
        "gemini" => gemini::new(api_key, model, base_url, deps),
        "deepseek" => deepseek::new(api_key, model, base_url, deps),
        "qwen" => qwen::new(api_key, model, base_url, deps),
        "kimi" => kimi::new(api_key, model, base_url, deps),
        "minimax" => minimax::new(api_key, model, base_url, deps),
        "groq" => groq::new(api_key, model, base_url, deps),
        "mistral" => mistral::new(api_key, model, base_url, deps),
        "together" => together::new(api_key, model, base_url, deps),
        "fireworks" => fireworks::new(api_key, model, base_url, deps),
        // The preset label keeps sibling accounts distinct in health and routing.
        "opencode" | "opencode2" | "opencode3" => {
            opencode::new(api_key, model, base_url, label, deps)
        }
        "openrouter" => openrouter::new(api_key, model, base_url, deps),
        _ => OpenAiProvider::new(api_key, model, base_url, label, deps),
    };
    Ok(Built::OpenAi(built?))
}

/// One position of an ordered chain: a seat and the model it is asked for.
#[derive(Clone, Debug, Default)]
pub struct ChainMember {
    pub seat: String,
    /// Absent: the model the seat is configured to run.
    pub model: Option<String>,
    pub newcomer: Option<bool>,
    pub account_listed_model: Option<bool>,
}

/// `overrides` of `buildProviderChain`.
#[derive(Default)]
pub struct ChainOverrides {
    pub models: Vec<(String, String)>,
    pub base_urls: Vec<(String, String)>,
    /// Per-attempt first-response timeout (ms).
    pub attempt_timeout_ms: Option<f64>,
    pub on_model_unresponsive: Option<SilenceNotice>,
    pub on_model_responsive: Option<ModelNotice>,
    pub on_member_failure: Option<ModelNotice>,
    /// The chain position by position, in place of the names.
    pub members: Option<Vec<ChainMember>>,
}

fn lookup<'a>(record: &'a [(String, String)], key: &str) -> Option<&'a str> {
    record
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn key_fingerprint(credential: &ProviderCredential) -> Option<String> {
    // A fingerprint, never characters of the key.
    if let Some(key) = set(&credential.api_key) {
        return Some(format!(
            "sha256:{}",
            ProviderHealthRegistry::key_hash(key, 8)
        ));
    }
    let fields = SubscriptionCredentialFields {
        api_key: None,
        ..credential.fields()
    };
    (has_anthropic_subscription_credential(&fields) || has_open_ai_subscription_credential(&fields))
        .then(|| "(subscription)".to_owned())
}

/// A chain over the providers that can be built from these names.
pub fn build_provider_chain(
    provider_names: &[String],
    credentials: &[(String, ProviderCredential)],
    overrides: ChainOverrides,
    deps: &ProviderDeps,
    health: &ProviderHealthRegistry,
) -> Result<Rc<FallbackChainProvider>, AppError> {
    let logger = get_logger().map_err(|e| AppError::new(e.to_string()))?;
    let logged = |e: sb_js::JsError| AppError::new(e.message);
    let mut providers: Vec<Rc<dyn IAIProvider>> = Vec::new();
    // Index-aligned with `providers`.
    let mut attempt_meta: Vec<ChainAttemptMeta> = Vec::new();

    let members = overrides.members.unwrap_or_else(|| {
        provider_names
            .iter()
            .map(|seat| ChainMember {
                seat: seat.clone(),
                ..ChainMember::default()
            })
            .collect()
    });
    for member in members {
        let trimmed = to_lower_case(trim(&member.seat));
        let wanted = member
            .model
            .clone()
            .or_else(|| lookup(&overrides.models, &trimmed).map(str::to_owned));
        let asked = pin_for(&trimmed, wanted.as_deref()).or(wanted);
        let credential = credentials
            .iter()
            .find(|(k, _)| *k == trimmed)
            .map(|(_, c)| c.clone())
            .unwrap_or_default();
        let config = ProviderConfig {
            name: trimmed.clone(),
            credential: credential.clone(),
            model: asked.clone(),
            base_url: lookup(&overrides.base_urls, &trimmed).map(str::to_owned),
            account_listed_model: member.account_listed_model,
        };
        match create_provider(&config, deps) {
            Ok(provider) => {
                let name = provider.name();
                providers.push(provider);
                attempt_meta.push(ChainAttemptMeta {
                    provider: trimmed.clone(),
                    model: asked
                        .clone()
                        .or_else(|| default_model_for(&trimmed).map(str::to_owned))
                        .unwrap_or_default(),
                    newcomer: member.newcomer,
                });
                let mut meta = Meta::new();
                let model = asked
                    .as_deref()
                    .or(provider_preset(&trimmed).map(|p| p.default_model))
                    .unwrap_or("default");
                meta.insert("model", model);
                meta.insert(
                    "key",
                    key_fingerprint(&credential).unwrap_or_else(|| "(none)".to_owned()),
                );
                logger
                    .info(format!("Provider ready: {name}"), Some(meta))
                    .map_err(logged)?;
            }
            Err(error) => {
                logger
                    .warn(
                        format!("Skipping provider \"{trimmed}\": {}", error.message),
                        None,
                    )
                    .map_err(logged)?;
            }
        }
    }

    if providers.is_empty() {
        return Err(AppError::new("No valid providers configured"));
    }

    Ok(Rc::new(FallbackChainProvider::new(
        providers,
        FallbackChainOptions {
            attempt_timeout_ms: overrides.attempt_timeout_ms,
            attempt_meta,
            on_model_unresponsive: overrides.on_model_unresponsive,
            on_model_responsive: overrides.on_model_responsive,
            on_member_failure: overrides.on_member_failure,
        },
        health,
    )?))
}
