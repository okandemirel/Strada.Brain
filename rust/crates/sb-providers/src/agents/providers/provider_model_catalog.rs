//! `agents/providers/provider-model-catalog.ts`: what each account's own model list last said,
//! with a TTL, persisted across restarts.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use hashlink::LinkedHashMap;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::ServedModel;
use sb_contracts::agents::providers::provider_types::{RefreshResult, RefreshSource};
use sb_js::json::{Object, Value};
use sb_js::{to_lower_case, trim};
use sb_rt::{Task, TimerHandle, set_interval, start};

/// `string | ServedModel`.
#[derive(Clone, Debug, PartialEq)]
pub enum LoadedModel {
    Id(String),
    Served(ServedModel),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LoadedProvider {
    pub name: String,
    pub models: Vec<LoadedModel>,
    pub label: Option<String>,
    pub default_model: Option<String>,
}

/// The per-provider model lists fed in by the injected loader.
pub type LoadedProviders = Vec<LoadedProvider>;

/// Persistence boundary. A snapshot is `{source?, providers}` as the file holds it: nothing of
/// it is checked when it is read, and a model is written back with every field it had.
pub trait CatalogPersist {
    fn load(&self) -> Task<Result<Option<Value>, AppError>>;
    fn save(&self, snapshot: Value) -> Task<Result<(), AppError>>;
}

/// What `setIntervalFn` answers.
pub trait IntervalHandle {
    fn unref(&self) {}
    /// `clearIntervalFn(handle)`.
    fn clear(&self);
}

impl IntervalHandle for TimerHandle {
    fn unref(&self) {
        TimerHandle::unref(self);
    }

    fn clear(&self) {
        TimerHandle::clear(self);
    }
}

pub type IsDue = Rc<dyn Fn(&str) -> bool>;
pub type Load = Rc<dyn Fn(IsDue) -> Task<Result<LoadedProviders, AppError>>>;
pub type SetInterval = Rc<dyn Fn(Box<dyn FnMut()>, f64) -> Box<dyn IntervalHandle>>;

pub struct ProviderModelCatalogOptions {
    /// The lists of the providers the predicate accepts.
    pub load: Load,
    pub now: Rc<dyn Fn() -> f64>,
    /// Staleness window in milliseconds.
    pub ttl_ms: f64,
    pub persist: Option<Rc<dyn CatalogPersist>>,
    /// The global `setInterval` when absent.
    pub set_interval: Option<SetInterval>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RefreshOptions<'a> {
    pub only_due: bool,
    /// Read that one list again, fresh or not.
    pub seat: Option<&'a str>,
}

struct CacheEntry {
    /// Each an object with a string `id`.
    models: Vec<Value>,
    fetched_at: f64,
}

fn normalize_name(value: &str) -> String {
    to_lower_case(trim(value))
}

/// A served model as the object the loader built; an absent field is no property.
fn model_object(model: ServedModel) -> Value {
    let mut object = Object::new();
    object.insert("id", model.id.as_str());
    let fields = [
        ("type", model.r#type.map(Value::from)),
        ("createdAt", model.created_at.map(Value::from)),
        ("contextWindow", model.context_window.map(Value::from)),
        ("maxOutput", model.max_output.map(Value::from)),
        ("status", model.status.map(Value::from)),
    ];
    for (name, value) in fields {
        if let Some(value) = value {
            object.insert(name, value);
        }
    }
    Value::Object(object)
}

/// The typed reading of a cached model: a field of another type than it says is left out.
fn served_model(model: &Value) -> ServedModel {
    let text = |name| {
        model
            .get(name)
            .and_then(Value::as_str)
            .map(|s| s.to_string_lossy())
    };
    let number = |name| model.get(name).and_then(Value::as_number);
    ServedModel {
        id: text("id").unwrap_or_default(),
        r#type: text("type"),
        created_at: number("createdAt"),
        context_window: number("contextWindow"),
        max_output: number("maxOutput"),
        status: text("status"),
    }
}

type Listener = Rc<dyn Fn()>;

#[cfg(feature = "test-hooks")]
thread_local! {
    static CREATED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// The address of each catalog [`ProviderModelCatalog::create`] made on this thread.
#[cfg(feature = "test-hooks")]
#[must_use]
pub fn created_catalogs() -> Vec<usize> {
    CREATED.with_borrow(Clone::clone)
}

pub struct ProviderModelCatalog {
    load: Load,
    listeners: RefCell<Vec<(u64, Listener)>>,
    last_listener: Cell<u64>,
    now: Rc<dyn Fn() -> f64>,
    ttl_ms: f64,
    persist: Option<Rc<dyn CatalogPersist>>,
    cache: RefCell<LinkedHashMap<String, CacheEntry>>,
    set_interval: SetInterval,
    auto_refresh_timer: RefCell<Option<Box<dyn IntervalHandle>>>,
    refresh_in_flight: Cell<bool>,
    me: Weak<ProviderModelCatalog>,
}

impl ProviderModelCatalog {
    pub fn new(options: ProviderModelCatalogOptions) -> Rc<Self> {
        let set_interval_fn = options.set_interval.unwrap_or_else(|| {
            Rc::new(|callback, ms| Box::new(set_interval(ms, callback)) as Box<dyn IntervalHandle>)
        });
        Rc::new_cyclic(|me| Self {
            load: options.load,
            listeners: RefCell::default(),
            last_listener: Cell::new(0),
            now: options.now,
            ttl_ms: options.ttl_ms,
            persist: options.persist,
            cache: RefCell::default(),
            set_interval: set_interval_fn,
            auto_refresh_timer: RefCell::default(),
            refresh_in_flight: Cell::new(false),
            me: me.clone(),
        })
    }

    /// Refreshes the catalog every `interval_ms`, skipping a tick while the last is in flight.
    /// The timer keeps the catalog until [`Self::stop_auto_refresh`].
    pub fn start_auto_refresh(self: &Rc<Self>, interval_ms: f64) {
        self.stop_auto_refresh();
        let catalog = self.clone();
        let timer = (self.set_interval)(
            Box::new(move || {
                if catalog.refresh_in_flight.replace(true) {
                    return;
                }
                let catalog = catalog.clone();
                let refreshing = start(catalog.clone().refresh(RefreshOptions {
                    only_due: true,
                    seat: None,
                }));
                // `.finally`
                drop(start(async move {
                    refreshing.await;
                    catalog.refresh_in_flight.set(false);
                }));
            }),
            interval_ms,
        );
        timer.unref();
        self.auto_refresh_timer.replace(Some(timer));
    }

    /// Stops the periodic refresh. Safe to call when not running.
    pub fn stop_auto_refresh(&self) {
        let timer = self.auto_refresh_timer.borrow_mut().take();
        if let Some(timer) = timer {
            timer.clear();
        }
    }

    /// The catalog with what was persisted already read.
    pub async fn create(options: ProviderModelCatalogOptions) -> Result<Rc<Self>, AppError> {
        let catalog = Self::new(options);
        let init = start(catalog.clone().init());
        init.await?;
        #[cfg(feature = "test-hooks")]
        CREATED.with_borrow_mut(|made| made.push(Rc::as_ptr(&catalog).addr()));
        Ok(catalog)
    }

    /// Seeds the cache from the persisted snapshot.
    pub async fn init(self: Rc<Self>) -> Result<(), AppError> {
        let Some(persist) = &self.persist else {
            return Ok(());
        };
        let Some(snapshot) = persist.load().await? else {
            return Ok(());
        };
        if snapshot.get("source") != Some(&Value::from("served")) {
            return Ok(());
        }
        match snapshot.get("providers") {
            Some(Value::Object(providers)) => {
                for (name, entry) in providers.iter() {
                    self.seed(&name.to_string_lossy(), entry);
                }
            }
            Some(Value::Array(providers)) => {
                for (index, entry) in providers.iter().enumerate() {
                    self.seed(&index.to_string(), entry);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn seed(&self, name: &str, entry: &Value) {
        let (Some(models), Some(fetched_at)) = (
            entry.get("models").and_then(Value::as_array),
            entry.get("fetchedAt").and_then(Value::as_number),
        ) else {
            return;
        };
        let models = models
            .iter()
            .filter(|model| model.get("id").and_then(Value::as_str).is_some())
            .cloned()
            .collect();
        self.cache
            .borrow_mut()
            .replace(normalize_name(name), CacheEntry { models, fetched_at });
    }

    /// The cached models of a provider, or none.
    pub fn get_provider_models(&self, provider: &str) -> Vec<ServedModel> {
        self.cache
            .borrow()
            .get(&normalize_name(provider))
            .map_or_else(Vec::new, |entry| {
                entry.models.iter().map(served_model).collect()
            })
    }

    /// A serializable snapshot of the cache.
    pub fn snapshot(&self) -> Value {
        let mut providers = Object::new();
        for (name, entry) in self.cache.borrow().iter() {
            // Assigning `__proto__` sets the object's prototype: no property is added.
            if name == "__proto__" {
                continue;
            }
            let mut object = Object::new();
            object.insert("models", entry.models.clone());
            object.insert("fetchedAt", entry.fetched_at);
            providers.insert(name.as_str(), Value::Object(object));
        }
        let mut snapshot = Object::new();
        snapshot.insert("source", "served");
        snapshot.insert("providers", Value::Object(providers));
        Value::Object(snapshot)
    }

    /// Whether the provider is absent or its entry is older than the TTL.
    pub fn is_stale(&self, provider: &str) -> bool {
        self.get_fetched_at(provider)
            .is_none_or(|fetched_at| (self.now)() - fetched_at > self.ttl_ms)
    }

    pub fn get_fetched_at(&self, provider: &str) -> Option<f64> {
        self.cache
            .borrow()
            .get(&normalize_name(provider))
            .map(|entry| entry.fetched_at)
    }

    /// Reads the lists, keeps them, persists them. A provider the loader leaves out keeps its
    /// entry; a failing loader or store is said in `errors`.
    pub async fn refresh(self: Rc<Self>, options: RefreshOptions<'_>) -> RefreshResult {
        let mut errors = Vec::new();
        let mut models_updated = 0.0;

        let me = self.clone();
        let only_due = options.only_due;
        let seat = options.seat.map(normalize_name);
        let is_due: IsDue = Rc::new(move |provider| match &seat {
            None => !only_due || me.is_stale(provider),
            Some(seat) => normalize_name(provider) == *seat,
        });
        let loaded = match (self.load)(is_due).await {
            Ok(loaded) => loaded,
            Err(error) => {
                errors.push(error.message);
                return result(0.0, errors);
            }
        };

        let fetched_at = (self.now)();
        let read_any = !loaded.is_empty();
        for entry in loaded {
            let models: Vec<Value> = entry
                .models
                .into_iter()
                .map(|model| match model {
                    LoadedModel::Id(id) => model_object(ServedModel {
                        id,
                        r#type: None,
                        created_at: None,
                        context_window: None,
                        max_output: None,
                        status: None,
                    }),
                    LoadedModel::Served(model) => model_object(model),
                })
                .collect();
            models_updated += models.len() as f64;
            self.cache.borrow_mut().replace(
                normalize_name(&entry.name),
                CacheEntry { models, fetched_at },
            );
        }

        if let Some(persist) = &self.persist
            && let Err(error) = persist.save(self.snapshot()).await
        {
            errors.push(error.message);
        }

        if read_any {
            self.notify();
        }
        result(models_updated, errors)
    }

    /// The listeners in the order they were added, those added meanwhile included.
    fn notify(&self) {
        let mut last = 0;
        loop {
            let next = self
                .listeners
                .borrow()
                .iter()
                .find(|(id, _)| *id > last)
                .cloned();
            let Some((id, listener)) = next else {
                return;
            };
            last = id;
            listener();
        }
    }

    /// Told after a refresh that read at least one list; the returned function stops that.
    pub fn on_refresh(&self, listener: Listener) -> impl Fn() + use<> {
        let held = self
            .listeners
            .borrow()
            .iter()
            .any(|(_, held)| Rc::ptr_eq(held, &listener));
        if !held {
            self.last_listener.set(self.last_listener.get() + 1);
            self.listeners
                .borrow_mut()
                .push((self.last_listener.get(), listener.clone()));
        }
        let me = self.me.clone();
        move || {
            if let Some(catalog) = me.upgrade() {
                let mut listeners = catalog.listeners.borrow_mut();
                listeners.retain(|(_, held)| !Rc::ptr_eq(held, &listener));
            }
        }
    }
}

fn result(models_updated: f64, errors: Vec<String>) -> RefreshResult {
    RefreshResult {
        models_updated,
        source: RefreshSource::Cache,
        errors,
    }
}
