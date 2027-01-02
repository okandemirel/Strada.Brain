//! The preference behind a chat, and the provider and report it resolves to.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_health::ProviderHealthStatus;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::providers::provider_types::ProviderActiveInfo;
use sb_js::json::Value;
use sb_js::{DepthGuard, template_string, to_lower_case, trim};
use sb_log::{Meta, get_logger, get_logger_safe};

use super::{GLOBAL_PREFERENCE_KEY, ProviderManager};
use crate::agents::providers::jsv::type_error;
use crate::agents::providers::provider_identity::{
    canonicalize_provider_name, provider_record_key, to_bare_model_id,
};
use crate::agents::providers::provider_preferences::{
    ChatProviderPreference, ProviderSelectionMode,
};
use crate::agents::providers::selection::model_pins::pin_for;

const EXECUTION_POLICY_NOTE: &str = "Strada remains the control plane. This selection biases routing toward the preferred provider/model, but planning, execution, review, and synthesis may still route dynamically unless an explicit hard pin is requested.";
const HARD_PIN_EXECUTION_POLICY_NOTE: &str = "Strada remains the control plane, but this conversation is hard-pinned to the selected provider/model. Planning, execution, review, and synthesis must stay on that provider until the pin is removed.";

/// `canonicalizeProviderName(name) ?? name.trim().toLowerCase()`.
pub(super) fn canonical_or_lower(name: &str) -> String {
    canonicalize_provider_name(Some(name)).unwrap_or_else(|| to_lower_case(trim(name)))
}

fn with_model(meta: &mut Meta, model: Option<&str>) {
    if let Some(model) = model {
        meta.insert("model", model);
    }
}

fn with_model_value(meta: &mut Meta, model: &Value) {
    if *model != Value::Undefined {
        meta.insert("model", model.clone());
    }
}

impl ProviderManager {
    /// One-time migration: seed an absent global default from the most recent selection.
    pub(super) fn seed_global_default_from_most_recent(&self) -> Result<(), AppError> {
        // Once ever: a mirror that `/model reset` removed is not rebuilt from another chat's row.
        if !self.preferences.claim_once("global-default-seeded")? {
            return Ok(());
        }
        if self.preferences.get(GLOBAL_PREFERENCE_KEY)?.is_some() {
            return Ok(());
        }
        let Some(recent) = self.preferences.get_most_recent(GLOBAL_PREFERENCE_KEY)? else {
            return Ok(());
        };
        self.preferences.set(
            GLOBAL_PREFERENCE_KEY,
            &recent.provider_name,
            recent.model.as_deref(),
            recent.selection_mode,
        )?;
        if let Ok(logger) = get_logger() {
            let mut meta = Meta::new();
            meta.insert("providerName", recent.provider_name.as_str());
            with_model(&mut meta, recent.model.as_deref());
            let _ = logger.info(
                "Seeded brain-wide global provider default from most recent selection",
                Some(meta),
            );
        }
        Ok(())
    }

    /// The explicit row of a chat, else the brain-wide mirror.
    pub(super) fn resolve_effective_preference(
        &self,
        chat_id: &str,
    ) -> Result<Option<ChatProviderPreference>, AppError> {
        match self.preferences.get(chat_id)? {
            Some(preference) => Ok(Some(preference)),
            None => self.preferences.get(GLOBAL_PREFERENCE_KEY),
        }
    }

    pub fn get_provider(&self, chat_id: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        let Some(pref) = self.resolve_effective_preference(chat_id)? else {
            return Ok(self.default_provider.clone());
        };
        let model = pref.model.as_deref();

        if pref.selection_mode == ProviderSelectionMode::StradaHardPin {
            // A pin outside the chain is not a pin.
            if !self.allows_provider(&pref.provider_name) {
                let mut meta = Meta::new();
                meta.insert("pinned", pref.provider_name.as_str());
                meta.insert("chain", self.default_provider_order.clone());
                let _ = get_logger_safe().warn(
                    "A pinned provider is outside the strict chain — routing on the chain instead",
                    Some(meta),
                );
                return Ok(self.default_provider.clone());
            }
            if let Some(pinned) = self.build_primary_provider(&pref.provider_name, model) {
                return Ok(pinned);
            }
            // A hard pin is a contract: never silently downgrade to the default chain.
            if let Ok(logger) = get_logger() {
                let mut meta = Meta::new();
                meta.insert("chatId", chat_id);
                meta.insert("provider", pref.provider_name.as_str());
                with_model(&mut meta, model);
                let _ = logger.error(
                    "Hard-pinned provider could not be built; refusing to silently fall back",
                    Some(meta),
                );
            }
            return Err(AppError {
                name: "ProviderError".to_owned(),
                message: format!(
                    "Provider '{}' error: Chat {chat_id} is hard-pinned to '{}' but the provider could not be built (credentials removed/rotated after pinning). Clear the pin or restore credentials.",
                    pref.provider_name, pref.provider_name
                ),
                code: Some("HARD_PIN_UNAVAILABLE".to_owned()),
                spend: None,
                class: None,
            });
        }

        if let Some(provider) = self.build_resilient_provider(&pref.provider_name, model) {
            return Ok(provider);
        }
        if let Ok(logger) = get_logger() {
            let mut meta = Meta::new();
            meta.insert("chatId", chat_id);
            meta.insert("provider", pref.provider_name.as_str());
            with_model(&mut meta, model);
            let _ = logger.warn(
                "Failed to create preferred provider, using default",
                Some(meta),
            );
        }
        Ok(self.default_provider.clone())
    }

    pub fn get_active_info(&self, chat_id: &str) -> Result<ProviderActiveInfo, AppError> {
        // What `get_provider` routes on the chain is what is reported.
        let pref = self
            .resolve_effective_preference(chat_id)?
            .filter(|pref| self.allows_provider(&pref.provider_name));
        let Some(pref) = pref else {
            let provider_name = self.default_primary_name();
            let model = self.default_model_for_provider(&provider_name);
            return Ok(self.with_health(ProviderActiveInfo {
                provider_name,
                model,
                is_default: true,
                selection_mode: ProviderSelectionMode::StradaPreferenceBias,
                execution_policy_note: EXECUTION_POLICY_NOTE.to_owned(),
                health_status: None,
                health_error: None,
            }));
        };

        let provider_name = canonicalize_provider_name(Some(&pref.provider_name))
            .unwrap_or_else(|| pref.provider_name.clone());
        let model = pin_for(&provider_name, pref.model.as_deref())
            .or_else(|| pref.model.clone())
            .unwrap_or_else(|| self.default_model_for_provider(&provider_name));
        let note = if pref.selection_mode == ProviderSelectionMode::StradaHardPin {
            HARD_PIN_EXECUTION_POLICY_NOTE
        } else {
            EXECUTION_POLICY_NOTE
        };
        Ok(self.with_health(ProviderActiveInfo {
            provider_name,
            model,
            is_default: false,
            selection_mode: pref.selection_mode,
            execution_policy_note: note.to_owned(),
            health_status: None,
            health_error: None,
        }))
    }

    /// Attaches live health only when the provider is not healthy.
    fn with_health(&self, mut info: ProviderActiveInfo) -> ProviderActiveInfo {
        let Some(entry) = self
            .health
            .get_entry(&provider_record_key(&info.provider_name))
        else {
            return info;
        };
        let status = entry.status();
        if status == "healthy" {
            return info;
        }
        info.health_status =
            Some(ProviderHealthStatus::parse(&status).unwrap_or(ProviderHealthStatus::Degraded));
        info.health_error = entry.last_error().filter(|error| !error.is_empty());
        info
    }

    /// Whether the live catalog confirms `provider` serves `model`; an unknown catalog cannot
    /// disprove it. A model that is no string matches as JavaScript compares it.
    fn is_model_known_to_catalog(
        &self,
        provider_name: &str,
        model: &Value,
    ) -> Result<bool, AppError> {
        let known = self.catalog_model_ids(provider_name).unwrap_or_default();
        if known.is_empty() {
            return Ok(true);
        }
        let text = match model {
            Value::String(text) => text.to_string_lossy(),
            // Only `${provider}/${model}` can equal an id.
            Value::Array(_) => {
                let text = template_string(model, &mut DepthGuard::new(1000))
                    .map_err(|e| AppError::new(e.message))?;
                let namespaced = format!("{provider_name}/{text}");
                return Ok(known.contains(&namespaced));
            }
            _ => return Err(type_error("model.indexOf is not a function")),
        };
        let bare = to_bare_model_id(Some(&text));
        let namespaced = format!("{provider_name}/{text}");
        Ok(known
            .iter()
            .any(|id| *id == text || to_bare_model_id(Some(id)) == bare || *id == namespaced))
    }

    pub fn set_preference(
        &self,
        chat_id: &str,
        provider_name: &str,
        model: Option<&str>,
        selection_mode: Option<ProviderSelectionMode>,
    ) -> Result<(), AppError> {
        self.set_preference_values(
            &Value::from(chat_id),
            provider_name,
            &model.map_or(Value::Undefined, Value::from),
            selection_mode,
        )
    }

    /// [`ProviderManager::set_preference`] as the dashboard reaches it: the chat and the model
    /// are whatever its request body held.
    pub fn set_preference_values(
        &self,
        chat_id: &Value,
        provider_name: &str,
        model: &Value,
        selection_mode: Option<ProviderSelectionMode>,
    ) -> Result<(), AppError> {
        let selection_mode = selection_mode.unwrap_or(ProviderSelectionMode::StradaPreferenceBias);
        let canonical = canonical_or_lower(provider_name);
        self.preferences
            .set_values(chat_id, &canonical, model, selection_mode)?;
        // Mirrored to the stable key, unless the catalog says the model is no longer served.
        if *chat_id != Value::from(GLOBAL_PREFERENCE_KEY) {
            let falsy = match model {
                Value::Undefined | Value::Null | Value::Bool(false) => true,
                Value::String(text) => text.is_empty(),
                Value::Number(n) => *n == 0.0 || n.is_nan(),
                _ => false,
            };
            if falsy || self.is_model_known_to_catalog(&canonical, model)? {
                self.preferences.set_values(
                    &Value::from(GLOBAL_PREFERENCE_KEY),
                    &canonical,
                    model,
                    selection_mode,
                )?;
            } else if let Ok(logger) = get_logger() {
                let mut meta = Meta::new();
                meta.insert("providerName", canonical.as_str());
                with_model_value(&mut meta, model);
                meta.insert(
                    "hint",
                    "The live catalog does not list this model; the per-chat preference still applies but the brain-wide default is left unchanged so other chats are unaffected.",
                );
                let _ = logger.warn(
                    "Not mirroring an unlisted model to the global default",
                    Some(meta),
                );
            }
        }
        if let Ok(logger) = get_logger() {
            let mut meta = Meta::new();
            meta.insert("chatId", chat_id.clone());
            meta.insert("providerName", canonical.as_str());
            meta.insert("originalProviderName", provider_name);
            with_model_value(&mut meta, model);
            meta.insert("selectionMode", selection_mode.as_str());
            let _ = logger.info("Provider preference set", Some(meta));
        }
        Ok(())
    }

    /// `/model reset`: the chat's row and the brain-wide mirror.
    pub fn clear_preference(&self, chat_id: &str) -> Result<(), AppError> {
        self.preferences.delete(chat_id)?;
        self.preferences.delete(GLOBAL_PREFERENCE_KEY)?;
        if let Ok(logger) = get_logger() {
            let mut meta = Meta::new();
            meta.insert("chatId", chat_id);
            let _ = logger.info("Provider preference cleared", Some(meta));
        }
        Ok(())
    }
}
