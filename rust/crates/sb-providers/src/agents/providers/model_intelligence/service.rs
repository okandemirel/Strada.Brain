//! `ModelIntelligenceService`.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_source_registry::ProviderOfficialSnapshot;
use sb_contracts::agents::providers::provider_types::{
    ProviderCatalogHealth, RefreshResult, RefreshSource,
};
use sb_js::json::Value;
use sb_js::{to_lower_case, trim};
use sb_log::{Meta, MetaValue, get_logger};
use sb_rt::{TimerHandle, date_now, set_interval, set_timeout, start};
use sb_sqlite::Db;
use sb_values::common::cost_model::{ModelRates, install_model_price_lookup};

use super::merge::merge_feeds;
use super::repository::{self, Repository};
use super::snapshots::{self, Snapshots};
use super::static_catalog::{fill_from_static_catalog, hardcoded_models};
use super::{ModelInfo, Models};
use crate::agents::providers::dynamic_profile_persistence::db_error;
use crate::agents::providers::http::{Http, default_http};
use crate::agents::providers::js_value::max;
use crate::agents::providers::provider_identity::provider_record_key;
use crate::agents::providers::provider_knowledge::{
    ModelCapabilitySnapshot, ModelIntelligenceLookup,
};
use crate::agents::providers::selection::model_facts::{FeedSource, ModelFactsStore};
use crate::agents::providers::selection::model_feeds::{fetch_litellm, fetch_models_dev};
use crate::agents::providers::selection::model_shape::install_model_shape_lookup;
use crate::agents::providers::selection::seat_price::{DeclaredRow, seat_facts, seat_price};

const DEFAULT_REFRESH_HOURS: f64 = 24.0;

#[derive(Clone, Default)]
pub struct ModelIntelligenceServiceOptions {
    pub refresh_hours: Option<f64>,
    pub provider_sources_path: Option<String>,
    /// Node's `fetch` when absent.
    pub http: Option<Http>,
    /// The database thread; one is started when absent.
    pub db: Option<Db>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InitializeModelIntelligenceOptions {
    pub refresh_on_initialize: Option<bool>,
}

#[derive(Default)]
struct State {
    repository: Option<Repository>,
    models: Models,
    provider_snapshots: Snapshots,
    refresh_timer: Option<TimerHandle>,
    uninstall_lookups: Option<Box<dyn FnOnce()>>,
}

pub struct ModelIntelligenceService {
    options: ModelIntelligenceServiceOptions,
    state: RefCell<State>,
    /// Apart from the rest: the lookups it answers are asked while the registry is in use.
    facts: RefCell<ModelFactsStore>,
    last_refresh_timestamp: Cell<f64>,
    me: Weak<ModelIntelligenceService>,
}

fn logger() -> Result<&'static sb_log::Logger, AppError> {
    get_logger().map_err(|e| AppError::new(e.to_string()))
}

fn log_info(message: &str, entries: Vec<(&str, MetaValue)>) -> Result<(), AppError> {
    let mut meta = Meta::new();
    for (key, value) in entries {
        meta.insert(key, value);
    }
    let _ = logger()?.info(message, Some(meta));
    Ok(())
}

fn log_warn(message: &str, key: &str, value: MetaValue) {
    if let Ok(logger) = get_logger() {
        let mut meta = Meta::new();
        meta.insert(key, value);
        let _ = logger.warn(message, Some(meta));
    }
}

impl ModelIntelligenceService {
    pub fn new(options: ModelIntelligenceServiceOptions) -> Rc<Self> {
        Rc::new_cyclic(|me| Self {
            options,
            state: RefCell::default(),
            facts: RefCell::default(),
            last_refresh_timestamp: Cell::new(0.0),
            me: me.clone(),
        })
    }

    fn refresh_interval_ms(&self) -> f64 {
        let hours = self.options.refresh_hours.unwrap_or(DEFAULT_REFRESH_HOURS);
        hours * 60.0 * 60.0 * 1000.0
    }

    /// A cache from a build without per-provider facts is stale however new it is.
    fn needs_refresh(&self) -> bool {
        self.is_stale() || self.facts.borrow().is_empty()
    }

    /// Opens or creates the database, loads the cache, refreshes it if stale and starts the
    /// refresh timer. A failure leaves the hand-written registry.
    pub async fn initialize(
        self: Rc<Self>,
        db_path: String,
        options: InitializeModelIntelligenceOptions,
    ) -> Result<(), AppError> {
        logger()?;
        let attempted = async {
            let db = match &self.options.db {
                Some(db) => db.clone(),
                None => Db::spawn().map_err(db_error)?,
            };
            let repository = repository::open(db, &db_path)?;
            self.state.borrow_mut().repository = Some(repository.clone());
            repository.prepare(&db_path)?;
            let (db, connection) = repository.connection();
            self.facts
                .borrow_mut()
                .attach(db, connection)
                .map_err(db_error)?;
            self.load_from_db(&repository);
            self.install_lookups();

            log_info(
                "ModelIntelligence initialized",
                vec![
                    ("cachedModels", (self.size() as f64).into()),
                    ("dbPath", db_path.as_str().into()),
                ],
            )?;

            let on_initialize = options.refresh_on_initialize.unwrap_or(true);
            if on_initialize && self.needs_refresh() {
                let result = start(self.clone().refresh()).await?;
                log_info(
                    "ModelIntelligence initial refresh",
                    vec![
                        ("modelsUpdated", result.models_updated.into()),
                        ("source", result.source.as_str().into()),
                        ("errors", (result.errors.len() as f64).into()),
                    ],
                )?;
            }

            self.start_refresh_timer();

            if !on_initialize && self.needs_refresh() {
                let me = self.clone();
                set_timeout(0.0, move || {
                    refresh_in_background(me, "ModelIntelligence deferred refresh failed");
                })
                .unref();
            }
            Ok::<_, AppError>(())
        };
        if let Err(error) = attempted.await {
            log_warn(
                "ModelIntelligence DB init failed, using hardcoded fallback",
                "error",
                error.message.as_str().into(),
            );
            self.close();
            self.state.borrow_mut().models = hardcoded_models().as_ref().clone();
        }
        Ok(())
    }

    /// The lookups are installed here, so no construction site can forget them. They read the
    /// live facts.
    fn install_lookups(&self) {
        let me = self.me.clone();
        let uninstall_price = install_model_price_lookup(Rc::new(move |provider, model| {
            me.upgrade()?.get_seat_price(provider, model)
        }));
        let me = self.me.clone();
        let uninstall_shape = install_model_shape_lookup(Rc::new(move |seat, model| {
            let me = me.upgrade()?;
            let facts = me.facts.borrow();
            seat_facts(seat, model, &|provider, id| facts.get(provider, id)).map(Into::into)
        }));
        self.state.borrow_mut().uninstall_lookups = Some(Box::new(move || {
            uninstall_price();
            uninstall_shape();
        }));
    }

    /// Uninstalls the lookups and closes the database.
    fn close(&self) {
        let uninstall = self.state.borrow_mut().uninstall_lookups.take();
        if let Some(uninstall) = uninstall {
            uninstall();
        }
        self.facts.borrow_mut().detach();
        let repository = self.state.borrow_mut().repository.take();
        if let Some(repository) = repository {
            repository.close();
        }
    }

    fn load_from_db(&self, repository: &Repository) {
        let mut state = self.state.borrow_mut();
        if repository.load_models(&mut state.models) && !state.models.is_empty() {
            fill_from_static_catalog(&mut state.models, &self.facts.borrow());
        }
        repository.load_snapshots(&mut state.provider_snapshots);
    }

    fn repository(&self) -> Option<Repository> {
        self.state.borrow().repository.clone()
    }

    /// Fetches from the external sources, merges and persists.
    pub async fn refresh(self: Rc<Self>) -> Result<RefreshResult, AppError> {
        logger()?;
        let mut errors = start(self.clone().refresh_official_snapshots()).await?;

        // 1. LiteLLM (primary)
        let http = self.options.http.clone().unwrap_or_else(default_http);
        let primary = start({
            let http = http.clone();
            async move { fetch_litellm(&http).await }
        });
        let fetched = match primary.await {
            Ok(feed) => {
                self.facts
                    .borrow_mut()
                    .replace(FeedSource::Litellm, &feed.facts);
                feed.models
            }
            Err(error) => {
                errors.push(format!("LiteLLM: {}", error.message));
                Models::new()
            }
        };

        // 2. models.dev (enrichment)
        let secondary = start(async move { fetch_models_dev(&http).await });
        let enrichment = match secondary.await {
            Ok(feed) => {
                self.facts
                    .borrow_mut()
                    .replace(FeedSource::ModelsDev, &feed.facts);
                feed.models
            }
            Err(error) => {
                errors.push(format!("models.dev: {}", error.message));
                Default::default()
            }
        };

        // 3. to 6.
        let source = merge_feeds(
            &mut self.state.borrow_mut().models,
            fetched,
            &enrichment,
            &self.facts.borrow(),
        );
        let count = self.size() as f64;
        let mut models_updated = count;
        match source {
            RefreshSource::Litellm | RefreshSource::ModelsDev => {
                self.save_to_db();
                self.set_last_refresh(date_now());
                let from = if source == RefreshSource::Litellm {
                    "ModelIntelligence refreshed from LiteLLM"
                } else {
                    "ModelIntelligence refreshed from models.dev"
                };
                log_info(from, vec![("modelCount", count.into())])?;
            }
            RefreshSource::Cache => {
                log_warn(
                    "ModelIntelligence refresh failed, using cached data",
                    "errors",
                    errors.clone().into(),
                );
                models_updated = 0.0;
            }
            RefreshSource::Hardcoded => {
                self.set_last_refresh(date_now());
                self.save_to_db();
                log_warn(
                    "ModelIntelligence using hardcoded fallback",
                    "errors",
                    errors.clone().into(),
                );
                models_updated = hardcoded_models().len() as f64;
            }
        }
        Ok(RefreshResult {
            models_updated,
            source,
            errors,
        })
    }

    async fn refresh_official_snapshots(self: Rc<Self>) -> Result<Vec<String>, AppError> {
        let http = self.options.http.clone().unwrap_or_else(default_http);
        let me = self.clone();
        let refreshed = snapshots::read_official_sources(
            http,
            self.options.provider_sources_path.clone(),
            move |provider| me.state.borrow().provider_snapshots.get(provider).cloned(),
        )
        .await?;
        if let Some(next) = refreshed.next {
            let count = next.len();
            self.state.borrow_mut().provider_snapshots = next;
            if let Some(repository) = self.repository() {
                repository.save_snapshots(&self.state.borrow().provider_snapshots);
            }
            snapshots::log_refreshed(count);
        }
        Ok(refreshed.errors)
    }

    fn save_to_db(&self) {
        if let Some(repository) = self.repository() {
            repository.save_models(&self.state.borrow().models);
        }
    }

    fn set_last_refresh(&self, timestamp: f64) {
        self.last_refresh_timestamp.set(timestamp);
        if let Some(repository) = self.repository() {
            repository.set_last_refresh(timestamp);
        }
    }

    /// A model by its id, then by what follows its last `/`; the hand-written rows answer for
    /// what the registry does not hold.
    pub fn get_model_info(&self, model_id: &str) -> Option<ModelInfo> {
        let state = self.state.borrow();
        let hardcoded = hardcoded_models();
        let find = |id: &str| state.models.get(id).or_else(|| hardcoded.get(id)).cloned();
        find(model_id).or_else(|| {
            let (_, stripped) = model_id.rsplit_once('/')?;
            if stripped.is_empty() {
                return None;
            }
            find(stripped)
        })
    }

    /// The price of `model` on the seat that serves it.
    pub fn get_seat_price(&self, seat: &str, model: &str) -> Option<ModelRates> {
        let facts = self.facts.borrow();
        let hardcoded = hardcoded_models();
        seat_price(
            seat,
            model,
            &|provider, id| facts.get(provider, id),
            &|id| {
                hardcoded.get(id).map(|row| DeclaredRow {
                    provider: row.provider.clone(),
                    input_price_per_million: row.input_price_per_million,
                    output_price_per_million: row.output_price_per_million,
                })
            },
        )
    }

    /// The models of a provider, by any accepted spelling of it.
    pub fn get_provider_models(&self, provider: &str) -> Vec<ModelInfo> {
        let key = provider_record_key(provider);
        let state = self.state.borrow();
        state
            .models
            .values()
            .filter(|model| model.provider == key)
            .cloned()
            .collect()
    }

    pub fn get_provider_official_snapshot(
        &self,
        provider: &str,
    ) -> Option<ProviderOfficialSnapshot> {
        let state = self.state.borrow();
        let held = state.provider_snapshots.get(&to_lower_case(provider))?;
        Some(snapshots::typed(held))
    }

    pub fn get_catalog_health(&self, provider: Option<&str>) -> ProviderCatalogHealth {
        let wanted = provider.map(|p| to_lower_case(trim(p)));
        let age = wanted.filter(|p| !p.is_empty()).and_then(|p| {
            let state = self.state.borrow();
            let held = state.provider_snapshots.get(&p)?;
            Some(max(0.0, date_now() - snapshots::last_updated(held)))
        });
        let interval = self.refresh_interval_ms();
        ProviderCatalogHealth {
            refresh_interval_ms: interval,
            stale: age.map_or_else(|| self.is_stale(), |age| age > interval),
            snapshot_age_ms: age,
        }
    }

    /// Whether the last refresh is older than the interval.
    pub fn is_stale(&self) -> bool {
        let held = self.last_refresh_timestamp.get();
        // `||`: 0 and NaN ask the database.
        let last = if held != 0.0 && !held.is_nan() {
            held
        } else {
            self.repository().map_or(0.0, |r| r.last_refresh())
        };
        last == 0.0 || date_now() - last > self.refresh_interval_ms()
    }

    /// Every model in the registry.
    pub fn get_all_models(&self) -> Vec<ModelInfo> {
        self.state.borrow().models.values().cloned().collect()
    }

    pub fn size(&self) -> usize {
        self.state.borrow().models.len()
    }

    /// Stops the refresh timer and closes the database.
    pub fn shutdown(&self) {
        let timer = self.state.borrow_mut().refresh_timer.take();
        if let Some(timer) = timer {
            timer.clear();
        }
        self.close();
    }

    fn start_refresh_timer(&self) {
        if self.state.borrow().refresh_timer.is_some() {
            return;
        }
        let me = self.me.clone();
        let timer = set_interval(self.refresh_interval_ms(), move || {
            if let Some(me) = me.upgrade() {
                refresh_in_background(me, "ModelIntelligence periodic refresh failed");
            }
        });
        // The process may exit with the timer running.
        timer.unref();
        self.state.borrow_mut().refresh_timer = Some(timer);
    }
}

/// `this.refresh().catch(...)`, not awaited.
fn refresh_in_background(service: Rc<ModelIntelligenceService>, failure: &'static str) {
    let refreshing = start(service.refresh());
    drop(start(async move {
        if let Err(error) = refreshing.await {
            log_warn(failure, "error", Value::from(error.message.as_str()).into());
        }
    }));
}

impl ModelIntelligenceLookup for ModelIntelligenceService {
    fn get_model_info(&self, model_id: &str) -> Option<ModelCapabilitySnapshot> {
        let info = ModelIntelligenceService::get_model_info(self, model_id)?;
        Some(ModelCapabilitySnapshot {
            context_window: info.context_window,
            max_output_tokens: Some(info.max_output_tokens),
            input_price_per_million: info.input_price_per_million,
            output_price_per_million: info.output_price_per_million,
            supports_vision: info.supports_vision,
            supports_thinking: info.supports_thinking,
            supports_tool_calling: info.supports_tool_calling,
            supports_streaming: info.supports_streaming,
        })
    }

    fn has_seat_price(&self) -> bool {
        true
    }

    fn get_seat_price(&self, seat: &str, model: &str) -> Option<ModelRates> {
        ModelIntelligenceService::get_seat_price(self, seat, model)
    }
}
