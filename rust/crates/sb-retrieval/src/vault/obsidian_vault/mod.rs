//! `vault/obsidian-vault.ts`: notes read from the file system, written through the REST API.
//! `query`, `stats`, the edge cache, backlinks, `readCanvas` and the deletion are
//! `UnityProjectVault`'s.

mod canvas_writer;
mod index_engine;
mod lifecycle;
mod links;
mod writeback;

use std::cell::Cell;
use std::rc::Rc;

use sb_contracts::vault::vault_interface::{
    EdgeKind, IVault, VaultBacklinks, VaultEdge, VaultFile, VaultId, VaultKind,
    VaultNoteWriteResult, VaultQuery, VaultQueryResult, VaultStats, VaultSymbol, VaultSyncResult,
};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::start;

use super::embedding_adapter::{EmbeddingProvider, VectorStore};
use super::node;
use super::obsidian_client::{ObsidianApiClient, ObsidianApiConfig, ObsidianTransport};
use super::path_policy::redact_paths_in_message;
use super::unity_project_vault::{list_backlinks, query, read_canvas, read_file, stats};
use super::vault_core::{CoreParts, Listener, VaultCore};
use super::write_hook::ReindexingVault;

const FALLBACK_LIMIT: usize = 50;

/// `ObsidianVaultDeps`.
pub struct ObsidianVaultDeps {
    pub id: VaultId,
    pub root_path: String,
    pub embedding: Rc<dyn EmbeddingProvider>,
    pub vector_store: Rc<dyn VectorStore>,
    pub obsidian: ObsidianApiConfig,
    /// The database thread.
    pub db: sb_sqlite::Db,
    /// What the API client sends through.
    pub transport: Rc<dyn ObsidianTransport>,
}

struct Inner {
    core: Rc<VaultCore>,
    /// The root's real path, taken once, for redaction.
    realpath_root: String,
    client: ObsidianApiClient,
    /// Set when a canvas write fails: the next sync derives it again.
    canvas_dirty: Cell<bool>,
}

/// `ObsidianVault`. Clones are one vault.
#[derive(Clone)]
pub struct ObsidianVault(Rc<Inner>);

/// `ObsidianVault.findCallers`: the name tail matches by suffix.
fn find_callers(core: &VaultCore, symbol_id: &str) -> Result<Vec<VaultEdge>, AppError> {
    let direct = core.store.find_callers_of(symbol_id)?;
    if !direct.is_empty() {
        return Ok(direct);
    }
    let tail = symbol_id.rsplit("::").next().unwrap_or_default();
    let short = tail.rsplit('.').next().unwrap_or_default();
    if short.is_empty() {
        return Ok(Vec::new());
    }
    let (scoped, member) = (format!("::{short}"), format!(".{short}"));
    Ok(core
        .cached_edges()?
        .iter()
        .filter(|e| {
            e.kind == EdgeKind::Calls
                && (e.to_symbol.ends_with(&scoped) || e.to_symbol.ends_with(&member))
        })
        .take(FALLBACK_LIMIT)
        .cloned()
        .collect())
}

impl ObsidianVault {
    pub fn new(deps: ObsidianVaultDeps) -> Result<Self, AppError> {
        let realpath_root =
            node::realpath(&deps.root_path).unwrap_or_else(|_| deps.root_path.clone());
        let state_dir = node::join(&[&deps.root_path, ".strada/vault"]);
        let core = VaultCore::new(CoreParts {
            id: deps.id,
            root_path: deps.root_path,
            state_dir,
            db: deps.db,
            embedding: deps.embedding,
            vector_store: deps.vector_store,
        })?;
        Ok(Self(Rc::new(Inner {
            core: Rc::new(core),
            realpath_root,
            client: ObsidianApiClient::new(deps.obsidian, deps.transport.as_ref()),
            canvas_dirty: Cell::new(false),
        })))
    }

    /// A message without the vault's and the home directory's absolute paths.
    fn redact(&self, message: &str) -> String {
        redact_paths_in_message(message, &self.0.core.root_path, Some(&self.0.realpath_root))
    }

    fn redact_error(&self, error: &AppError) -> AppError {
        AppError::new(self.redact(&error.message))
    }

    /// `stop()`.
    pub async fn stop(self) -> Result<(), AppError> {
        start(lifecycle::dispose(self)).await
    }
}

#[async_trait::async_trait(?Send)]
impl IVault for ObsidianVault {
    fn id(&self) -> VaultId {
        self.0.core.id.clone()
    }

    fn kind(&self) -> VaultKind {
        VaultKind::Obsidian
    }

    fn root_path(&self) -> String {
        self.0.core.root_path.clone()
    }

    async fn init(&self) -> Result<(), AppError> {
        lifecycle::init(self.clone()).await
    }

    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        index_engine::sync(self.clone()).await
    }

    async fn query(&self, q: VaultQuery) -> Result<VaultQueryResult, AppError> {
        query(self.0.core.clone(), q).await
    }

    async fn stats(&self) -> Result<VaultStats, AppError> {
        stats(self.0.core.clone()).await
    }

    async fn dispose(&self) -> Result<(), AppError> {
        lifecycle::dispose(self.clone()).await
    }

    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok(self.0.core.store.list_files(None)?)
    }

    async fn read_file(&self, path: &str) -> Result<String, AppError> {
        read_file(self.0.core.clone(), path.to_owned()).await
    }

    fn write_file<'a>(
        &'a self,
        path: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        Some(Box::pin(writeback::write_file(
            self.clone(),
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
        Some(Box::pin(
            async move { find_callers(&self.0.core, symbol_id) },
        ))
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
        Some(Box::pin(list_backlinks(
            self.0.core.clone(),
            path.to_owned(),
            find_callers,
        )))
    }

    fn read_canvas(&self) -> Option<LocalFuture<'_, Result<Value, AppError>>> {
        Some(Box::pin(read_canvas(self.0.core.clone())))
    }

    fn regenerate_canvas(&self) -> Option<LocalFuture<'_, Result<(), AppError>>> {
        let regenerated = canvas_writer::regenerate(self.clone());
        Some(Box::pin(async move { regenerated.await.map(|_| ()) }))
    }

    fn reindex_file<'a>(
        &'a self,
        path: &'a str,
    ) -> Option<LocalFuture<'a, Result<bool, AppError>>> {
        Some(Box::pin(index_engine::reindex_file(
            self.clone(),
            path.to_owned(),
        )))
    }

    fn append_note<'a>(
        &'a self,
        path: &'a str,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<VaultNoteWriteResult, AppError>>> {
        Some(Box::pin(writeback::append(
            self.clone(),
            path.to_owned(),
            None,
            content.clone(),
        )))
    }

    fn append_to_heading<'a>(
        &'a self,
        path: &'a str,
        heading: &'a JsString,
        content: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<VaultNoteWriteResult, AppError>>> {
        Some(Box::pin(writeback::append(
            self.clone(),
            path.to_owned(),
            Some(heading.clone()),
            content.clone(),
        )))
    }

    fn search_obsidian<'a>(
        &'a self,
        query: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<Value, AppError>>> {
        let client = self.0.client.clone();
        Some(Box::pin(client.search(query.clone())))
    }
}

impl ReindexingVault for ObsidianVault {
    fn root_path(&self) -> String {
        self.0.core.root_path.clone()
    }

    fn reindex_file(&self, rel_path: String) -> LocalFuture<'static, Result<bool, AppError>> {
        Box::pin(index_engine::reindex_file(self.clone(), rel_path))
    }
}
