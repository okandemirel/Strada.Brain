//! What the `AgentDBMemory` test binaries share.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    MemoryEntryBody, MemoryImportance, MemoryScope, NewMemoryEntry,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    EmbeddingFn, MaxEntriesPerTier, MemoryTier, NewUnifiedEntry, QuantizationType,
    UnifiedMemoryConfig, UnifiedMemoryQuery, UnifiedState, default_memory_config,
};
use sb_contracts::rag::types::VectorEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::unified::agentdb_memory::{AgentDbMemory, OpenStore};
use sb_memory::memory::unified::agentdb_retrieval::Hit;
use sb_memory::memory::unified::agentdb_sqlite::EntryRef;
use sb_memory::memory::unified::agentdb_vector::{
    MemoryVectorStore, ReEmbedOptions, ReEmbedResult, SearchHit, StoreFuture,
    open_agent_db_hnsw_store,
};
use sb_memory::memory::unified::memory_store::AgentStore;
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswStats;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_sqlite::Db;

pub const WORKING: MemoryTier = MemoryTier::Working;
pub const EPHEMERAL: MemoryTier = MemoryTier::Ephemeral;
pub const PERSISTENT: MemoryTier = MemoryTier::Persistent;

pub fn run<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

/// A directory of this test's own, removed when it goes.
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sb-mem-agentdb-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn path(&self) -> String {
        self.0.to_str().unwrap().to_owned()
    }

    pub fn join(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The config the original's tests build.
pub fn config(
    db_path: &str,
    dimensions: f64,
    [working, ephemeral, persistent]: [f64; 3],
    auto_tiering: bool,
    ttl: f64,
) -> UnifiedMemoryConfig {
    let mut config = default_memory_config();
    config.db_path = db_path.to_owned();
    config.dimensions = dimensions;
    config.max_entries_per_tier = MaxEntriesPerTier {
        working,
        ephemeral,
        persistent,
    };
    config.hnsw_params.ef_construction = 50.0;
    config.hnsw_params.m = 8.0;
    config.hnsw_params.ef_search = 32.0;
    config.quantization_type = QuantizationType::None;
    config.cache_size = 100.0;
    config.enable_auto_tiering = auto_tiering;
    config.ephemeral_ttl_ms = ttl;
    config
}

/// The config of the `describe("AgentDBMemory")` blocks.
pub fn standard(db_path: &str) -> UnifiedMemoryConfig {
    config(db_path, 128.0, [10.0, 50.0, 100.0], true, 1000.0)
}

pub fn provider(
    embed: impl Fn(JsString) -> Result<Vec<f64>, AppError> + 'static,
) -> Option<EmbeddingFn> {
    Some(Rc::new(move |text| {
        Box::pin(std::future::ready(embed(text))) as LocalFuture<'static, _>
    }))
}

/// `new Array(size).fill(0).map((_, i) => (i % 2 === 0 ? x : -x))`.
pub fn alternating(size: usize, x: f64) -> Vec<f64> {
    (0..size).map(|i| if i % 2 == 0 { x } else { -x }).collect()
}

/// A memory and the database thread it runs its SQL on.
#[derive(Clone)]
pub struct Mem {
    pub memory: AgentDbMemory,
    pub db: Db,
}

impl std::ops::Deref for Mem {
    type Target = AgentDbMemory;
    fn deref(&self) -> &AgentDbMemory {
        &self.memory
    }
}

impl Mem {
    pub fn new(config: UnifiedMemoryConfig) -> Mem {
        let db = Db::spawn().unwrap();
        Mem {
            memory: AgentDbMemory::new(config, db.clone()),
            db,
        }
    }

    pub async fn open(config: UnifiedMemoryConfig) -> Mem {
        let mem = Mem::new(config);
        mem.initialize().await.unwrap();
        mem
    }

    pub async fn close(&self) {
        self.shutdown().await.unwrap();
    }

    /// `storeNote(content, tags, tier)`; `score` is what `calculateImportanceScore` gave.
    pub async fn note(
        &self,
        content: &str,
        tags: &[&str],
        tier: MemoryTier,
        score: f64,
    ) -> EntryRef {
        self.store_entry(note_entry(content, tags, tier, score))
            .await
            .unwrap()
    }

    /// `storeConversation(chatId, summary, tags)`, Ephemeral unless said.
    pub async fn conversation(
        &self,
        chat_id: &str,
        summary: &str,
        tags: &[&str],
        tier: MemoryTier,
        score: f64,
    ) -> EntryRef {
        self.store_entry(conversation_entry(chat_id, summary, tags, tier, score))
            .await
            .unwrap()
    }

    pub fn held(&self, id: &str) -> Option<EntryRef> {
        self.get_consolidation_internals().entries.borrow().get(id)
    }

    pub fn held_count(&self) -> usize {
        self.get_consolidation_internals().entries.borrow().len()
    }

    pub fn all(&self) -> Vec<EntryRef> {
        self.get_consolidation_internals().entries.borrow().values()
    }

    pub fn indexed(&self) -> f64 {
        self.hnsw_store().unwrap().count().unwrap().unwrap()
    }

    pub fn exec(&self, sql: &'static str) {
        let handle = self.get_consolidation_internals().sqlite_db.unwrap();
        self.db
            .with(&handle, move |c| sb_sqlite::exec(c, sql))
            .unwrap();
    }

    pub fn rows(&self, sql: &'static str, params: Vec<Value>) -> Vec<Object> {
        let handle = self.get_consolidation_internals().sqlite_db.unwrap();
        self.db
            .with(&handle, move |c| sb_sqlite::all(c, sql, &params))
            .unwrap()
    }

    pub async fn semantic(&self, query: &str, options: UnifiedMemoryQuery) -> Vec<Hit> {
        self.retrieve_semantic(&query.into(), options)
            .await
            .unwrap()
    }

    pub async fn re_embed(&self) -> ReEmbedResult {
        self.re_embed_hash_entries(ReEmbedOptions::default())
            .await
            .unwrap()
    }
}

fn new_entry(
    kind: &str,
    content: &str,
    tags: &[&str],
    tier: MemoryTier,
    score: f64,
) -> NewUnifiedEntry {
    NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: content.into(),
            last_accessed_at: None,
            tags: tags.iter().map(|t| JsString::from(*t)).collect(),
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: None,
            user_id: None,
            project_id: None,
            shared: None,
            body: MemoryEntryBody::Other(Some(kind.to_owned())),
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier,
            expires_at: None,
            importance_score: score,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        created_at: None,
    }
}

/// What `storeNote` builds.
pub fn note_entry(content: &str, tags: &[&str], tier: MemoryTier, score: f64) -> NewUnifiedEntry {
    let mut all = tags.to_vec();
    all.push("note");
    new_entry("note", content, &all, tier, score)
}

/// What `storeConversation` builds without its options.
pub fn conversation_entry(
    chat_id: &str,
    summary: &str,
    tags: &[&str],
    tier: MemoryTier,
    score: f64,
) -> NewUnifiedEntry {
    let mut all = tags.to_vec();
    all.push("conversation");
    let mut entry = new_entry("conversation", summary, &all, tier, score);
    entry.entry.chat_id = Some(chat_id.to_owned());
    entry
}

pub fn limit(limit: f64) -> UnifiedMemoryQuery {
    let mut query = UnifiedMemoryQuery::default();
    query.base.limit = Some(limit);
    query
}

pub fn chat_scope(chat_id: &str) -> Option<MemoryScope> {
    Some(MemoryScope {
        user_id: None,
        chat_id: Some(chat_id.to_owned()),
        project_id: None,
    })
}

pub fn id_of(entry: &EntryRef) -> String {
    entry.borrow().base.id.clone()
}

pub fn ids(hits: &[Hit]) -> Vec<String> {
    hits.iter().map(|h| id_of(&h.entry)).collect()
}

pub fn contents(hits: &[Hit]) -> Vec<String> {
    hits.iter()
        .map(|h| h.entry.borrow().base.content.to_string_lossy())
        .collect()
}

/// The real vector store, recording what it is asked to search.
pub struct Spy {
    inner: Rc<dyn AgentStore>,
    searched: Rc<RefCell<Vec<Vec<f64>>>>,
    failures: Rc<Cell<usize>>,
}

impl MemoryVectorStore for Spy {
    fn has(&self, id: &str) -> bool {
        self.inner.has(id)
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.inner.upsert(entries)
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.inner.remove(ids)
    }
    fn search(&self, query: &[f64], top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        self.searched.borrow_mut().push(query.to_vec());
        let found = self.inner.search(query, top_k);
        let failures = self.failures.clone();
        Box::pin(async move {
            let found = found.await;
            if found.is_err() {
                failures.set(failures.get() + 1);
            }
            found
        })
    }
    fn can_reset_dimensions(&self) -> bool {
        self.inner.can_reset_dimensions()
    }
    fn reset_dimensions(&self, dimensions: f64) -> Result<(), AppError> {
        self.inner.reset_dimensions(dimensions)
    }
    fn set_write_serializer(&self, mutex: Rc<HnswWriteMutex>) {
        self.inner.set_write_serializer(mutex);
    }
}

impl AgentStore for Spy {
    fn replace_all(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.inner.replace_all(entries)
    }
    fn shutdown(&self) -> StoreFuture<()> {
        self.inner.shutdown()
    }
    fn count(&self) -> Option<Result<f64, AppError>> {
        self.inner.count()
    }
    fn dimensions(&self) -> Option<f64> {
        self.inner.dimensions()
    }
    fn hnsw_stats(&self) -> Result<Option<HnswStats>, AppError> {
        self.inner.hnsw_stats()
    }
}

/// What a [`Spy`] saw.
#[derive(Clone, Default)]
pub struct Searches {
    /// The queries searched with.
    pub queries: Rc<RefCell<Vec<Vec<f64>>>>,
    /// The searches the store failed.
    pub failures: Rc<Cell<usize>>,
}

/// Makes `memory` open its index behind a [`Spy`]; to be called before `initialize`.
pub fn spy_on_search(memory: &AgentDbMemory) -> Searches {
    let searches = Searches::default();
    let kept = searches.clone();
    let open: OpenStore = Rc::new(move |path, config| {
        let kept = kept.clone();
        Box::pin(async move {
            let inner = open_agent_db_hnsw_store(path, config).await?;
            Ok(Rc::new(Spy {
                inner: Rc::new(inner),
                searched: kept.queries,
                failures: kept.failures,
            }) as Rc<dyn AgentStore>)
        })
    });
    memory.set_store_opener(open);
    searches
}
