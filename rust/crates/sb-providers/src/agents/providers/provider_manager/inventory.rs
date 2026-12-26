//! Which providers there are: those with a credential, what each runs, and the execution pool.

use std::rc::Rc;

use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::{
    ProviderDescriptor, ProviderExecutionCandidate,
};
use sb_rt::{Task, all, race, set_timeout, start};

use super::ProviderManager;
use super::selection::canonical_or_lower;
use super::telemetry::unique;
use crate::agents::providers::claude::DEFAULT_CLAUDE_MODEL;
use crate::agents::providers::provider_identity::{
    canonicalize_provider_name, provider_record_key,
};
use crate::agents::providers::provider_preferences::ProviderSelectionMode;
use crate::agents::providers::provider_registry::{
    PROVIDER_PRESETS, ProviderCredential, provider_preset,
};
use crate::agents::providers::selection::model_pins::pin_for;

/// One entry of `listAvailableWithModels`.
#[derive(Clone, Debug, PartialEq)]
pub struct AvailableWithModels {
    pub entry: ProviderExecutionCandidate,
    pub models: Vec<String>,
}

#[derive(Clone)]
pub struct VisionProvider {
    pub provider: Rc<dyn IAIProvider>,
    pub name: String,
    pub model: Option<String>,
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

impl ProviderManager {
    fn model_override(&self, name: &str) -> Option<String> {
        self.model_overrides
            .as_ref()?
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }

    pub(super) fn default_model_for_provider(&self, name: &str) -> String {
        let name = canonical_or_lower(name);
        let configured = self.model_override(&name);
        let model = pin_for(&name, configured.as_deref()).or(configured);
        model.unwrap_or_else(|| {
            if name == "claude" || name == "anthropic" {
                DEFAULT_CLAUDE_MODEL.to_owned()
            } else if name == "ollama" {
                "llama3.3".to_owned()
            } else {
                provider_preset(&name)
                    .map_or("default", |p| p.default_model)
                    .to_owned()
            }
        })
    }

    pub fn list_available(&self) -> Vec<ProviderExecutionCandidate> {
        let mut available = Vec::new();
        if self.is_available("claude") {
            let model = self
                .model_override("claude")
                .unwrap_or_else(|| DEFAULT_CLAUDE_MODEL.to_owned());
            available.push(self.build_available_entry("claude", "Anthropic Claude", &model));
        }
        if self.ollama_verified.get() {
            let model = self
                .model_override("ollama")
                .unwrap_or_else(|| "llama3.3".to_owned());
            available.push(self.build_available_entry("ollama", "Ollama (Local)", &model));
        }
        for preset in PROVIDER_PRESETS {
            if self.is_available(preset.name) {
                let model = self
                    .model_override(preset.name)
                    .unwrap_or_else(|| preset.default_model.to_owned());
                available.push(self.build_available_entry(preset.name, preset.label, &model));
            }
        }
        available
    }

    fn build_available_entry(
        &self,
        name: &str,
        label: &str,
        default_model: &str,
    ) -> ProviderExecutionCandidate {
        let capabilities = self.get_provider_capabilities(name, Some(default_model));
        let official = self.official_snapshot(name);
        let mut entry = ProviderExecutionCandidate {
            name: name.to_owned(),
            label: label.to_owned(),
            default_model: default_model.to_owned(),
            context_window: capabilities.as_ref().and_then(|c| c.context_window),
            thinking_supported: capabilities.as_ref().and_then(|c| c.thinking_supported),
            special_features: capabilities.and_then(|c| c.special_features),
            official_signals: official.as_ref().map(|o| o.signals.clone()),
            official_source_urls: official.map(|o| o.source_urls),
            ..ProviderExecutionCandidate::default()
        };
        self.add_catalog_telemetry(&mut entry, name, default_model);
        entry
    }

    /// Every entry with the models its provider, the catalog and the official sources name; the
    /// default models alone when that takes 30 seconds.
    pub fn list_available_with_models(
        self: &Rc<Self>,
    ) -> Task<Result<Vec<AvailableWithModels>, AppError>> {
        let available = self.list_available();
        let listing: Vec<Task<AvailableWithModels>> = available
            .iter()
            .map(|entry| start(self.clone().with_models(entry.clone())))
            .collect();
        let listed = all(listing);

        let late: Task<Vec<AvailableWithModels>> = Task::pending();
        let fallback: Vec<AvailableWithModels> = available
            .into_iter()
            .map(|entry| AvailableWithModels {
                models: vec![entry.default_model.clone()],
                entry,
            })
            .collect();
        let settle = late.clone();
        let timer = set_timeout(30_000.0, move || settle.settle(fallback));

        let won = race(vec![listed, late]);
        start(async move {
            let won = won.await;
            timer.clear();
            Ok(won
                .value
                .into_iter()
                .filter(|found| !found.entry.name.is_empty())
                .collect())
        })
    }

    async fn with_models(self: Rc<Self>, entry: ProviderExecutionCandidate) -> AvailableWithModels {
        let mut models = vec![entry.default_model.clone()];
        if let Some(provider) = self.get_provider_by_name(&entry.name, None)
            && let Some(listing) = provider.list_models()
            && let Ok(listed) = listing.await
        {
            models = listed;
        }
        let catalog = self.catalog_model_ids(&entry.name).unwrap_or_default();
        let official = self
            .official_snapshot(&entry.name)
            .map(|o| o.signals)
            .unwrap_or_default()
            .into_iter()
            .filter(|signal| signal.kind.as_str() == "model")
            .map(|signal| signal.value);
        let models = unique(
            models
                .into_iter()
                .chain(catalog)
                .chain(official)
                .chain([entry.default_model.clone()]),
        );
        AvailableWithModels { entry, models }
    }

    /// A single provider that can itself see, never a chain.
    pub fn get_vision_provider(&self) -> Option<VisionProvider> {
        for entry in self.list_available() {
            if !self.allows_provider(&entry.name) {
                continue;
            }
            let capabilities =
                self.get_provider_capabilities(&entry.name, Some(&entry.default_model));
            if !capabilities.is_some_and(|c| c.vision) {
                continue;
            }
            let Some(provider) =
                self.build_primary_provider(&entry.name, Some(&entry.default_model))
            else {
                continue;
            };
            if !provider.capabilities().vision {
                continue;
            }
            return Some(VisionProvider {
                provider,
                name: entry.name,
                model: Some(entry.default_model),
            });
        }
        None
    }

    pub fn describe_available(&self) -> Vec<ProviderDescriptor> {
        self.list_available()
            .into_iter()
            .map(|entry| ProviderDescriptor {
                capabilities: self
                    .get_provider_capabilities(&entry.name, Some(&entry.default_model)),
                official_snapshot: self.official_snapshot(&entry.name),
                name: entry.name,
                label: entry.label,
                default_model: entry.default_model,
            })
            .collect()
    }

    fn provider_label(name: &str) -> String {
        let name = canonical_or_lower(name);
        match name.as_str() {
            "claude" | "anthropic" => "Anthropic Claude".to_owned(),
            "ollama" => "Ollama (Local)".to_owned(),
            _ => provider_preset(&name).map_or_else(|| name.clone(), |p| p.label.to_owned()),
        }
    }

    fn resolve_execution_pool_names(&self, chat_id: Option<&str>) -> Result<Vec<String>, AppError> {
        let preferred = self.preference_of(chat_id)?;
        let primary = preferred
            .as_ref()
            .and_then(|p| canonicalize_provider_name(Some(&p.provider_name)))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.default_primary_name());
        // A pin outside a strict chain is routed on the chain, as `get_provider` does.
        let pinned =
            preferred.is_some_and(|p| p.selection_mode == ProviderSelectionMode::StradaHardPin);
        if pinned && self.allows_provider(&primary) {
            return Ok(if self.is_available(&primary) {
                vec![primary]
            } else {
                Vec::new()
            });
        }
        let pool: Vec<String> = self
            .build_fallback_order(&primary)
            .into_iter()
            .filter(|name| self.is_available(name))
            .collect();
        if !pool.is_empty() {
            return Ok(pool);
        }
        Ok(self.list_available().into_iter().map(|e| e.name).collect())
    }

    /// The effective preference of a chat; an empty id names none.
    fn preference_of(
        &self,
        chat_id: Option<&str>,
    ) -> Result<
        Option<crate::agents::providers::provider_preferences::ChatProviderPreference>,
        AppError,
    > {
        match chat_id.filter(|id| !id.is_empty()) {
            Some(chat_id) => self.resolve_effective_preference(chat_id),
            None => Ok(None),
        }
    }

    pub fn list_execution_candidates(
        &self,
        chat_id: Option<&str>,
    ) -> Result<Vec<ProviderExecutionCandidate>, AppError> {
        let preferred = self.preference_of(chat_id)?;
        let preferred_seat = preferred
            .as_ref()
            .map(|p| provider_record_key(&p.provider_name));
        Ok(self
            .resolve_execution_pool_names(chat_id)?
            .into_iter()
            .map(|name| {
                let own = preferred
                    .as_ref()
                    .filter(|_| preferred_seat.as_deref() == Some(&provider_record_key(&name)))
                    .and_then(|p| p.model.clone());
                let model = own.unwrap_or_else(|| self.default_model_for_provider(&name));
                self.build_available_entry(&name, &Self::provider_label(&name), &model)
            })
            .collect())
    }

    /// Whether there is a credential for the provider, or Ollama answered.
    pub fn is_available(&self, provider_name: &str) -> bool {
        let name = canonical_or_lower(provider_name);
        if name == "ollama" {
            return self.ollama_verified.get();
        }
        let of = |key: &str| -> Option<&ProviderCredential> {
            self.credentials
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, c)| c)
        };
        if name == "claude" || name == "anthropic" {
            let keyed = |key: &str| of(key).is_some_and(|c| set(&c.api_key));
            let subscribed = |key: &str| {
                of(key).is_some_and(|c| {
                    matches!(
                        c.anthropic_auth_mode,
                        Some(AnthropicAuthMode::ClaudeSubscription)
                    ) && set(&c.anthropic_auth_token)
                })
            };
            return keyed("claude")
                || keyed("anthropic")
                || subscribed("claude")
                || subscribed("anthropic");
        }
        if name == "openai" {
            return of("openai").is_some_and(|c| {
                set(&c.api_key)
                    || matches!(
                        c.openai_auth_mode,
                        Some(OpenAiAuthMode::ChatgptSubscription)
                    )
                    || (set(&c.openai_subscription_access_token)
                        && set(&c.openai_subscription_account_id))
                    || set(&c.openai_chatgpt_auth_file)
            });
        }
        of(&name).is_some_and(|c| set(&c.api_key))
    }

    /// Marks Ollama as verified reachable.
    pub fn set_ollama_verified(&self, verified: bool) {
        self.ollama_verified.set(verified);
    }
}
