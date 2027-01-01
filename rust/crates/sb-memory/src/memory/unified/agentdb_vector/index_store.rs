//! The HNSW store of the memory: its entries, its configuration, opening and rebuilding it.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::memory::unified::unified_memory_interface::{
    UnifiedMemoryConfig, UnifiedMemoryEntry,
};
use sb_contracts::rag::types::VectorEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::log;
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{HnswVectorStore, create_hnsw_vector_store};
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{start, yield_now};

use super::{can_enter_index, embed_entry, index_provenance};
use crate::memory::unified::agentdb_sqlite::{
    AgentDbSqliteContext, EntryRef, kept, load_entries_without_hnsw, persist_entry, thrown,
};

/// A hit of a search, as far as the memory reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    pub id: String,
    pub score: f64,
}

pub type StoreFuture<T> = LocalFuture<'static, Result<T, AppError>>;

/// What the memory asks of its vector store. The callers `start` each future at the call.
pub trait MemoryVectorStore {
    fn has(&self, id: &str) -> bool;
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()>;
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()>;
    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>>;
    /// Whether the store can change its vector size in place.
    fn can_reset_dimensions(&self) -> bool;
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError>;
    /// Gates the store's background compaction behind the write mutex.
    fn set_write_serializer(&self, mutex: Rc<HnswWriteMutex>);
}

impl MemoryVectorStore for HnswVectorStore {
    fn has(&self, id: &str) -> bool {
        HnswVectorStore::has(self, id)
    }

    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        let store = self.clone();
        Box::pin(async move { Ok(HnswVectorStore::upsert(&store, entries).await?) })
    }

    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        let store = self.clone();
        Box::pin(async move { Ok(HnswVectorStore::remove(&store, ids).await?) })
    }

    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        let found = HnswVectorStore::search(self, query, top_k)
            .map(|hits| {
                hits.into_iter()
                    .map(|h| SearchHit {
                        id: h.id,
                        score: h.score,
                    })
                    .collect::<Vec<_>>()
            })
            .map_err(AppError::from);
        Box::pin(std::future::ready(found))
    }

    fn can_reset_dimensions(&self) -> bool {
        true
    }

    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        Ok(HnswVectorStore::reset_dimensions(self, dimensions)?)
    }

    fn set_write_serializer(&self, mutex: Rc<HnswWriteMutex>) {
        HnswVectorStore::set_write_serializer(self, Some(mutex));
    }
}

/// What a tiering timer was started with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TieringParams {
    pub interval_ms: f64,
    pub promotion_threshold: f64,
    pub demotion_timeout_days: f64,
}

/// What the vector helpers need of a store (`AgentDBVectorContext`).
pub trait AgentDbVectorContext {
    fn sqlite(&self) -> &AgentDbSqliteContext;
    fn config(&self) -> &UnifiedMemoryConfig;
    fn hnsw_store(&self) -> Option<Rc<dyn MemoryVectorStore>>;
    fn set_hnsw_store(&self, store: Rc<dyn MemoryVectorStore>);
    fn write_mutex(&self) -> Rc<HnswWriteMutex>;
    fn rebuild_in_progress(&self) -> &Cell<bool>;
    /// `tieringTimer !== null`.
    fn tiering_timer_active(&self) -> bool;
    fn tiering_params(&self) -> Option<TieringParams>;
    fn start_auto_tiering(&self, params: TieringParams);
    fn stop_auto_tiering(&self);
    /// `createHNSWVectorStore`.
    fn create_store(&self, path: String, config: Object) -> StoreFuture<Rc<dyn MemoryVectorStore>> {
        Box::pin(create(path, config))
    }
}

async fn create(path: String, config: Object) -> Result<Rc<dyn MemoryVectorStore>, AppError> {
    Ok(Rc::new(create_hnsw_vector_store(&path, &config).await?))
}

/// The chunk and entry of one memory in the index.
pub fn to_vector_entry(
    id: &str,
    content: &JsString,
    chat_id: Option<&str>,
    embedding: Vec<f64>,
    created_at: f64,
    access_count: f64,
) -> VectorEntry {
    VectorEntry {
        id: id.to_owned(),
        vector: embedding,
        chunk: chunk_from_value(&chunk_value(
            id,
            Value::String(content.clone()),
            Value::from(chat_id.unwrap_or("memory")),
            created_at,
        )),
        added_at: created_at,
        access_count,
        last_accessed_at: None,
    }
}

/// The chunk as the index's metadata file holds it, its members in this order.
fn chunk_value(id: &str, content: Value, file_path: Value, created_at: f64) -> Value {
    let mut chunk = Object::new();
    chunk.insert("id", id);
    chunk.insert("content", content);
    chunk.insert("contentHash", "");
    chunk.insert("filePath", file_path);
    chunk.insert("indexedAt", Value::Number(created_at));
    chunk.insert("kind", "class");
    chunk.insert("startLine", Value::Number(0.0));
    chunk.insert("endLine", Value::Number(0.0));
    chunk.insert("language", "typescript");
    Value::Object(chunk)
}

/// [`to_vector_entry`] of an entry as it is now, with `embedding`. The chunk takes a stored
/// content or chat that is no text as it is.
pub(crate) fn vector_entry_of(entry: &UnifiedMemoryEntry, embedding: Vec<f64>) -> VectorEntry {
    let base = &entry.base;
    let made = to_vector_entry(
        &base.id,
        &base.content,
        base.chat_id.as_deref(),
        embedding,
        base.created_at,
        base.access_count,
    );
    let (content, chat) = (kept(entry, "content"), kept(entry, "chatId"));
    if content.is_none() && chat.is_none() {
        return made;
    }
    let chat = chat.cloned().unwrap_or_else(|| {
        let chat = base.chat_id.as_deref();
        Value::from(chat.unwrap_or("memory"))
    });
    let content = content
        .cloned()
        .unwrap_or_else(|| Value::String(base.content.clone()));
    VectorEntry {
        chunk: chunk_from_value(&chunk_value(&base.id, content, chat, base.created_at)),
        ..made
    }
}

/// The HNSW store configuration derived from the memory's.
pub fn agent_db_hnsw_config(config: &UnifiedMemoryConfig) -> Object {
    let tiers = &config.max_entries_per_tier;
    let mut out = Object::new();
    out.insert("dimensions", Value::Number(config.dimensions));
    out.insert(
        "maxElements",
        Value::Number(tiers.working + tiers.ephemeral + tiers.persistent),
    );
    out.insert("M", Value::Number(config.hnsw_params.m));
    out.insert(
        "efConstruction",
        Value::Number(config.hnsw_params.ef_construction),
    );
    out.insert("efSearch", Value::Number(config.hnsw_params.ef_search));
    out.insert("metric", Value::from("cosine"));
    out.insert(
        "quantization",
        Value::from(config.quantization_type.as_str()),
    );
    // The store is bounded by the tier caps, so exact search is a workable fallback.
    out.insert("allowExactFallback", Value::Bool(true));
    out
}

/// `rmSync(path, { recursive: true, force: true })`.
fn remove_tree(path: &str) -> Result<(), AppError> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let removed = match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        // A parent that is a file holds nothing to remove.
        Err(error) if error.kind() == NotADirectory => Ok(()),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() != NotFound => Err(AppError::new(not_removed(&error, path))),
        _ => Ok(()),
    }
}

/// What `rmSync` says of a path it could not remove: its own words, not those of `node:fs`.
fn not_removed(error: &std::io::Error, path: &str) -> String {
    let reason = sb_log::node_fs::reason(error);
    let code = reason.split(':').next().unwrap_or_default();
    let why = match code {
        "EPERM" => "Operation not permitted:",
        "EACCES" => "Permission denied:",
        "ENOTDIR" => "Not a directory:",
        "ENOTEMPTY" => "Directory not empty:",
        _ => {
            let text = error.to_string();
            let text = text.split(" (os error").next().unwrap_or_default();
            return format!(", Unknown error: {text} '{path}'");
        }
    };
    format!("{code}, {why} '{path}'")
}

/// Opens the store at `<db_path>/hnsw`. The saved index is only a cache of SQLite: one that
/// cannot be opened with this configuration is discarded.
pub async fn open_agent_db_hnsw_store(
    db_path: String,
    config: UnifiedMemoryConfig,
) -> Result<HnswVectorStore, AppError> {
    let path = sb_js::path::join(&[&db_path, "hnsw"]);
    let hnsw_config = agent_db_hnsw_config(&config);
    let first = start({
        let (path, hnsw_config) = (path.clone(), hnsw_config.clone());
        async move {
            create_hnsw_vector_store(&path, &hnsw_config)
                .await
                .map_err(AppError::from)
        }
    })
    .await;
    let error = match first {
        Ok(store) => return Ok(store),
        Err(error) => error,
    };
    if !Path::new(&path).exists() {
        return Err(error);
    }
    log!(
        Warn,
        "[AgentDBMemory] Persisted HNSW index cannot be opened with the current configuration; discarding it (it is rebuilt from SQLite)",
        "path" => path.as_str(),
        "dimensions" => config.dimensions,
        "error" => thrown(&error.name, &error.message)
    );
    remove_tree(&path)?;
    // `return createHNSWVectorStore(...)`: the call now, then the two ticks in which an async
    // function takes over the promise it returns.
    let pending = start(async move {
        create_hnsw_vector_store(&path, &hnsw_config)
            .await
            .map_err(AppError::from)
    });
    yield_now().await;
    pending.await
}

/// Rebuilds the index from scratch at the current size, embedding what needs it.
pub async fn rebuild_hnsw_index(ctx: Rc<dyn AgentDbVectorContext>) -> Result<(), AppError> {
    if ctx.rebuild_in_progress().get() {
        log!(
            Warn,
            "[AgentDBMemory] HNSW rebuild already in progress, skipping"
        );
        return Ok(());
    }
    ctx.rebuild_in_progress().set(true);
    let was_tiering = ctx.tiering_timer_active();
    ctx.stop_auto_tiering();
    let outcome = rebuild(&ctx).await;
    ctx.rebuild_in_progress().set(false);
    if was_tiering && let Some(params) = ctx.tiering_params() {
        ctx.start_auto_tiering(params);
    }
    outcome
}

/// What one entry of a rebuild came to.
enum Rebuilt {
    Indexed,
    /// Embedded and written.
    Embedded,
    KeptOut,
}

async fn rebuild(ctx: &Rc<dyn AgentDbVectorContext>) -> Result<(), AppError> {
    let dimensions = ctx.config().dimensions;
    log!(
        Info,
        "[AgentDBMemory] Starting HNSW index rebuild with new dimensions",
        "dimensions" => dimensions
    );

    let path = sb_js::path::join(&[&ctx.sqlite().db_path, "hnsw"]);
    if let Err(error) = remove_tree(&path) {
        log!(
            Warn,
            "[AgentDBMemory] Failed to remove old HNSW index files",
            "error" => thrown(&error.name, &error.message)
        );
    }

    match ctx.hnsw_store().filter(|s| s.can_reset_dimensions()) {
        Some(live) => {
            // Reset in place, so whoever holds the store keeps a working index.
            let mutex = ctx.write_mutex();
            start(async move {
                mutex
                    .with_lock(|| std::future::ready(live.reset_dimensions(dimensions)))
                    .await
            })
            .await?;
        }
        None => {
            let config = agent_db_hnsw_config(ctx.config());
            let store = start(ctx.create_store(path, config)).await?;
            store.set_write_serializer(ctx.write_mutex());
            ctx.set_hnsw_store(store);
        }
    }

    let entries = ctx.sqlite().entries.clone();
    if entries.borrow().is_empty() {
        let loading = ctx.clone();
        start(async move { load_entries_without_hnsw(loading.sqlite()).await }).await;
    }

    let total = entries.borrow().len();
    if total == 0 {
        log!(
            Info,
            "[AgentDBMemory] No entries to re-embed — rebuild complete"
        );
        return Ok(());
    }
    let total = total as f64;

    let mut succeeded = 0.0;
    let mut failed = 0.0;
    let Some(store) = ctx.hnsw_store() else {
        return Ok(());
    };

    let mut place = 0;
    loop {
        let next = entries.borrow().next_after(place);
        let Some((at, entry)) = next else { break };
        place = at;
        match rebuild_one(ctx, &store, &entry).await {
            Ok(Rebuilt::Indexed) => succeeded += 1.0,
            Ok(Rebuilt::Embedded) => {
                succeeded += 1.0;
                if succeeded % 50.0 == 0.0 || succeeded == total {
                    log!(
                        Info,
                        format!(
                            "[AgentDBMemory] Re-embedding {}/{} entries...",
                            succeeded, total
                        )
                    );
                }
            }
            Ok(Rebuilt::KeptOut) => failed += 1.0,
            Err(error) => {
                failed += 1.0;
                log!(
                    Warn,
                    "[AgentDBMemory] Failed to re-embed entry, skipping",
                    "entryId" => entry.borrow().base.id.as_str(),
                    "error" => thrown(&error.name, &error.message)
                );
            }
        }
    }

    log!(
        Info,
        "[AgentDBMemory] HNSW index rebuild complete",
        "succeeded" => succeeded,
        "failed" => failed,
        "totalEntries" => total,
        "newDimensions" => ctx.config().dimensions
    );
    Ok(())
}

async fn upsert_locked(
    ctx: &Rc<dyn AgentDbVectorContext>,
    store: &Rc<dyn MemoryVectorStore>,
    entry: &EntryRef,
    vector: Vec<f64>,
) -> Result<(), AppError> {
    let mutex = ctx.write_mutex();
    let (store, entry) = (store.clone(), entry.clone());
    start(async move {
        mutex
            .with_lock(move || {
                // Read when the lock is taken, not when it is asked for.
                let vector_entry = vector_entry_of(&entry.borrow(), vector);
                store.upsert(vec![vector_entry])
            })
            .await
    })
    .await
}

fn persist(ctx: &Rc<dyn AgentDbVectorContext>, entry: &EntryRef) -> Result<(), AppError> {
    persist_entry(ctx.sqlite(), entry).map_err(|e| AppError {
        name: e.name().to_owned(),
        ..AppError::new(e.message())
    })
}

async fn rebuild_one(
    ctx: &Rc<dyn AgentDbVectorContext>,
    store: &Rc<dyn MemoryVectorStore>,
    entry: &EntryRef,
) -> Result<Rebuilt, AppError> {
    // A row the provider already embedded at this size needs no new call; one a concurrent
    // write already indexed needs nothing at all.
    let ready_vector = {
        let held = entry.borrow();
        can_enter_index(
            ctx.config(),
            held.base.embedding.as_deref(),
            held.state.embedding_provenance.as_deref(),
        )
        .then(|| held.base.embedding.clone().unwrap_or_default())
    };
    if let Some(vector) = ready_vector {
        let id = entry.borrow().base.id.clone();
        if !store.has(&id) {
            // `toVectorEntry` is made before the lock is asked for.
            let vector_entry = vector_entry_of(&entry.borrow(), vector);
            let mutex = ctx.write_mutex();
            let store = store.clone();
            start(async move {
                mutex
                    .with_lock(move || store.upsert(vec![vector_entry]))
                    .await
            })
            .await?;
        }
        return Ok(Rebuilt::Indexed);
    }

    let embedded = start(embed_entry(ctx.config().clone(), entry.clone())).await?;
    {
        let mut held = entry.borrow_mut();
        held.base.embedding = Some(embedded.embedding.clone());
        held.base.read_from.remove("embeddingProvenance");
        held.state.embedding_provenance = Some(embedded.provenance.clone());
    }

    if embedded.provenance != index_provenance(ctx.config()) {
        // The histogram vector stays on the row but never enters the provider index.
        persist(ctx, entry)?;
        return Ok(Rebuilt::KeptOut);
    }

    upsert_locked(ctx, store, entry, embedded.embedding).await?;
    persist(ctx, entry)?;
    Ok(Rebuilt::Embedded)
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::remove_tree;

    // reason: a link loop and the messages of Unix errors.
    #[cfg(unix)]
    #[test]
    fn says_what_rm_sync_says_of_a_path_it_cannot_remove() {
        let dir = sb_replay::TempDir::new().unwrap();
        let path = |name: &str| format!("{}/{name}", dir.path());
        std::os::unix::fs::symlink("loop", path("loop")).unwrap();
        std::fs::write(path("file"), "").unwrap();
        std::fs::create_dir_all(path("tree/inner")).unwrap();

        for held in ["tree", "none", "none/x", "file/x", "file"] {
            assert_eq!(remove_tree(&path(held)).map_err(|e| e.message), Ok(()));
            assert!(!std::path::Path::new(&path(held)).exists());
        }
        for (name, why) in [
            ("loop/x".to_owned(), "Too many levels of symbolic links"),
            ("n".repeat(300), "File name too long"),
        ] {
            let path = path(&name);
            let error = remove_tree(&path).unwrap_err();
            assert_eq!(error.message, format!(", Unknown error: {why} '{path}'"));
        }
        let denied = std::io::Error::from_raw_os_error(13);
        assert_eq!(
            super::not_removed(&denied, "/a"),
            "EACCES, Permission denied: '/a'"
        );
    }
}
