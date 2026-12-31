//! `agents/multi/delegation/tier-router.ts`: resolves tier specs to `provider:model`, the
//! escalation chain, and runtime overrides kept in `daemon_state`.

use std::cell::RefCell;

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::multi::delegation::delegation_types::{ESCALATION_CHAIN, ModelTier};
use sb_js::json::Value;
use sb_rt::date_now;
use sb_sqlite::{Db, Handle};

use super::delegation_log::app_error;

const OVERRIDE_KEY_PREFIX: &str = "delegation_tier_override:";

/// A tier's `provider:model`, split.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TierProviderConfig {
    pub name: String,
    pub model: String,
}

pub struct TierRouter {
    overrides: RefCell<LinkedHashMap<String, ModelTier>>,
    /// A tier the map does not name is `undefined` in the original.
    tier_map: RefCell<Vec<(ModelTier, String)>>,
    db: Option<(Db, Handle)>,
}

impl TierRouter {
    pub fn new(
        tier_map: &[(ModelTier, String)],
        db: Option<(Db, Handle)>,
    ) -> Result<Self, AppError> {
        let router = TierRouter {
            overrides: RefCell::default(),
            tier_map: RefCell::new(tier_map.to_vec()),
            db,
        };
        router.load_overrides_from_db()?;
        Ok(router)
    }

    /// Replaces the specs of the tiers given; a blank one leaves the tier as it is.
    pub fn apply_derived_tiers(&self, derived: &[(ModelTier, String)]) {
        let mut map = self.tier_map.borrow_mut();
        for (tier, spec) in derived {
            if sb_js::trim(spec).is_empty() {
                continue;
            }
            match map.iter_mut().find(|(t, _)| t == tier) {
                Some(entry) => entry.1.clone_from(spec),
                None => map.push((*tier, spec.clone())),
            }
        }
    }

    /// `None` when neither the override's tier nor the tier itself has a spec.
    pub fn resolve_provider_spec(&self, tier: ModelTier) -> Option<String> {
        let tier = self
            .overrides
            .borrow()
            .get(tier.as_str())
            .copied()
            .unwrap_or(tier);
        self.tier_map
            .borrow()
            .iter()
            .find(|(t, _)| *t == tier)
            .map(|(_, spec)| spec.clone())
    }

    pub fn resolve_provider_config(&self, tier: ModelTier) -> Result<TierProviderConfig, AppError> {
        let Some(spec) = self.resolve_provider_spec(tier) else {
            let mut error =
                AppError::new("Cannot read properties of undefined (reading 'indexOf')");
            error.name = "TypeError".to_owned();
            return Err(error);
        };
        Ok(match spec.split_once(':') {
            Some((name, model)) => TierProviderConfig {
                name: name.to_owned(),
                model: model.to_owned(),
            },
            None => TierProviderConfig {
                name: spec,
                model: String::new(),
            },
        })
    }

    /// The next tier up; `None` for local and premium.
    pub fn get_escalation_tier(&self, current: ModelTier) -> Option<ModelTier> {
        if current == ModelTier::Local {
            return None;
        }
        let index = ESCALATION_CHAIN.iter().position(|tier| *tier == current)?;
        ESCALATION_CHAIN.get(index + 1).copied()
    }

    /// Sets a runtime override for a delegation type (or tier key), and keeps it.
    pub fn set_override(&self, r#type: &str, tier: ModelTier) -> Result<(), AppError> {
        self.overrides.borrow_mut().replace(r#type.to_owned(), tier);
        if let Some((db, handle)) = &self.db {
            let params: Vec<Value> = vec![
                format!("{OVERRIDE_KEY_PREFIX}{}", r#type).into(),
                tier.as_str().into(),
                date_now().into(),
            ];
            db.with(handle, move |c| {
                sb_sqlite::run(
                    c,
                    "INSERT OR REPLACE INTO daemon_state (key, value, updated_at) VALUES (?, ?, ?)",
                    &params,
                )
            })
            .map_err(app_error)?;
        }
        Ok(())
    }

    pub fn get_override(&self, r#type: &str) -> Option<ModelTier> {
        self.overrides.borrow().get(r#type).copied()
    }

    /// The override of the type, else its default tier.
    pub fn get_type_effective_tier(&self, r#type: &str, default_tier: ModelTier) -> ModelTier {
        self.get_override(r#type).unwrap_or(default_tier)
    }

    fn load_overrides_from_db(&self) -> Result<(), AppError> {
        let Some((db, handle)) = &self.db else {
            return Ok(());
        };
        let rows = db
            .with(handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT key, value FROM daemon_state WHERE key LIKE ?",
                    &[format!("{OVERRIDE_KEY_PREFIX}%").into()],
                )
            })
            .map_err(app_error)?;
        let mut overrides = self.overrides.borrow_mut();
        for row in &rows {
            // Invalid or tampered values are skipped.
            let Some(tier) = row
                .get("value")
                .and_then(Value::as_str)
                .and_then(|value| ModelTier::parse(&value.to_string_lossy()))
            else {
                continue;
            };
            let Some(Value::String(key)) = row.get("key") else {
                continue;
            };
            let key = key.to_string_lossy();
            let r#type = sb_js::substring16(&key, sb_js::len16(OVERRIDE_KEY_PREFIX) as i64, None)
                .into_owned();
            overrides.replace(r#type, tier);
        }
        Ok(())
    }
}

impl sb_kernel::agent_core::routing::provider_router::TierRouterRef for TierRouter {
    fn tier_provider(&self, tier: ModelTier) -> Result<(String, String), AppError> {
        self.resolve_provider_config(tier)
            .map(|config| (config.name, config.model))
    }
    fn escalation_tier(&self, tier: ModelTier) -> Option<ModelTier> {
        self.get_escalation_tier(tier)
    }
    fn type_effective_tier(&self, r#type: &str, default_tier: ModelTier) -> ModelTier {
        self.get_type_effective_tier(r#type, default_tier)
    }
}
