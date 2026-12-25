//! `memory/unified/agentdb-vector.test.ts`. The cases of `generateEmbedding`, which is left out,
//! run on `embed_with_provenance`.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{MemoryEntryBase, MemoryEntryBody, MemoryImportance};
use sb_contracts::memory::unified::unified_memory_interface::{
    EmbeddingBatchFn, EmbeddingFn, MemoryTier, UNKNOWN_PROVENANCE, UnifiedMemoryConfig,
    UnifiedMemoryEntry, UnifiedState, default_memory_config,
};
use sb_contracts::rag::types::{ChunkBody, VectorEntry};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Object;
use sb_memory::memory::unified::agentdb_sqlite::*;
use sb_memory::memory::unified::agentdb_vector::*;
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{sleep, start};
use sb_sqlite::Db;

const HASH: [f64; 8] = [0.35, 0.36, 0.35, 0.36, 0.35, 0.36, 0.35, 0.36];
const FRESH: [f64; 8] = [0.1, -0.2, 0.3, -0.4, 0.5, -0.6, 0.7, -0.8];
const REAL: [f64; 8] = [0.5, -0.5, 0.25, -0.25, 0.1, -0.1, 0.7, -0.7];

fn run<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(RefCell::new(None));
    let kept = out.clone();
    sb_rt::run(async move {
        let value = future.await;
        *kept.borrow_mut() = Some(value);
    })
    .unwrap();
    out.borrow_mut().take().unwrap()
}

fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}

fn entry(id: &str, embedding: Option<&[f64]>, provenance: Option<&str>) -> UnifiedMemoryEntry {
    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: id.to_owned(),
            content: format!("content for {id}").as_str().into(),
            created_at: 1_000.0,
            last_accessed_at: Some(1_000.0),
            access_count: 0.0,
            tags: Vec::new(),
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: embedding.map(<[f64]>::to_vec),
            metadata: Object::new(),
            chat_id: Some("default".to_owned()),
            user_id: None,
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: provenance.map(str::to_owned),
            domain: None,
            tier: MemoryTier::from("ephemeral"),
            expires_at: None,
            importance_score: 0.5,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: Some(0.0),
            version: Some(1.0),
        },
        body: MemoryEntryBody::Other(Some("note".to_owned())),
    }
}

fn config(dimensions: f64) -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        dimensions,
        ..default_memory_config()
    }
}

/// A provider giving `vector`, and the texts it was asked for.
fn provider(vector: &[f64]) -> (EmbeddingFn, Rc<RefCell<Vec<JsString>>>) {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let (vector, kept) = (vector.to_vec(), asked.clone());
    let provider: EmbeddingFn = Rc::new(move |text| {
        kept.borrow_mut().push(text);
        ready(Ok(vector.clone()))
    });
    (provider, asked)
}

fn failing() -> EmbeddingFn {
    Rc::new(|_| ready(Err(AppError::new("API error"))))
}

fn with_provider(dimensions: f64, provider: EmbeddingFn, id: Option<&str>) -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        embedding_provider: Some(provider),
        embedding_provider_id: id.map(str::to_owned),
        ..config(dimensions)
    }
}

fn hash_of(dimensions: f64, text: &str) -> Vec<f64> {
    histogram_embedding(&config(dimensions), &text.into()).unwrap()
}

#[derive(Default)]
struct FakeStore {
    upserted: RefCell<Vec<String>>,
}

impl MemoryVectorStore for FakeStore {
    fn has(&self, _id: &str) -> bool {
        false
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        self.upserted
            .borrow_mut()
            .extend(entries.into_iter().map(|e| e.id));
        ready(Ok(()))
    }
    fn remove(&self, _ids: Vec<String>) -> StoreFuture<()> {
        ready(Ok(()))
    }
    fn search(&self, _query: &[f64], _top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        ready(Ok(Vec::new()))
    }
    fn can_reset_dimensions(&self) -> bool {
        false
    }
    fn reset_dimensions(&self, _dimensions: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

struct Ctx {
    sqlite: AgentDbSqliteContext,
    config: UnifiedMemoryConfig,
    store: RefCell<Option<Rc<dyn MemoryVectorStore>>>,
    mutex: Rc<HnswWriteMutex>,
    rebuilding: Cell<bool>,
}

impl AgentDbVectorContext for Ctx {
    fn sqlite(&self) -> &AgentDbSqliteContext {
        &self.sqlite
    }
    fn config(&self) -> &UnifiedMemoryConfig {
        &self.config
    }
    fn hnsw_store(&self) -> Option<Rc<dyn MemoryVectorStore>> {
        self.store.borrow().clone()
    }
    fn set_hnsw_store(&self, store: Rc<dyn MemoryVectorStore>) {
        *self.store.borrow_mut() = Some(store);
    }
    fn write_mutex(&self) -> Rc<HnswWriteMutex> {
        self.mutex.clone()
    }
    fn rebuild_in_progress(&self) -> &Cell<bool> {
        &self.rebuilding
    }
    fn tiering_timer_active(&self) -> bool {
        false
    }
    fn tiering_params(&self) -> Option<TieringParams> {
        None
    }
    fn start_auto_tiering(&self, _params: TieringParams) {}
    fn stop_auto_tiering(&self) {}
    fn create_store(
        &self,
        _path: String,
        _config: Object,
    ) -> StoreFuture<Rc<dyn MemoryVectorStore>> {
        ready(Ok(Rc::new(FakeStore::default())))
    }
}

/// A context on an in-memory database; its entries map is filled by the caller.
fn context(config: UnifiedMemoryConfig, open: bool) -> (Rc<Ctx>, Rc<FakeStore>) {
    let db = Db::spawn().unwrap();
    let sqlite = AgentDbSqliteContext::new(db, "/nonexistent-sb-memory");
    if open {
        fail_next_opens(1);
        init_sqlite(&sqlite).unwrap();
    }
    let store = Rc::new(FakeStore::default());
    let ctx = Rc::new(Ctx {
        sqlite,
        config,
        store: RefCell::new(Some(store.clone())),
        mutex: Rc::new(HnswWriteMutex::new()),
        rebuilding: Cell::new(false),
    });
    (ctx, store)
}

fn put(ctx: &Ctx, entry: UnifiedMemoryEntry) {
    let id = entry.base.id.clone();
    ctx.sqlite.entries.borrow_mut().set(&id, entry_ref(entry));
}

fn get(ctx: &Ctx, id: &str) -> UnifiedMemoryEntry {
    ctx.sqlite
        .entries
        .borrow()
        .get(id)
        .unwrap()
        .borrow()
        .clone()
}

fn persisted(ctx: &Ctx) -> Vec<String> {
    let handle = ctx.sqlite.connection().unwrap();
    ctx.sqlite
        .db
        .with(&handle, |c| {
            sb_sqlite::all(c, "SELECT id FROM memories ORDER BY id", &[])
        })
        .unwrap()
        .iter()
        .filter_map(|r| r.get("id")?.as_str().map(|s| s.to_string_lossy()))
        .collect()
}

fn re_embed(ctx: Rc<Ctx>, marker: bool) -> (ReEmbedResult, Vec<(&'static str, Object)>) {
    let set = Rc::new(RefCell::new(Vec::new()));
    let kept = set.clone();
    let has: HasMarker = Box::new(move |_| ready(Ok(marker)));
    let write: SetMarker = Box::new(move |key, meta| {
        kept.borrow_mut().push((key, meta));
        ready(Ok(()))
    });
    let result = run(async move {
        re_embed_hash_entries(ctx, has, write, ReEmbedOptions::default())
            .await
            .unwrap()
    });
    let set = set.borrow().clone();
    (result, set)
}

fn vector(id: &str, chat: Option<&str>, access_count: f64) -> VectorEntry {
    to_vector_entry(
        id,
        &"test content".into(),
        chat,
        vec![0.1, 0.2, 0.3],
        1000.0,
        access_count,
    )
}

#[test]
fn should_convert_a_memory_entry_to_vector_entry_format() {
    let out = vector("v1", Some("chat1"), 5.0);
    assert_eq!(out.id, "v1");
    assert_eq!(out.vector, [0.1, 0.2, 0.3]);
    assert_eq!(out.chunk.base.content.to_string_lossy(), "test content");
    assert_eq!(out.chunk.base.file_path, "chat1");
    assert_eq!(out.access_count, 5.0);
}

#[test]
fn should_use_memory_as_file_path_when_chat_id_is_not_provided() {
    assert_eq!(vector("v2", None, 0.0).chunk.base.file_path, "memory");
}

#[test]
fn should_set_chunk_kind_to_class_and_language_to_typescript() {
    match vector("v3", None, 0.0).chunk.body {
        ChunkBody::Code(code) => {
            assert_eq!(code.kind.as_str(), "class");
            assert_eq!(code.language, "typescript");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn should_return_true_for_all_positive_low_variance_embeddings() {
    assert!(is_hash_based_embedding(&[0.1; 8]));
}

#[test]
fn should_return_false_for_embeddings_with_negative_components() {
    assert!(!is_hash_based_embedding(&FRESH));
}

#[test]
fn should_return_false_for_all_positive_high_variance_embeddings() {
    assert!(!is_hash_based_embedding(&[
        0.01, 0.5, 0.02, 0.8, 0.01, 0.9, 0.03, 0.7
    ]));
}

#[test]
fn should_return_false_for_empty_embeddings() {
    assert!(!is_hash_based_embedding(&[]));
}

#[test]
fn should_return_false_for_null_undefined_embeddings() {
    // A missing vector is not a `&[f64]`; the reader of one answers "no provenance".
    assert_eq!(infer_provenance(None), None);
    assert_eq!(needs_re_embedding(&config(8.0), None, None), None);
}

#[test]
fn should_detect_hash_based_embeddings_from_generate_embedding() {
    let text = "this is a test sentence for hash detection";
    assert!(is_hash_based_embedding(&hash_of(64.0, text)));
}

#[test]
fn re_embeds_a_hash_based_entry_even_when_the_migration_marker_already_exists() {
    let (provide, asked) = provider(&FRESH);
    let (ctx, _) = context(with_provider(128.0, provide, None), true);
    put(&ctx, entry("hash1", Some(&HASH), None));
    let (result, _) = re_embed(ctx.clone(), true);
    assert_eq!(asked.borrow().len(), 1);
    assert_eq!(
        (result.migrated, result.total, result.hash_detected),
        (1.0, 1.0, 1.0)
    );
    assert_eq!(get(&ctx, "hash1").base.embedding.unwrap(), FRESH);
}

#[test]
fn should_return_early_if_no_embedding_provider_is_configured() {
    let (ctx, _) = context(config(128.0), true);
    assert_eq!(re_embed(ctx, false).0, ReEmbedResult::default());
}

#[test]
fn should_return_early_if_sqlite_db_is_not_available() {
    let (provide, _) = provider(&FRESH);
    let (ctx, _) = context(with_provider(128.0, provide, None), false);
    assert_eq!(re_embed(ctx, false).0, ReEmbedResult::default());
}

#[test]
fn should_skip_entries_that_already_carry_the_current_providers_provenance() {
    let (provide, asked) = provider(&[0.1, -0.2, 0.3]);
    let (ctx, _) = context(with_provider(128.0, provide, None), true);
    put(&ctx, entry("real1", Some(&FRESH), Some("provider")));
    let (result, _) = re_embed(ctx, false);
    assert_eq!((result.skipped, result.migrated), (1.0, 0.0));
    assert!(asked.borrow().is_empty());
}

#[test]
fn should_set_migration_marker_when_all_entries_are_processed_without_persist_failures() {
    let (provide, _) = provider(&FRESH);
    let (ctx, _) = context(with_provider(128.0, provide, None), true);
    put(&ctx, entry("e1", Some(&[]), None));
    let (_, set) = re_embed(ctx, false);
    assert_eq!(set.len(), 1);
    assert_eq!(set[0].0, "re_embed_complete_v1");
}

fn embed(config: &UnifiedMemoryConfig, text: &str) -> ProvenancedEmbedding {
    let (config, text) = (config.clone(), JsString::from(text));
    run(async move { embed_with_provenance(config, text).await.unwrap() })
}

fn enters(config: &UnifiedMemoryConfig, r: &ProvenancedEmbedding) -> bool {
    can_enter_index(config, Some(&r.embedding), Some(&r.provenance))
}

// The six cases of `generateEmbedding`, on the function it hands the text to.

#[test]
fn should_use_hash_based_fallback_when_no_provider_is_configured() {
    let embedding = embed(&config(8.0), "hello world").embedding;
    assert_eq!(embedding.len(), 8);
    let magnitude = embedding.iter().fold(0.0, |a, b| a + b * b).sqrt();
    assert!((magnitude - 1.0).abs() < 0.005);
}

#[test]
fn should_use_embedding_provider_when_available() {
    let (provide, asked) = provider(&[0.1, 0.2, 0.3, 0.4]);
    let embedding = embed(&with_provider(4.0, provide, None), "hello").embedding;
    assert_eq!(*asked.borrow(), ["hello"]);
    assert_eq!(embedding, [0.1, 0.2, 0.3, 0.4]);
}

#[test]
fn should_fall_back_to_hash_when_provider_fails() {
    let embedding = embed(&with_provider(4.0, failing(), None), "hello").embedding;
    assert_eq!(embedding, hash_of(4.0, "hello"));
    assert!(embedding.len() == 4 && embedding.iter().all(|v| v.is_finite()));
}

#[test]
fn should_produce_all_positive_components_from_hash_fallback() {
    let embedding = embed(&config(16.0), "test string with some length").embedding;
    assert!(embedding.iter().all(|v| *v >= 0.0));
}

#[test]
fn should_produce_different_embeddings_for_different_texts() {
    let c = config(16.0);
    assert_ne!(embed(&c, "hello").embedding, embed(&c, "world").embedding);
}

#[test]
fn should_handle_empty_text() {
    assert_eq!(embed(&config(4.0), "").embedding, [0.0; 4]);
}

#[test]
fn stamps_provider_vectors_with_the_provider_id() {
    let (provide, _) = provider(&[0.1, -0.2, 0.3, 0.4]);
    let c = with_provider(4.0, provide, Some("text-embedding-3-small"));
    let r = embed(&c, "hello");
    assert_eq!(r.provenance, "text-embedding-3-small");
    assert_eq!(index_provenance(&c), "text-embedding-3-small");
    assert!(enters(&c, &r));
}

#[test]
fn defaults_to_provider_when_the_provider_has_no_id() {
    let (provide, _) = provider(&[0.1, -0.2, 0.3, 0.4]);
    assert_eq!(
        embed(&with_provider(4.0, provide, None), "x").provenance,
        "provider"
    );
}

#[test]
fn a_provider_failure_yields_a_histogram_vector_that_cannot_enter_the_provider_index() {
    let c = with_provider(4.0, failing(), None);
    let r = embed(&c, "hello");
    assert_eq!((r.provenance.as_str(), r.embedding.len()), ("histogram", 4));
    assert!(!enters(&c, &r));
}

#[test]
fn with_no_provider_the_index_is_a_histogram_index_and_histogram_vectors_enter_it() {
    let c = config(4.0);
    let r = embed(&c, "hello");
    assert_eq!(r.provenance, "histogram");
    assert_eq!(index_provenance(&c), "histogram");
    assert!(enters(&c, &r));
    assert!(!can_enter_index(
        &c,
        Some(&[0.1, -0.2, 0.3, 0.4]),
        Some("provider")
    ));
}

#[test]
fn infers_histogram_for_hash_shaped_legacy_rows_and_unknown_otherwise_never_the_current_provider_round_6_18()
 {
    let hash = hash_of(8.0, "legacy hash row");
    assert_eq!(infer_provenance(Some(&hash)).as_deref(), Some("histogram"));
    assert_eq!(
        infer_provenance(Some(&REAL)).as_deref(),
        Some(UNKNOWN_PROVENANCE)
    );
    assert_eq!(infer_provenance(None), None);
}

#[test]
fn an_unknown_vector_cannot_enter_the_provider_index() {
    let (provide, _) = provider(&REAL);
    let c = with_provider(8.0, provide, Some("m"));
    assert!(!can_enter_index(&c, Some(&REAL), Some(UNKNOWN_PROVENANCE)));
    assert!(can_enter_index(&c, Some(&REAL), Some("m")));
}

#[test]
fn needs_re_embedding_names_histogram_unknown_and_foreign_provider_vectors_a_current_provider_vector_needs_nothing()
 {
    let id = "openai:text-embedding-3-small:8d";
    let (provide, _) = provider(&REAL);
    let c = with_provider(8.0, provide, Some(id));
    let needs = |v: Option<&[f64]>, p: Option<&str>| needs_re_embedding(&c, v, p);
    assert_eq!(needs(Some(&HASH), None), Some(ReEmbedReason::Histogram));
    assert_eq!(needs(Some(&REAL), None), Some(ReEmbedReason::Unknown));
    assert_eq!(
        needs(Some(&REAL), Some(UNKNOWN_PROVENANCE)),
        Some(ReEmbedReason::Unknown)
    );
    assert_eq!(
        needs(Some(&REAL), Some("ollama:nomic-embed-text:8d")),
        Some(ReEmbedReason::Foreign)
    );
    assert_eq!(needs(Some(&REAL), Some(id)), None);
    assert_eq!(needs(None, None), None);
}

#[test]
fn re_embed_hash_entries_re_embeds_unknown_and_foreign_vectors_with_the_current_provider_and_stamps_its_id()
 {
    let (provide, asked) = provider(&FRESH);
    let (ctx, _) = context(with_provider(8.0, provide, Some("m:8d")), true);
    for (id, provenance) in [
        ("legacy", None),
        ("unknown", Some(UNKNOWN_PROVENANCE)),
        ("foreign", Some("other-model:8d")),
        ("current", Some("m:8d")),
    ] {
        put(&ctx, entry(id, Some(&REAL), provenance));
    }
    let (result, _) = re_embed(ctx.clone(), false);
    assert_eq!(asked.borrow().len(), 3);
    assert_eq!(
        result,
        ReEmbedResult {
            migrated: 3.0,
            total: 4.0,
            skipped: 1.0,
            hash_detected: 0.0,
            unknown_detected: 2.0,
            foreign_detected: 1.0,
            stopped: false,
        }
    );
    for id in ["legacy", "unknown", "foreign"] {
        let e = get(&ctx, id);
        assert_eq!(e.state.embedding_provenance.as_deref(), Some("m:8d"));
        assert_eq!(e.base.embedding.unwrap(), FRESH);
    }
    assert_eq!(get(&ctx, "current").base.embedding.unwrap(), REAL);
}

fn three_hashes(ctx: &Ctx) {
    for id in ["doomed", "kept", "late"] {
        put(ctx, entry(id, Some(&HASH), None));
    }
}

#[test]
fn a_row_deleted_while_its_embedding_was_in_flight_is_neither_persisted_nor_indexed() {
    let shared: Rc<RefCell<Option<SharedEntries>>> = Rc::default();
    let held = shared.clone();
    let provide: EmbeddingFn = Rc::new(move |text| {
        if text.to_string_lossy() == "content for doomed"
            && let Some(entries) = held.borrow().as_ref()
        {
            entries.borrow_mut().delete("doomed");
        }
        ready(Ok(FRESH.to_vec()))
    });
    let (ctx, store) = context(with_provider(8.0, provide, None), true);
    three_hashes(&ctx);
    *shared.borrow_mut() = Some(ctx.sqlite.entries.clone());
    let (result, _) = re_embed(ctx.clone(), false);
    assert!(!ctx.sqlite.entries.borrow().has("doomed"));
    assert_eq!(persisted(&ctx), ["kept", "late"]);
    assert_eq!(*store.upserted.borrow(), ["kept", "late"]);
    assert_eq!((result.migrated, result.hash_detected), (2.0, 3.0));
}

#[test]
fn a_delete_that_takes_the_write_mutex_before_the_hnsw_upsert_wins_the_row_is_not_indexed() {
    type Held = Rc<RefCell<Option<(SharedEntries, Rc<HnswWriteMutex>)>>>;
    let shared: Held = Rc::default();
    let held = shared.clone();
    let provide: EmbeddingFn = Rc::new(move |text| {
        if text.to_string_lossy() == "content for late"
            && let Some((entries, mutex)) = held.borrow().clone()
        {
            // A delete holding the mutex while the pass comes to its upsert.
            start(async move {
                mutex
                    .with_lock(|| async move {
                        sleep(5.0).await;
                        entries.borrow_mut().delete("late");
                    })
                    .await;
            });
        }
        ready(Ok(FRESH.to_vec()))
    });
    let (ctx, store) = context(with_provider(8.0, provide, None), true);
    three_hashes(&ctx);
    ctx.sqlite.entries.borrow_mut().delete("doomed");
    *shared.borrow_mut() = Some((ctx.sqlite.entries.clone(), ctx.mutex.clone()));
    re_embed(ctx.clone(), false);
    assert_eq!(*store.upserted.borrow(), ["kept"]);
}

#[test]
fn is_still_live_same_object_version_and_content_a_replaced_or_rewritten_row_is_not_live() {
    let held = entry_ref({
        let mut e = entry("e", Some(&HASH), None);
        e.state.version = Some(3.0);
        e
    });
    let mut entries = EntryMap::new();
    entries.set("e", held.clone());
    let row = InFlightRow {
        entry: held.clone(),
        version: row_version(&held),
        content: held.borrow().base.content.clone(),
    };
    assert!(is_still_live(&entries, &row));
    held.borrow_mut().state.version = Some(4.0);
    assert!(!is_still_live(&entries, &row));
    held.borrow_mut().state.version = Some(3.0);
    let replacement = held.borrow().clone();
    entries.set("e", entry_ref(replacement));
    assert!(!is_still_live(&entries, &row));
    entries.delete("e");
    assert!(!is_still_live(&entries, &row));
}

fn hashed_rows(ctx: &Ctx, count: usize) {
    for i in 0..count {
        put(ctx, entry(&format!("h{i}"), Some(&HASH), None));
    }
}

/// A batch provider giving `FRESH` for all but the first `short` texts, and the batch sizes.
fn batching(short: usize) -> (EmbeddingBatchFn, Rc<RefCell<Vec<usize>>>) {
    let sizes = Rc::new(RefCell::new(Vec::new()));
    let kept = sizes.clone();
    let batch: EmbeddingBatchFn = Rc::new(move |texts| {
        kept.borrow_mut().push(texts.len());
        ready(Ok(vec![FRESH.to_vec(); texts.len() - short]))
    });
    (batch, sizes)
}

#[test]
fn sends_chunks_of_re_embed_batch_size_and_never_calls_the_single_text_provider() {
    let (single, asked) = provider(&FRESH);
    let (batch, sizes) = batching(0);
    let c = UnifiedMemoryConfig {
        embedding_provider_batch: Some(batch),
        ..with_provider(8.0, single, None)
    };
    let (ctx, _) = context(c, true);
    hashed_rows(&ctx, 130);
    let (result, _) = re_embed(ctx.clone(), false);
    assert_eq!(RE_EMBED_BATCH_SIZE, 64);
    assert_eq!(*sizes.borrow(), [64, 64, 2]);
    assert!(asked.borrow().is_empty());
    assert_eq!(result.migrated, 130.0);
    for e in ctx.sqlite.entries.borrow().values() {
        assert_eq!(e.borrow().base.embedding.as_deref(), Some(&FRESH[..]));
    }
}

#[test]
fn a_failing_or_short_batch_falls_back_to_one_call_per_row_for_that_chunk() {
    let (single, asked) = provider(&FRESH);
    let (batch, sizes) = batching(1);
    let c = UnifiedMemoryConfig {
        embedding_provider_batch: Some(batch),
        ..with_provider(8.0, single, None)
    };
    let (ctx, _) = context(c, true);
    hashed_rows(&ctx, 3);
    let (result, _) = re_embed(ctx, false);
    assert_eq!(sizes.borrow().len(), 1);
    assert_eq!(asked.borrow().len(), 3);
    assert_eq!(result.migrated, 3.0);
}

/// `await createHNSWVectorStore(...)` and `await loadEntriesWithoutHnsw(ctx)` take a microtask
/// each, and the caller of the rebuild one more.
#[test]
fn a_rebuild_without_a_store_to_reset_waits_for_the_new_store_and_the_load() {
    let (ctx, _) = context(config(4.0), true);
    let microtasks = run(async move {
        let done = Rc::new(Cell::new(false));
        let settled = done.clone();
        let rebuilt = start(rebuild_hnsw_index(ctx));
        drop(start(async move {
            rebuilt.await.unwrap();
            settled.set(true);
        }));
        let mut n = 0;
        while !done.get() {
            sb_rt::yield_now().await;
            n += 1;
        }
        n
    });
    assert_eq!(microtasks, 3);
}

// Beyond the original's cases: the replayed worlds never pause, their recording's clock stands.
#[test]
fn a_pause_stands_between_two_batches_and_not_before_the_first() {
    let (embed, _) = provider(&REAL);
    let (ctx, _) = context(with_provider(8.0, embed, Some("model-a")), true);
    hashed_rows(&ctx, 3);
    let elapsed = run(async move {
        sb_rt::use_virtual_time();
        let from = sb_rt::date_now();
        let has: HasMarker = Box::new(|_| ready(Ok(false)));
        let set: SetMarker = Box::new(|_, _| ready(Ok(())));
        let options = ReEmbedOptions {
            batch_size: Some(1.0),
            pause_ms: Some(40.0),
            ..ReEmbedOptions::default()
        };
        re_embed_hash_entries(ctx, has, set, options).await.unwrap();
        sb_rt::date_now() - from
    });
    assert_eq!(elapsed, 80.0);
}
