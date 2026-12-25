//! What `UnityProjectVault` and `ObsidianVault` hold alike.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::vault::vault_interface::{VaultEdge, VaultId, VaultUpdate};
use sb_log::{Meta, MetaValue};
use sb_rt::Task;
use sb_rt::vault::async_lock::{AsyncLock, Reentrancy};

use super::embedding_adapter::{EmbeddingAdapter, EmbeddingProvider, VectorStore};
use super::error::VaultError;
use super::sqlite_vault_store::SqliteVaultStore;

/// Extraction is skipped above this many UTF-16 code units.
pub(crate) const EXTRACT_MAX_UNITS: usize = 2 * 1024 * 1024;

pub(crate) type Listener = Rc<dyn Fn(VaultUpdate)>;

/// The `EventEmitter`'s `update` listeners.
#[derive(Default)]
pub(crate) struct Updates {
    all: RefCell<Vec<Listener>>,
}

impl Updates {
    /// Gives `off` for this listener, which takes its latest registration away.
    pub(crate) fn on(self: &Rc<Self>, listener: Listener) -> Rc<dyn Fn()> {
        self.all.borrow_mut().push(listener.clone());
        let updates = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(updates) = updates.upgrade() {
                let mut all = updates.all.borrow_mut();
                if let Some(at) = all.iter().rposition(|l| Rc::ptr_eq(l, &listener)) {
                    all.remove(at);
                }
            }
        })
    }

    /// Calls the listeners there are now.
    pub(crate) fn emit(&self, vault_id: &str, changed_paths: Vec<String>) {
        let all = self.all.borrow().clone();
        for listener in all {
            listener(VaultUpdate {
                vault_id: vault_id.to_owned(),
                changed_paths: changed_paths.clone(),
            });
        }
    }
}

pub(crate) struct VaultCore {
    pub id: VaultId,
    pub root_path: String,
    pub db_path: String,
    /// Where `graph.canvas` is written.
    pub canvas_path: String,
    pub store: SqliteVaultStore,
    pub adapter: Rc<EmbeddingAdapter>,
    pub updates: Rc<Updates>,
    edges: RefCell<Option<Rc<Vec<VaultEdge>>>>,
    /// Serializes reindexing and deletion.
    pub write_lock: AsyncLock,
    /// Serializes canvas regenerations.
    pub canvas_lock: AsyncLock,
    pub init_in_flight: RefCell<Option<Task<Result<(), AppError>>>>,
    /// Set by `dispose()`: an index pass stops at its next file.
    pub disposed: Cell<bool>,
    /// The limit of each `searchFts` of a query, as a spy on the store would see it.
    #[cfg(feature = "test-hooks")]
    pub fts_limits: RefCell<Vec<f64>>,
}

pub(crate) struct CoreParts {
    pub id: VaultId,
    pub root_path: String,
    /// Holds `index.db` and `graph.canvas`.
    pub state_dir: String,
    pub db: sb_sqlite::Db,
    pub embedding: Rc<dyn EmbeddingProvider>,
    pub vector_store: Rc<dyn VectorStore>,
}

impl VaultCore {
    pub(crate) fn new(parts: CoreParts) -> Result<Self, VaultError> {
        let db_path = super::node::join(&[&parts.state_dir, "index.db"]);
        // Synchronously, so that the database file can be opened.
        super::node::make_dirs(&parts.state_dir)?;
        let store = SqliteVaultStore::new(&parts.db, &db_path)?;
        Ok(Self {
            id: parts.id,
            root_path: parts.root_path,
            canvas_path: super::node::join(&[&parts.state_dir, "graph.canvas"]),
            db_path,
            store,
            adapter: Rc::new(EmbeddingAdapter::new(
                parts.embedding,
                parts.vector_store,
                None,
            )),
            updates: Rc::default(),
            edges: RefCell::new(None),
            write_lock: AsyncLock::new(),
            canvas_lock: AsyncLock::new(),
            init_in_flight: RefCell::new(None),
            disposed: Cell::new(false),
            #[cfg(feature = "test-hooks")]
            fts_limits: RefCell::default(),
        })
    }

    /// The edges, listed once until something invalidates them.
    pub(crate) fn cached_edges(&self) -> Result<Rc<Vec<VaultEdge>>, VaultError> {
        if let Some(edges) = self.edges.borrow().as_ref() {
            return Ok(edges.clone());
        }
        let edges = Rc::new(self.store.list_edges()?);
        *self.edges.borrow_mut() = Some(edges.clone());
        Ok(edges)
    }

    pub(crate) fn invalidate_edges_cache(&self) {
        *self.edges.borrow_mut() = None;
    }

    /// Drops a file's rows and vectors. Says whether there was one.
    pub(crate) fn delete_indexed(&self, rel_path: &str) -> Result<bool, AppError> {
        if self.store.get_file(rel_path)?.is_none() {
            return Ok(false);
        }
        // The vectors go before the rows that name them.
        for hnsw_id in self.store.list_hnsw_ids_for_path(rel_path)? {
            self.adapter.remove(hnsw_id)?;
        }
        self.store.delete_file(rel_path)?;
        self.invalidate_edges_cache();
        Ok(true)
    }

    /// Removes vectors, one failure not stopping the rest.
    pub(crate) fn remove_vectors(&self, ids: &[f64]) {
        for &id in ids {
            let _ = self.adapter.remove(id);
        }
    }
}

pub(crate) fn reentrancy(error: Reentrancy) -> AppError {
    AppError::new(error.to_string())
}

/// An `Error` as the logger reads it.
pub(crate) fn error_meta(error: &AppError) -> MetaValue {
    sb_log::logger::error_value(
        error.name.as_str(),
        error.message.as_str(),
        None,
        error.code.as_deref().map(MetaValue::from),
        None,
    )
}

pub(crate) fn meta<const N: usize>(entries: [(&str, MetaValue); N]) -> Meta {
    let mut meta = Meta::new();
    for (key, value) in entries {
        meta.insert(key, value);
    }
    meta
}

pub(crate) fn info(message: &str) {
    let _ = sb_log::get_logger_safe().info(message, None);
}

pub(crate) fn warn(message: &str, meta: Option<Meta>) {
    let _ = sb_log::get_logger_safe().warn(message, meta);
}

pub(crate) fn debug(message: &str, meta: Option<Meta>) {
    let _ = sb_log::get_logger_safe().debug(message, meta);
}
