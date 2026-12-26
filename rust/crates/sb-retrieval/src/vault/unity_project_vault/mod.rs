//! `vault/unity-project-vault.ts`. `SelfVault` and `DevKnowledgeVault`, which extend it, are
//! the same type with another [`Variant`].

mod canvas_projection;
mod file_reindexer;
mod graph_queries;
mod hybrid_query;
mod index_pass;
mod vault_fs;
mod vault_lifecycle;
mod watch_adapter;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::vault::vault_interface::{
    IVault, VaultBacklinks, VaultEdge, VaultFile, VaultId, VaultKind, VaultQuery, VaultQueryResult,
    VaultStats, VaultSymbol, VaultSyncResult,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::start;

use super::embedding_adapter::{EmbeddingProvider, VectorStore};
use super::framework_vault_targets::IncludePath;
use super::node;
use super::vault_core::{CoreParts, Listener, VaultCore, reentrancy};
use super::watcher::WatchBackend;
use super::write_hook::ReindexingVault;

pub(crate) use canvas_projection::{publish, read_canvas, serialized_canvas};
#[cfg(any(test, feature = "test-hooks"))]
pub use canvas_projection::fail_canvas_writes;
pub(crate) use file_reindexer::{chunks_to_embed, embed_chunks, extract_lang, file_kind};
pub(crate) use graph_queries::list_backlinks;
pub(crate) use hybrid_query::{query, stats};
pub(crate) use index_pass::{delete_locked, first_paths, indexed_paths};
pub(crate) use vault_fs::read_file;
pub(crate) use vault_lifecycle::{needs_no_init, prepare, sync_result, wait_for_init};
pub(crate) use watch_adapter::{Watching, blocked, ingest, watcher};

/// `UnityVaultDeps`.
pub struct UnityVaultDeps {
    pub id: VaultId,
    pub root_path: String,
    pub embedding: Rc<dyn EmbeddingProvider>,
    pub vector_store: Rc<dyn VectorStore>,
    /// Which vault-relative paths this vault indexes. Absent: the whole root.
    pub include_path: Option<IncludePath>,
    /// Where the index, its canvas and its working folder live. Absent:
    /// `<rootPath>/.strada/vault`.
    pub state_dir: Option<String>,
    /// The database thread.
    pub db: sb_sqlite::Db,
    /// What watches the files. Absent: the system's notices.
    pub watch_backend: Option<Rc<dyn WatchBackend>>,
}

/// Which class of the original the vault is.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Variant {
    Unity,
    SelfVault,
    Knowledge,
}

pub(crate) struct Inner {
    pub core: Rc<VaultCore>,
    pub variant: Variant,
    pub state_dir: String,
    pub include_path: Option<IncludePath>,
    watch_backend: Option<Rc<dyn WatchBackend>>,
    pub watcher: RefCell<Option<Watching>>,
    pub initialized: Cell<bool>,
    last_embed_warn_at_ms: Cell<f64>,
    #[cfg(feature = "test-hooks")]
    before_reindex: RefCell<Option<BeforeReindex>>,
}

/// Run at the start of every `reindexFile`, as a spy on the method would be.
#[cfg(feature = "test-hooks")]
pub type BeforeReindex = Rc<dyn Fn(&str) -> sb_rt::Task<()>>;

/// `UnityProjectVault`. Clones are one vault.
#[derive(Clone)]
pub struct UnityProjectVault(pub(crate) Rc<Inner>);

impl UnityProjectVault {
    pub fn new(deps: UnityVaultDeps) -> Result<Self, AppError> {
        Self::with_variant(deps, Variant::Unity)
    }

    pub(crate) fn with_variant(deps: UnityVaultDeps, variant: Variant) -> Result<Self, AppError> {
        let state_dir = deps
            .state_dir
            .unwrap_or_else(|| node::join(&[&deps.root_path, ".strada/vault"]));
        let core = VaultCore::new(CoreParts {
            id: deps.id,
            root_path: deps.root_path,
            state_dir: state_dir.clone(),
            db: deps.db,
            embedding: deps.embedding,
            vector_store: deps.vector_store,
        })?;
        Ok(Self(Rc::new(Inner {
            core: Rc::new(core),
            variant,
            state_dir,
            include_path: deps.include_path,
            watch_backend: deps.watch_backend,
            watcher: RefCell::new(None),
            initialized: Cell::new(false),
            last_embed_warn_at_ms: Cell::new(0.0),
            #[cfg(feature = "test-hooks")]
            before_reindex: RefCell::default(),
        })))
    }

    #[cfg(feature = "test-hooks")]
    pub fn fts_limits(&self) -> Vec<f64> {
        self.0.core.fts_limits.borrow().clone()
    }

    #[cfg(feature = "test-hooks")]
    pub fn before_reindex_file(&self, hook: BeforeReindex) {
        *self.0.before_reindex.borrow_mut() = Some(hook);
    }

    pub(crate) fn has_watcher(&self) -> bool {
        self.0.watcher.borrow().is_some()
    }

    /// `reindexFile`: says whether anything changed.
    pub async fn reindex_file(self, rel_path: String) -> Result<bool, AppError> {
        #[cfg(feature = "test-hooks")]
        {
            let hook = self.0.before_reindex.borrow().clone();
            if let Some(hook) = hook {
                hook(&rel_path).await;
            }
        }
        let held = self.clone();
        let run = self.0.core.write_lock.run(move || async move {
            if held.0.variant == Variant::SelfVault {
                super::self_vault::reindex_file_internal(held, rel_path).await
            } else {
                file_reindexer::reindex_file_internal(held, rel_path).await
            }
        });
        run.await.map_err(reentrancy)?
    }

    pub(crate) async fn reindex_as_unity(self, rel_path: String) -> Result<bool, AppError> {
        file_reindexer::reindex_file_internal(self, rel_path).await
    }

    pub(crate) async fn regenerate(self) -> Result<(), AppError> {
        canvas_projection::regenerate(self.0.core.clone()).await
    }

    /// `startWatch(debounceMs = 800)`.
    pub async fn watch(self, debounce_ms: Option<f64>) -> Result<(), AppError> {
        let debounce_ms = debounce_ms.unwrap_or(watch_adapter::DEFAULT_DEBOUNCE_MS);
        watch_adapter::start_watch(self, debounce_ms).await
    }

    pub async fn stop_watch(self) {
        watch_adapter::stop_watch(self).await;
    }

    /// `stop()`.
    pub async fn stop(self) -> Result<(), AppError> {
        start(vault_lifecycle::dispose(self)).await
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for UnityProjectVault {
    fn id(&self) -> VaultId {
        self.0.core.id.clone()
    }

    fn kind(&self) -> VaultKind {
        match self.0.variant {
            Variant::Unity => VaultKind::UnityProject,
            Variant::SelfVault => VaultKind::Self_,
            Variant::Knowledge => VaultKind::Knowledge,
        }
    }

    fn root_path(&self) -> String {
        self.0.core.root_path.clone()
    }

    async fn init(&self) -> Result<(), AppError> {
        vault_lifecycle::init(self.clone()).await
    }

    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        vault_lifecycle::sync(self.clone()).await
    }

    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        hybrid_query::query(self.0.core.clone(), q).await
    }

    async fn stats(&self) -> Result<VaultStats, AppError> {
        hybrid_query::stats(self.0.core.clone()).await
    }

    async fn dispose(&self) -> Result<(), AppError> {
        vault_lifecycle::dispose(self.clone()).await
    }

    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(self.0.core.store.list_files(None)?)
    }

    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        vault_fs::read_file(self.0.core.clone(), path.to_owned()).await
    }

    fn write_file<'a>(
        &'a self,
        path: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        Some(Box::pin(vault_fs::write_file(
            self.0.core.clone(),
            path.to_owned(),
            content.clone(),
        )))
    }

    fn on_update(&self, listener: Listener) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(self.0.core.updates.on(listener))
    }

    fn retrieval_is_semantic(&self) -> Option<Result<bool, AppError>> {
        Some(Ok(self.0.core.adapter.is_semantic()))
    }

    fn find_callers<'a>(
        &'a self,
        symbol_id: &'a str,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultEdge>, AppError>>> {
        Some(Box::pin(async move {
            graph_queries::find_callers(&self.0.core, symbol_id)
        }))
    }

    fn find_symbols_by_name<'a>(
        &'a self,
        name: &'a str,
        limit: Option<f64>,
    ) -> Option<LocalFuture<'a, Result<Vec<VaultSymbol>, AppError>>> {
        Some(Box::pin(async move {
            Ok(self.0.core.store.find_symbols_by_name(name, limit)?)
        }))
    }

    fn list_backlinks<'a>(
        &'a self,
        path: &'a str,
    ) -> Option<LocalFuture<'a, Result<VaultBacklinks, AppError>>> {
        Some(Box::pin(graph_queries::list_backlinks(
            self.0.core.clone(),
            path.to_owned(),
            graph_queries::find_callers,
        )))
    }

    fn read_canvas(&self) -> Option<LocalFuture<'_, Result<Value, AppError>>> {
        Some(Box::pin(canvas_projection::read_canvas(
            self.0.core.clone(),
        )))
    }

    fn regenerate_canvas(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        Some(Box::pin(self.clone().regenerate()))
    }

    fn reindex_file(&self, path: String) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        Some(Box::pin(UnityProjectVault::reindex_file(
            self.clone(),
            path,
        )))
    }

    fn start_watch(
        &self,
        debounce_ms: Option<f64>,
    ) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        Some(Box::pin(self.clone().watch(debounce_ms)))
    }
}

impl ReindexingVault for UnityProjectVault {
    fn root_path(&self) -> String {
        self.0.core.root_path.clone()
    }

    fn reindex_file(&self, rel_path: String) -> LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(UnityProjectVault::reindex_file(self.clone(), rel_path))
    }
}
