//! `memory/unified/agentdb-memory.ts`: the three-tier memory over SQLite and the vector index.
//!
//! The submodules hold the store's methods by responsibility; this one holds its state and its
//! start and end.

pub(crate) mod analysis_json;
mod embedding_index;
mod entry_store;
mod maintenance;
mod retrieval;
mod stats;
mod write_pipeline;

pub use entry_store::ConsolidationInternals;
#[cfg(any(test, feature = "test-hooks"))]
pub use maintenance::take_enforced_tiers;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::MemoryDecayConfig;
use sb_contracts::memory::unified::unified_memory_interface::UnifiedMemoryConfig;
use sb_contracts::{AppError, LocalFuture};
use sb_log::log;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{Task, TimerHandle, start};
use sb_sqlite::Db;

use super::agentdb_sqlite::{AgentDbSqliteContext, close_sqlite, init_sqlite};
use super::agentdb_vector::{ReEmbedResult, TieringParams, open_agent_db_hnsw_store};
use super::memory_store::AgentStore;
use super::task_execution_store::TaskExecutionStore;
use super::user_profile_store::UserProfileStore;
use crate::memory::text_index::TextIndex;

type ReEmbedPass = Task<Result<ReEmbedResult, AppError>>;

/// `openAgentDbHnswStore(dbPath, config)`.
pub type OpenStore = Rc<
    dyn Fn(
        String,
        UnifiedMemoryConfig,
    ) -> LocalFuture<'static, Result<Rc<dyn AgentStore>, AppError>>,
>;

fn open_hnsw(
    db_path: String,
    config: UnifiedMemoryConfig,
) -> LocalFuture<'static, Result<Rc<dyn AgentStore>, AppError>> {
    Box::pin(async move {
        let store = open_agent_db_hnsw_store(db_path, config).await?;
        Ok(Rc::new(store) as Rc<dyn AgentStore>)
    })
}

/// `this.config`, which is replaced when the embedding size changes. Those who took the old one
/// keep it, so the replaced ones stay.
struct Config {
    value: UnifiedMemoryConfig,
    next: OnceCell<Box<Config>>,
}

impl Config {
    fn latest(&self) -> &Config {
        let mut node = self;
        while let Some(next) = node.next.get() {
            node = next;
        }
        node
    }
}

struct Inner {
    config: Config,
    sqlite: AgentDbSqliteContext,
    store: RefCell<Option<Rc<dyn AgentStore>>>,
    /// A store the rebuild has made and not yet set.
    made_store: RefCell<Option<Rc<dyn AgentStore>>>,
    open_store: RefCell<OpenStore>,
    write_mutex: Rc<HnswWriteMutex>,
    text_index: Rc<RefCell<TextIndex>>,
    cached_analysis: RefCell<Option<(String, Rc<StradaProjectAnalysis>)>>,
    is_initialized: Cell<bool>,
    search_times: RefCell<Vec<f64>>,
    tiering_timer: RefCell<Option<TimerHandle>>,
    tiering_params: Cell<Option<TieringParams>>,
    decay_timer: RefCell<Option<TimerHandle>>,
    decay_config: RefCell<Option<MemoryDecayConfig>>,
    user_profile_store: RefCell<Option<Rc<UserProfileStore>>>,
    task_execution_store: RefCell<Option<Rc<TaskExecutionStore>>>,
    rebuild_in_progress: Cell<bool>,
    /// The rebuild for a new embedding size, while it runs.
    size_rebuild: RefCell<Option<Task<()>>>,
    /// Re-embed passes in flight.
    re_embed_passes: RefCell<Vec<(u64, ReEmbedPass)>>,
    last_pass: Cell<u64>,
    shutting_down: Cell<bool>,
    caller_vector_warned: Cell<bool>,
    cache_hits: Cell<f64>,
    cache_misses: Cell<f64>,
}

/// `AgentDBMemory`. A clone is the same memory.
#[derive(Clone)]
pub struct AgentDbMemory(Rc<Inner>);

impl AgentDbMemory {
    /// `db` is the database thread its SQLite calls run on.
    pub fn new(config: UnifiedMemoryConfig, db: Db) -> Self {
        let sqlite = AgentDbSqliteContext::new(db, config.db_path.clone());
        AgentDbMemory(Rc::new(Inner {
            config: Config {
                value: config,
                next: OnceCell::new(),
            },
            sqlite,
            store: RefCell::new(None),
            made_store: RefCell::new(None),
            open_store: RefCell::new(Rc::new(open_hnsw)),
            write_mutex: Rc::new(HnswWriteMutex::new()),
            text_index: Rc::new(RefCell::new(TextIndex::new())),
            cached_analysis: RefCell::new(None),
            is_initialized: Cell::new(false),
            search_times: RefCell::new(Vec::new()),
            tiering_timer: RefCell::new(None),
            tiering_params: Cell::new(None),
            decay_timer: RefCell::new(None),
            decay_config: RefCell::new(None),
            user_profile_store: RefCell::new(None),
            task_execution_store: RefCell::new(None),
            rebuild_in_progress: Cell::new(false),
            size_rebuild: RefCell::new(None),
            re_embed_passes: RefCell::new(Vec::new()),
            last_pass: Cell::new(0),
            shutting_down: Cell::new(false),
            caller_vector_warned: Cell::new(false),
            cache_hits: Cell::new(0.0),
            cache_misses: Cell::new(0.0),
        }))
    }

    /// `this.config`.
    pub fn config(&self) -> &UnifiedMemoryConfig {
        &self.0.config.latest().value
    }

    fn store(&self) -> Option<Rc<dyn AgentStore>> {
        self.0.store.borrow().clone()
    }

    pub async fn initialize(&self) -> Result<(), AppError> {
        let initialized = self.open().await;
        if initialized.is_err() {
            // Release what this attempt opened: the caller falls back to another backend.
            *self.0.store.borrow_mut() = None;
            *self.0.user_profile_store.borrow_mut() = None;
            *self.0.task_execution_store.borrow_mut() = None;
            close_sqlite(&self.0.sqlite);
        }
        initialized
    }

    async fn open(&self) -> Result<(), AppError> {
        if self.0.is_initialized.get() {
            return Ok(());
        }
        self.0.shutting_down.set(false);

        let db_path = self.0.sqlite.db_path.clone();
        log!(
            Info,
            "[AgentDBMemory] Initializing unified memory",
            "dbPath" => db_path.as_str(),
            "dimensions" => self.config().dimensions
        );

        make_directory(&db_path)?;

        init_sqlite(&self.0.sqlite).map_err(|e| AppError {
            name: e.name().to_owned(),
            ..AppError::new(e.message())
        })?;

        if self.0.sqlite.sqlite_init_failed.get() && self.0.sqlite.connection().is_none() {
            log!(
                Warn,
                "[AgentDBMemory] Running in degraded mode — SQLite persistence unavailable"
            );
        }

        // The profile and task stores share the database.
        if let Some(handle) = self.0.sqlite.connection() {
            let profiles = UserProfileStore::new(self.0.sqlite.db.clone(), handle.clone())
                .map_err(|e| store_error(&e))?;
            *self.0.user_profile_store.borrow_mut() = Some(Rc::new(profiles));
            let tasks = TaskExecutionStore::new(self.0.sqlite.db.clone(), handle)
                .map_err(|e| store_error(&e))?;
            *self.0.task_execution_store.borrow_mut() = Some(Rc::new(tasks));
        }

        // A persisted index that no longer fits is discarded while opening; loading rebuilds
        // the index from SQLite either way.
        let open = self.0.open_store.borrow().clone();
        let store = start(open(db_path, self.config().clone())).await?;
        // Background compaction goes through the mutex that serializes every other write.
        store.set_write_serializer(self.0.write_mutex.clone());
        *self.0.store.borrow_mut() = Some(store);

        let this = self.clone();
        start(async move { this.load_entries().await }).await;

        self.0.is_initialized.set(true);

        let elements = match self.store().and_then(|s| s.count()) {
            Some(count) => count?,
            None => 0.0,
        };
        log!(
            Info,
            "[AgentDBMemory] Initialization complete",
            "entries" => self.0.sqlite.entries.borrow().len() as f64,
            "hnswElements" => elements
        );
        Ok(())
    }

    pub async fn shutdown(&self) -> Result<(), AppError> {
        if !self.0.is_initialized.get() {
            return Ok(());
        }
        log!(Info, "[AgentDBMemory] Shutting down");
        self.0.shutting_down.set(true);

        // A rebuild for a new embedding size writes SQLite and the index and restarts
        // auto-tiering when done.
        let rebuilding = self.0.size_rebuild.borrow().clone();
        if let Some(rebuilding) = rebuilding {
            rebuilding.await;
        }
        // A re-embed pass stops at its next batch once `shutting_down` is set.
        let passes: Vec<_> = self
            .0
            .re_embed_passes
            .borrow()
            .iter()
            .map(|(_, pass)| pass.clone())
            .collect();
        if !passes.is_empty() {
            sb_rt::all(passes).await;
        }

        // No sweep during the save.
        self.stop_auto_tiering();
        self.stop_decay();

        let this = self.clone();
        start(async move { this.save_entries() }).await;

        if let Some(store) = self.store() {
            start(store.shutdown()).await?;
        }

        close_sqlite(&self.0.sqlite);
        self.0.is_initialized.set(false);
        Ok(())
    }

    pub fn get_user_profile_store(&self) -> Option<Rc<UserProfileStore>> {
        self.0.user_profile_store.borrow().clone()
    }

    pub fn get_task_execution_store(&self) -> Option<Rc<TaskExecutionStore>> {
        self.0.task_execution_store.borrow().clone()
    }
}

fn store_error(error: &super::StoreError) -> AppError {
    AppError {
        name: error.name().to_owned(),
        ..AppError::new(error.to_string())
    }
}

/// `if (!existsSync(dir)) mkdirSync(dir, { recursive: true })`.
fn make_directory(dir: &str) -> Result<(), AppError> {
    let path = std::path::Path::new(dir);
    if path.exists() {
        return Ok(());
    }
    sb_log::node_fs::make_dirs(path)
        .map_err(|e| AppError::new(format!("{}, mkdir '{dir}'", sb_log::node_fs::reason(&e))))
}

/// What the tests put in place of the store.
#[cfg(any(test, feature = "test-hooks"))]
impl AgentDbMemory {
    /// What `initialize` opens the store with.
    pub fn set_store_opener(&self, open: OpenStore) {
        *self.0.open_store.borrow_mut() = open;
    }

    /// `memory.hnswStore = store`.
    pub fn set_store(&self, store: Option<Rc<dyn AgentStore>>) {
        *self.0.store.borrow_mut() = store;
    }

    pub fn hnsw_store(&self) -> Option<Rc<dyn AgentStore>> {
        self.store()
    }
}
