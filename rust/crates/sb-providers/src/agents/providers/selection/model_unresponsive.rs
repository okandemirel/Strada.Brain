//! `agents/providers/selection/model-unresponsive.ts`: a model that keeps answering nothing is
//! demoted from the brain-wide global default.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::{to_lower_case, trim};
use sb_log::{Meta, get_logger};

use crate::agents::providers::provider_identity::{canonicalize_provider_name, to_bare_model_id};
use crate::agents::providers::provider_preferences::{
    ProviderPreferenceStore, ProviderSelectionMode,
};

/// First-response timeouts of one (provider, model) before it is demoted.
const MODEL_UNRESPONSIVE_DEMOTE_THRESHOLD: f64 = 2.0;

fn canonical_of(provider_name: &str) -> String {
    canonicalize_provider_name(Some(provider_name))
        .unwrap_or_else(|| to_lower_case(trim(provider_name)))
}

pub struct UnresponsiveModels {
    /// Consecutive first-response timeouts per `provider::model`.
    strikes: RefCell<HashMap<String, f64>>,
    preferences: Rc<ProviderPreferenceStore>,
    global_key: String,
}

impl UnresponsiveModels {
    pub fn new(preferences: Rc<ProviderPreferenceStore>, global_key: impl Into<String>) -> Self {
        Self {
            strikes: RefCell::default(),
            preferences,
            global_key: global_key.into(),
        }
    }

    /// A (provider, model) attempt timed out with no first response.
    pub fn unresponsive(&self, provider_name: &str, model: &str) -> Result<(), AppError> {
        if model.is_empty() {
            return Ok(());
        }
        let canonical = canonical_of(provider_name);
        let key = format!("{canonical}::{model}");
        let strikes = self.strikes.borrow().get(&key).copied().unwrap_or(0.0) + 1.0;
        self.strikes.borrow_mut().insert(key.clone(), strikes);
        if strikes < MODEL_UNRESPONSIVE_DEMOTE_THRESHOLD {
            return Ok(());
        }

        let matches = self
            .preferences
            .get(&self.global_key)?
            .is_some_and(|global| {
                global.selection_mode == ProviderSelectionMode::StradaPreferenceBias
                && canonicalize_provider_name(Some(&global.provider_name))
                    .unwrap_or_else(|| global.provider_name.clone())
                    == canonical
                // The model, bare against bare, or a default that names only the provider.
                && (to_bare_model_id(global.model.as_deref()) == to_bare_model_id(Some(model))
                    || global.model.as_deref().is_none_or(str::is_empty))
            });
        if matches {
            self.preferences.delete(&self.global_key)?;
            self.strikes.borrow_mut().remove(&key);
            let mut meta = Meta::new();
            meta.insert("providerName", canonical.as_str());
            meta.insert("model", model);
            meta.insert("strikes", strikes);
            meta.insert(
                "hint",
                "New chats fall back to the provider's default model; set a different model to re-pin.",
            );
            if let Ok(logger) = get_logger() {
                let _ = logger.warn(
                    "Auto-demoted an unresponsive model from the global default",
                    Some(meta),
                );
            }
        }
        Ok(())
    }

    /// A successful attempt ends the model's streak.
    pub fn responsive(&self, provider_name: &str, model: &str) {
        if model.is_empty() {
            return;
        }
        let key = format!("{}::{model}", canonical_of(provider_name));
        self.strikes.borrow_mut().remove(&key);
    }
}
