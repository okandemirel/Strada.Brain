//! The providers and chains built for a choice, each kept under its key.

use std::rc::Rc;

use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_log::{Meta, get_logger};

use super::selection::canonical_or_lower;
use super::{Cache, ProviderManager};
use crate::agents::providers::provider_identity::canonicalize_provider_name;
use crate::agents::providers::provider_registry::{
    ChainOverrides, ProviderConfig, build_provider_chain, create_provider,
};
use crate::agents::providers::selection::model_chooser::{ModelPick, SeatModel};
use crate::agents::providers::selection::model_selector::picked_members;

type Provider = Option<Rc<dyn IAIProvider>>;

fn cached(cache: &Cache, key: &str) -> Provider {
    cache.borrow_mut().get(&key.to_owned()).cloned()
}

fn cache_key(order: &[String], primary_name: &str, model: Option<&str>) -> String {
    format!(
        "chain:{}:{primary_name}:{}",
        order.join(">"),
        model.unwrap_or("(default)")
    )
}

/// `{ ...record, [key]: value }`.
fn with_entry(mut record: Vec<(String, String)>, key: &str, value: &str) -> Vec<(String, String)> {
    match record.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => value.clone_into(&mut entry.1),
        None => record.push((key.to_owned(), value.to_owned())),
    }
    record
}

fn warn(message: &str, mut meta: Meta, model: Option<&str>, error: String) {
    if let Ok(logger) = get_logger() {
        if let Some(model) = model {
            meta.insert("model", model);
        }
        meta.insert("error", error);
        let _ = logger.warn(message, Some(meta));
    }
}

impl ProviderManager {
    fn model_overrides(&self) -> Vec<(String, String)> {
        self.model_overrides.clone().unwrap_or_default()
    }

    /// The base URLs handed to the registry: the configured ones, and Ollama's.
    fn base_url_overrides(&self) -> Vec<(String, String)> {
        let merged = self.base_url_overrides.clone().unwrap_or_default();
        match self.ollama_base_url.as_deref().filter(|u| !u.is_empty()) {
            Some(url) => with_entry(merged, "ollama", url),
            None => merged,
        }
    }

    fn chain(
        &self,
        order: &[String],
        models: Vec<(String, String)>,
        mut overrides: ChainOverrides,
    ) -> Result<Rc<dyn IAIProvider>, sb_contracts::AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(provider) = crate::agents::providers::test_edges::whole() {
            return Ok(provider);
        }
        let (unresponsive, responsive) = self.model_notices();
        overrides.models = models;
        overrides.base_urls = self.base_url_overrides();
        overrides.attempt_timeout_ms = self.provider_response_timeout_ms;
        overrides.on_model_unresponsive = Some(unresponsive);
        overrides.on_model_responsive = Some(responsive);
        let provider = build_provider_chain(
            order,
            &self.credentials,
            overrides,
            &self.deps,
            &self.health,
        )?;
        Ok(provider)
    }

    pub(super) fn build_resilient_provider(
        &self,
        primary_name: &str,
        model: Option<&str>,
    ) -> Provider {
        let order = self.build_fallback_order(primary_name);
        if order.is_empty() {
            return None;
        }
        let model_set = model.filter(|m| !m.is_empty());
        if order == self.default_provider_order && model_set.is_none() {
            return Some(self.default_provider.clone());
        }

        let key = cache_key(&order, primary_name, model);
        if let Some(provider) = cached(&self.provider_cache, &key) {
            return Some(provider);
        }
        let models = match model_set {
            Some(model) => with_entry(self.model_overrides(), primary_name, model),
            None => self.model_overrides(),
        };
        match self.chain(&order, models, ChainOverrides::default()) {
            Ok(provider) => {
                self.provider_cache.borrow_mut().set(key, provider.clone());
                Some(provider)
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("provider", primary_name);
                warn(
                    "Failed to create preferred provider, using default",
                    meta,
                    model,
                    error.message,
                );
                None
            }
        }
    }

    pub(super) fn build_primary_provider(&self, name: &str, model: Option<&str>) -> Provider {
        let name = canonical_or_lower(name);
        if name.is_empty() {
            return None;
        }
        let key = format!("primary:{name}:{}", model.unwrap_or("(default)"));
        if let Some(provider) = cached(&self.primary_provider_cache, &key) {
            return Some(provider);
        }
        let of = |record: &[(String, String)]| {
            record
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone())
        };
        let config = ProviderConfig {
            // The whole credential, as `build_provider_chain` passes it.
            credential: self
                .credentials
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, c)| c.clone())
                .unwrap_or_default(),
            model: model
                .map(str::to_owned)
                .or_else(|| of(&self.model_overrides())),
            base_url: of(&self.base_url_overrides()),
            account_listed_model: None,
            name: name.clone(),
        };
        match create_provider(&config, &self.deps) {
            Ok(provider) => {
                self.primary_provider_cache
                    .borrow_mut()
                    .set(key, provider.clone());
                Some(provider)
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("provider", name.as_str());
                warn(
                    "Failed to create primary provider metadata",
                    meta,
                    model,
                    error.message,
                );
                None
            }
        }
    }

    /// The provider of a routing decision. `None` where it cannot be made or a strict chain
    /// excludes it: a caller that asked by name labels what comes back with that name.
    pub fn get_provider_by_name(&self, name: &str, model: Option<&str>) -> Provider {
        if !self.allows_provider(name) {
            return None;
        }
        let name = canonicalize_provider_name(Some(name)).unwrap_or_else(|| name.to_owned());
        self.build_resilient_provider(&name, model)
    }

    /// A chain in the caller's order, `primary_model` on its first entry.
    pub fn build_resilient_provider_with_order(
        &self,
        order: &[String],
        primary_model: Option<&str>,
    ) -> Provider {
        if order.is_empty() {
            return None;
        }
        // A custom order is not above the chain either.
        let order: Vec<String> = order
            .iter()
            .map(|name| canonical_or_lower(name))
            .filter(|name| !name.is_empty())
            .filter(|name| self.allows_provider(name))
            .collect();
        let first = order.first()?.clone();

        let key = cache_key(&order, &first, primary_model);
        if let Some(provider) = cached(&self.provider_cache, &key) {
            return Some(provider);
        }
        let models = match primary_model.filter(|m| !m.is_empty()) {
            Some(model) => with_entry(self.model_overrides(), &first, model),
            None => self.model_overrides(),
        };
        match self.chain(&order, models, ChainOverrides::default()) {
            Ok(provider) => {
                self.provider_cache.borrow_mut().set(key, provider.clone());
                Some(provider)
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("order", order);
                warn(
                    "Failed to create provider chain with custom order",
                    meta,
                    None,
                    error.message,
                );
                None
            }
        }
    }

    /// A chosen model first, then what would have run, then the other seats.
    pub fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Provider {
        if !self.allows_provider(&pick.seat) {
            return None;
        }
        let rest: Vec<String> = order
            .map_or_else(
                || self.build_fallback_order(&baseline.seat),
                <[String]>::to_vec,
            )
            .into_iter()
            .filter(|name| self.allows_provider(name))
            .collect();
        let members = picked_members(pick, baseline, &rest);
        let key = format!(
            "picked:{}",
            members
                .iter()
                .map(|m| format!(
                    "{}:{}:{}",
                    m.seat,
                    m.model.as_deref().unwrap_or(""),
                    m.newcomer == Some(true)
                ))
                .collect::<Vec<_>>()
                .join(">")
        );
        if let Some(provider) = cached(&self.provider_cache, &key) {
            return Some(provider);
        }
        let overrides = ChainOverrides {
            members: Some(members),
            ..ChainOverrides::default()
        };
        match self.chain(&[], self.model_overrides(), overrides) {
            Ok(provider) => {
                self.provider_cache.borrow_mut().set(key, provider.clone());
                Some(provider)
            }
            Err(error) => {
                let mut meta = Meta::new();
                meta.insert("provider", pick.seat.as_str());
                warn(
                    "Failed to create the chain for a chosen model",
                    meta,
                    Some(&pick.model),
                    error.message,
                );
                None
            }
        }
    }

    /// The bare provider: no chain and no cooldown gate.
    pub fn get_primary_provider_by_name(&self, name: &str, model: Option<&str>) -> Provider {
        if !self.allows_provider(name) {
            return None;
        }
        let name = canonicalize_provider_name(Some(name)).unwrap_or_else(|| name.to_owned());
        self.build_primary_provider(&name, model)
    }
}
