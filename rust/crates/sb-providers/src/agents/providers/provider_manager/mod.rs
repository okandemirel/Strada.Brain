//! `agents/providers/provider-manager.ts`: per-chat provider selection kept in SQLite.
//!
//! [`ProviderManager`] is one type; each module holds one part of it.

mod chain_factory;
mod chain_policy;
mod demotion;
mod inventory;
mod ports;
mod selection;
mod telemetry;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_sqlite::Db;

use crate::agents::providers::openai::ProviderDeps;
use crate::agents::providers::provider_health::ProviderHealthRegistry;
use crate::agents::providers::provider_preferences::ProviderPreferenceStore;
use crate::agents::providers::provider_registry::ProviderCredential;
use crate::agents::providers::selection::model_unresponsive::UnresponsiveModels;
use sb_rt::common::lru_cache::LruCache;

pub use inventory::{AvailableWithModels, VisionProvider};
pub use telemetry::{CatalogFreshness, ModelCatalogLookup};

const MAX_CACHED_PROVIDERS: f64 = 50.0;

/// Stable, identity-independent key that mirrors the most recent explicit selection as a
/// brain-wide default.
const GLOBAL_PREFERENCE_KEY: &str = "__strada_global_default__";

/// The arguments of the constructor, in their order.
pub struct ProviderManagerOptions {
    pub default_provider: Rc<dyn IAIProvider>,
    pub credentials: Vec<(String, ProviderCredential)>,
    pub model_overrides: Option<Vec<(String, String)>>,
    /// Absent: `MEMORY_DB_PATH`, else `.strada-memory` in the working directory.
    pub preferences_db_path: Option<String>,
    pub default_provider_order: Vec<String>,
    pub ollama_base_url: Option<String>,
    pub base_url_overrides: Option<Vec<(String, String)>>,
    /// Per-attempt first-response timeout (ms) of every chain built here.
    pub provider_response_timeout_ms: Option<f64>,
    /// `PROVIDER_CHAIN_STRICT`: the operator's chain is the whole chain.
    pub chain_is_exhaustive: bool,
}

/// What the original takes from the process.
pub struct ProviderManagerDeps {
    pub db: Db,
    pub providers: ProviderDeps,
    pub health: ProviderHealthRegistry,
}

type Cache = RefCell<LruCache<String, Rc<dyn IAIProvider>>>;

pub struct ProviderManager {
    default_provider: Rc<dyn IAIProvider>,
    credentials: Vec<(String, ProviderCredential)>,
    model_overrides: Option<Vec<(String, String)>>,
    default_provider_order: Vec<String>,
    ollama_base_url: Option<String>,
    base_url_overrides: Option<Vec<(String, String)>>,
    provider_response_timeout_ms: Option<f64>,
    chain_is_exhaustive: bool,
    preferences: Rc<ProviderPreferenceStore>,
    provider_cache: Cache,
    primary_provider_cache: Cache,
    ollama_verified: Cell<bool>,
    model_catalog: RefCell<Option<Rc<dyn ModelCatalogLookup>>>,
    unresponsive: Rc<UnresponsiveModels>,
    deps: ProviderDeps,
    health: ProviderHealthRegistry,
}

impl ProviderManager {
    pub fn new(
        options: ProviderManagerOptions,
        deps: ProviderManagerDeps,
    ) -> Result<Rc<Self>, AppError> {
        let db_path = match options
            .preferences_db_path
            .or_else(|| deps.providers.env.get("MEMORY_DB_PATH").cloned())
        {
            Some(path) => path,
            None => {
                let cwd = std::env::current_dir().map_err(|e| AppError::new(e.to_string()))?;
                sb_js::path::join(&[&cwd.to_string_lossy(), ".strada-memory"])
            }
        };
        let preferences = Rc::new(ProviderPreferenceStore::new(
            deps.db,
            sb_js::path::join(&[&db_path, "provider-preferences.db"]),
        ));
        preferences.initialize()?;
        let unresponsive = Rc::new(UnresponsiveModels::new(
            preferences.clone(),
            GLOBAL_PREFERENCE_KEY,
        ));
        let manager = Self {
            default_provider: options.default_provider,
            credentials: options.credentials,
            model_overrides: options.model_overrides,
            default_provider_order: options.default_provider_order,
            ollama_base_url: options.ollama_base_url,
            base_url_overrides: options.base_url_overrides,
            provider_response_timeout_ms: options.provider_response_timeout_ms,
            chain_is_exhaustive: options.chain_is_exhaustive,
            preferences,
            provider_cache: RefCell::new(LruCache::new(MAX_CACHED_PROVIDERS)),
            primary_provider_cache: RefCell::new(LruCache::new(MAX_CACHED_PROVIDERS)),
            ollama_verified: Cell::new(false),
            model_catalog: RefCell::new(None),
            unresponsive,
            deps: deps.providers,
            health: deps.health,
        };
        manager.seed_global_default_from_most_recent()?;
        Ok(Rc::new(manager))
    }

    pub fn shutdown(&self) {
        self.preferences.close();
    }
}
