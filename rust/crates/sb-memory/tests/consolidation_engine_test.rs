//! `memory/unified/consolidation-engine.test.ts`, on a real database where the original fakes
//! one.

#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{
    MemoryEntryBase, MemoryEntryBody, MemoryImportance, MemoryScope,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    EmbeddingFn, MemoryTier, UnifiedMemoryEntry, UnifiedState,
};
use sb_contracts::rag::types::VectorEntry;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_log::Level;
use sb_memory::memory::retrieval_filters::{
    FilterableEntry, RetrievalFilters, matches_retrieval_filters,
};
use sb_memory::memory::text_index::{TextIndex, extract_terms};
use sb_memory::memory::unified::agentdb_sqlite::*;
use sb_memory::memory::unified::agentdb_vector::{MemoryVectorStore, SearchHit, StoreFuture};
use sb_memory::memory::unified::consolidation_engine::*;
use sb_memory::memory::unified::consolidation_types::{
    ConsolidationConfig, CycleStatus, MemoryCluster,
};
use sb_rt::memory::unified::hnsw_write_mutex::HnswWriteMutex;
use sb_rt::{AbortController, AbortReason, sleep, start};
use sb_sqlite::{Db, Handle};

const VECTOR: [f64; 4] = [0.1, 0.2, 0.3, 0.4];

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

fn config() -> ConsolidationConfig {
    ConsolidationConfig {
        enabled: true,
        idle_minutes: 5.0,
        threshold: 0.7,
        batch_size: 10.0,
        min_cluster_size: 2.0,
        max_depth: 3.0,
        model_tier: "fast".to_owned(),
        min_age_ms: 0.0,
    }
}

fn mem(id: &str, content: &str) -> UnifiedMemoryEntry {
    let now = sb_rt::date_now();
    UnifiedMemoryEntry {
        base: MemoryEntryBase {
            id: id.to_owned(),
            content: content.into(),
            created_at: now - 100_000.0,
            last_accessed_at: Some(now),
            access_count: 0.0,
            tags: Vec::new(),
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: Some(VECTOR.to_vec()),
            metadata: Object::new(),
            chat_id: Some("default".to_owned()),
            user_id: None,
            project_id: None,
            shared: None,
            unified: None,
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: Some("test-embedder".to_owned()),
            domain: None,
            tier: MemoryTier::Ephemeral,
            expires_at: None,
            importance_score: 0.5,
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: Some(1.0),
        },
        body: MemoryEntryBody::Other(Some("note".to_owned())),
    }
}

type Script = Box<dyn FnMut(&[f64]) -> Vec<(&'static str, f64)>>;

/// A vector store answering searches from a script and recording what it is told.
#[derive(Default)]
struct Store {
    script: RefCell<Option<Script>>,
    /// `remove:a,b` and `upsert:c`, as they happen.
    order: RefCell<Vec<String>>,
    removed: RefCell<Vec<Vec<String>>>,
    upserted: RefCell<Vec<Vec<VectorEntry>>>,
    fail_remove: Cell<bool>,
    delay_ms: Cell<f64>,
}

impl Store {
    fn after(&self) -> StoreFuture<()> {
        let delay = self.delay_ms.get();
        let task = start(async move {
            if delay > 0.0 {
                sleep(delay).await;
            }
        });
        Box::pin(async move {
            task.await;
            Ok(())
        })
    }
}

struct Shared(Rc<Store>);

impl MemoryVectorStore for Shared {
    fn has(&self, _id: &str) -> bool {
        false
    }
    fn upsert(&self, entries: Vec<VectorEntry>) -> StoreFuture<()> {
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        self.0
            .order
            .borrow_mut()
            .push(format!("upsert:{}", ids.join(",")));
        self.0.upserted.borrow_mut().push(entries);
        self.0.after()
    }
    fn remove(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.0
            .order
            .borrow_mut()
            .push(format!("remove:{}", ids.join(",")));
        self.0.removed.borrow_mut().push(ids);
        if self.0.fail_remove.get() {
            return ready(Err(AppError::new("HNSW crash")));
        }
        self.0.after()
    }
    fn search(&self, query: &[f64], _top_k: f64) -> StoreFuture<Vec<SearchHit>> {
        let hits = self
            .0
            .script
            .borrow_mut()
            .as_mut()
            .map_or_else(Vec::new, |s| {
                s(query)
                    .into_iter()
                    .map(|(id, score)| SearchHit {
                        id: id.to_owned(),
                        score,
                    })
                    .collect()
            });
        ready(Ok(hits))
    }
    fn can_reset_dimensions(&self) -> bool {
        false
    }
    fn reset_dimensions(&self, _dimensions: f64) -> Result<(), AppError> {
        Ok(())
    }
    fn set_write_serializer(&self, _mutex: Rc<HnswWriteMutex>) {}
}

#[derive(Default)]
struct Sink {
    logs: RefCell<Vec<(Level, String, Object)>>,
    events: RefCell<Vec<(String, Object)>>,
}

impl ConsolidationLogger for Sink {
    fn log(&self, level: Level, message: &str, meta: Object) {
        self.logs
            .borrow_mut()
            .push((level, message.to_owned(), meta));
    }
}

impl ConsolidationEmitter for Sink {
    fn emit(&self, event: &str, payload: Object) {
        self.events.borrow_mut().push((event.to_owned(), payload));
    }
}

struct Rig {
    sqlite: AgentDbSqliteContext,
    handle: Handle,
    store: Rc<Store>,
    sink: Rc<Sink>,
    index: Rc<RefCell<TextIndex>>,
    with_index: bool,
    mutex: Option<Rc<HnswWriteMutex>>,
    config: ConsolidationConfig,
    exempt: Vec<String>,
    summarize: SummarizeFn,
    /// How often the model was asked.
    asked: Rc<Cell<usize>>,
    embed: EmbeddingFn,
}

impl Rig {
    fn new() -> Rig {
        let sqlite = AgentDbSqliteContext::new(Db::spawn().unwrap(), "/nonexistent-sb-memory");
        fail_next_opens(1);
        init_sqlite(&sqlite).unwrap();
        let handle = sqlite.connection().unwrap();
        let asked = Rc::new(Cell::new(0));
        let count = asked.clone();
        Rig {
            sqlite,
            handle,
            store: Rc::default(),
            sink: Rc::default(),
            index: Rc::default(),
            with_index: true,
            mutex: None,
            config: config(),
            exempt: Vec::new(),
            summarize: Rc::new(move |_| {
                count.set(count.get() + 1);
                ready(Ok(SummarizeResult {
                    summary: "Consolidated summary".into(),
                    cost: 0.001,
                    model: "test-model".to_owned(),
                }))
            }),
            asked,
            embed: Rc::new(|_| ready(Ok(VECTOR.to_vec()))),
        }
    }

    /// Puts the entry in the map and its row in the table.
    fn put(&self, entry: UnifiedMemoryEntry) -> EntryRef {
        let id = entry.base.id.clone();
        let held = entry_ref(entry);
        persist_entry(&self.sqlite, &held).unwrap();
        self.sqlite.entries.borrow_mut().set(&id, held.clone());
        held
    }

    fn script(&self, script: impl FnMut(&[f64]) -> Vec<(&'static str, f64)> + 'static) {
        *self.store.script.borrow_mut() = Some(Box::new(script));
    }

    fn hits(&self, hits: &[(&'static str, f64)]) {
        let hits = hits.to_vec();
        self.script(move |_| hits.clone());
    }

    fn engine(&self) -> Rc<MemoryConsolidationEngine> {
        MemoryConsolidationEngine::new(ConsolidationEngineOptions {
            db: self.sqlite.db.clone(),
            sqlite_db: self.handle.clone(),
            entries: self.sqlite.entries.clone(),
            hnsw_store: Rc::new(Shared(self.store.clone())),
            hnsw_write_mutex: self.mutex.clone(),
            text_index: self
                .with_index
                .then(|| self.index.clone() as Rc<dyn TextIndexContract>),
            config: self.config.clone(),
            generate_embedding: self.embed.clone(),
            summarize_with_llm: self.summarize.clone(),
            event_emitter: self.sink.clone(),
            logger: self.sink.clone(),
            exempt_domains: self.exempt.clone(),
        })
        .unwrap()
    }

    fn rows(&self, sql: &'static str) -> Vec<Object> {
        self.sqlite
            .db
            .with(&self.handle, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap()
    }

    fn exec(&self, sql: String) {
        self.sqlite
            .db
            .with(&self.handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
    }

    fn ids(&self) -> Vec<String> {
        self.sqlite
            .entries
            .borrow()
            .values()
            .iter()
            .map(|e| e.borrow().base.id.clone())
            .collect()
    }

    /// The first entry of the map.
    fn first(&self) -> UnifiedMemoryEntry {
        self.sqlite.entries.borrow().values()[0].borrow().clone()
    }

    fn logged(&self, level: Level, message: &str) -> Option<Object> {
        self.sink
            .logs
            .borrow()
            .iter()
            .find(|(l, m, _)| *l == level && m.contains(message))
            .map(|(_, _, meta)| meta.clone())
    }

    fn statuses(&self) -> Vec<String> {
        self.rows("SELECT status FROM consolidation_log ORDER BY rowid")
            .iter()
            .filter_map(|r| r.get("status")?.as_str().map(|s| s.to_string_lossy()))
            .collect()
    }
}

fn cluster(ids: &[&str]) -> MemoryCluster {
    MemoryCluster {
        seed_id: ids[0].to_owned(),
        member_ids: ids.iter().map(|i| (*i).to_owned()).collect(),
        avg_similarity: 0.9,
        tier: MemoryTier::Ephemeral,
    }
}

fn process(
    engine: &Rc<MemoryConsolidationEngine>,
    ids: &[&str],
) -> Result<ClusterOutcome, ConsolidationError> {
    let (engine, cluster) = (engine.clone(), cluster(ids));
    run(async move { engine.process_cluster(cluster).await })
}

fn find(engine: &Rc<MemoryConsolidationEngine>, tier: MemoryTier) -> Vec<MemoryCluster> {
    let engine = engine.clone();
    run(async move { engine.find_clusters(tier).await.unwrap() })
}

fn undo(engine: &Rc<MemoryConsolidationEngine>, log: &str) -> Result<(), ConsolidationError> {
    let (engine, log) = (engine.clone(), log.to_owned());
    run(async move { engine.undo(log).await })
}

fn holds(clusters: &[MemoryCluster], id: &str) -> bool {
    clusters
        .iter()
        .any(|c| c.member_ids.iter().any(|m| m == id))
}

fn tiered(id: &str, content: &str, tier: MemoryTier) -> UnifiedMemoryEntry {
    let mut e = mem(id, content);
    e.state.tier = tier;
    e
}

fn vectored(id: &str, content: &str, vector: [f64; 4]) -> UnifiedMemoryEntry {
    let mut e = mem(id, content);
    e.base.embedding = Some(vector.to_vec());
    e
}

fn owned(
    id: &str,
    content: &str,
    chat: &str,
    user: Option<&str>,
    project: Option<&str>,
) -> UnifiedMemoryEntry {
    let mut e = mem(id, content);
    e.base.chat_id = Some(chat.to_owned());
    e.base.user_id = user.map(str::to_owned);
    e.base.project_id = project.map(str::to_owned);
    e
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

#[test]
fn should_construct_without_errors() {
    Rig::new().engine();
}

#[test]
fn should_mark_orphan_pending_log_rows_as_failed_on_startup() {
    let rig = Rig::new();
    rig.engine();
    let now = sb_rt::date_now();
    for (id, at) in [
        ("stale-pending", now - 3_601_000.0),
        ("fresh-pending", now - 1000.0),
    ] {
        rig.exec(format!(
            "INSERT INTO consolidation_log (id, summary_entry_id, source_entry_ids, similarity_score, model_used, timestamp, status) VALUES ('{id}', 's', '[]', 0, 'm', {at}, 'pending')"
        ));
    }
    rig.engine();
    assert_eq!(rig.statuses(), ["failed", "pending"]);
    let meta = rig
        .logged(
            Level::Warn,
            "[Consolidation] Marked stale pending log rows as failed",
        )
        .unwrap();
    assert_eq!(meta.get("count"), Some(&Value::Number(1.0)));
}

#[test]
fn should_always_exempt_the_instinct_domain() {
    let rig = Rig::new();
    let mut instinct = mem("instinct1", "instinct data");
    instinct.state.domain = Some("instinct".to_owned());
    rig.put(instinct);
    rig.put(mem("normal1", "normal data"));
    rig.put(mem("normal2", "normal data too"));
    rig.hits(&[("instinct1", 0.99), ("normal2", 0.85)]);
    let clusters = find(&rig.engine(), MemoryTier::Ephemeral);
    assert!(!clusters.is_empty() && !holds(&clusters, "instinct1"));
}

#[test]
fn should_merge_provided_exempt_domains_with_instinct() {
    let mut rig = Rig::new();
    rig.exempt = vec!["system-core".to_owned()];
    let mut custom = mem("custom1", "custom exempt");
    custom.state.domain = Some("system-core".to_owned());
    rig.put(custom);
    rig.hits(&[("custom1", 0.9)]);
    assert!(!holds(
        &find(&rig.engine(), MemoryTier::Ephemeral),
        "custom1"
    ));
}

#[test]
fn should_return_empty_array_when_no_eligible_entries_exist() {
    assert!(find(&Rig::new().engine(), MemoryTier::Ephemeral).is_empty());
}

#[test]
fn should_not_cluster_entries_from_different_tiers() {
    let rig = Rig::new();
    rig.put(tiered("w1", "working", MemoryTier::Working));
    rig.put(mem("e1", "ephemeral"));
    rig.hits(&[("w1", 0.95)]);
    assert!(!holds(&find(&rig.engine(), MemoryTier::Ephemeral), "w1"));
}

#[test]
fn should_skip_entries_without_embeddings() {
    let rig = Rig::new();
    let mut e = mem("noEmbed", "no embedding");
    e.base.embedding = Some(Vec::new());
    rig.put(e);
    assert!(find(&rig.engine(), MemoryTier::Ephemeral).is_empty());
}

#[test]
fn should_respect_min_age_ms_skip_too_new_entries() {
    let mut rig = Rig::new();
    rig.config.min_age_ms = 60_000.0;
    let mut e = mem("new1", "brand new");
    e.base.created_at = sb_rt::date_now();
    rig.put(e);
    rig.put(mem("old1", "old enough"));
    rig.hits(&[("new1", 0.99)]);
    assert!(find(&rig.engine(), MemoryTier::Ephemeral).is_empty());
}

fn with_depth(mut e: UnifiedMemoryEntry, depth: f64) -> UnifiedMemoryEntry {
    let mut consolidation = Object::new();
    consolidation.insert("depth", Value::Number(depth));
    e.base
        .metadata
        .insert("consolidation", Value::Object(consolidation));
    e
}

#[test]
fn should_respect_max_depth_skip_deeply_consolidated_entries() {
    let rig = Rig::new();
    rig.put(with_depth(mem("deep1", "deeply consolidated"), 3.0));
    rig.put(mem("flat1", "flat"));
    rig.hits(&[("deep1", 0.99)]);
    assert!(find(&rig.engine(), MemoryTier::Ephemeral).is_empty());
}

#[test]
fn should_form_clusters_when_neighbors_exceed_threshold_and_min_cluster_size() {
    let rig = Rig::new();
    rig.put(vectored("c1", "cluster content A", [1.0, 0.0, 0.0, 0.0]));
    rig.put(vectored("c2", "cluster content B", [0.9, 0.1, 0.0, 0.0]));
    rig.hits(&[("c1", 1.0), ("c2", 0.85)]);
    let clusters = find(&rig.engine(), MemoryTier::Ephemeral);
    assert_eq!(clusters.len(), 1);
    assert!(holds(&clusters, "c1") && holds(&clusters, "c2"));
    assert_eq!(clusters[0].tier, MemoryTier::Ephemeral);
}

#[test]
fn does_not_cluster_on_s_vectors_even_above_the_threshold() {
    for (label, seed, neighbour) in [
        ("histogram", Some("histogram"), Some("histogram")),
        ("unknown", Some("unknown"), Some("unknown")),
        ("unlabelled", None, None),
        (
            "two embedders",
            Some("test-embedder"),
            Some("other-embedder"),
        ),
    ] {
        let mut rig = Rig::new();
        rig.config.threshold = 0.85;
        for (id, content, provenance) in [
            ("c1", "User prefers dark theme", seed),
            ("c2", "Boss fight music loops", neighbour),
        ] {
            let mut e = mem(id, content);
            e.state.embedding_provenance = provenance.map(str::to_owned);
            rig.put(e);
        }
        rig.hits(&[("c1", 1.0), ("c2", 0.95)]);
        assert!(
            find(&rig.engine(), MemoryTier::Ephemeral).is_empty(),
            "{label}"
        );
    }
}

#[test]
fn should_not_form_cluster_below_min_cluster_size() {
    let rig = Rig::new();
    rig.put(vectored("solo", "lonely entry", [1.0, 0.0, 0.0, 0.0]));
    rig.hits(&[("solo", 1.0)]);
    assert!(find(&rig.engine(), MemoryTier::Ephemeral).is_empty());
}

#[test]
fn should_sort_clusters_by_highest_avg_similarity_first() {
    let rig = Rig::new();
    rig.put(vectored("b1", "group B1", [0.0, 1.0, 0.0, 0.0]));
    rig.put(vectored("b2", "group B2", [0.0, 0.9, 0.1, 0.0]));
    rig.put(vectored("a1", "group A1", [1.0, 0.0, 0.0, 0.0]));
    rig.put(vectored("a2", "group A2", [0.9, 0.1, 0.0, 0.0]));
    rig.script(|query| {
        if query[0] > 0.5 {
            vec![("a1", 1.0), ("a2", 0.95)]
        } else {
            vec![("b1", 1.0), ("b2", 0.75)]
        }
    });
    let clusters = find(&rig.engine(), MemoryTier::Ephemeral);
    assert_eq!(clusters.len(), 2);
    assert!(clusters[0].avg_similarity >= clusters[1].avg_similarity);
    assert_eq!(clusters[0].seed_id, "a1");
}

fn cycle(
    engine: &Rc<MemoryConsolidationEngine>,
    aborted: bool,
) -> sb_memory::memory::unified::consolidation_types::ConsolidationResult {
    let engine = engine.clone();
    run(async move {
        let controller = AbortController::new();
        if aborted {
            controller.abort(AbortReason::Aborted);
        }
        engine.run_cycle(controller.signal().clone()).await.unwrap()
    })
}

#[test]
fn should_return_skipped_when_no_clusters_found() {
    let result = cycle(&Rig::new().engine(), false);
    assert_eq!(result.status, CycleStatus::Skipped);
    assert_eq!(
        (result.processed, result.clusters_found, result.cost_usd),
        (0.0, 0.0, 0.0)
    );
}

#[test]
fn should_emit_consolidation_started_event() {
    let rig = Rig::new();
    cycle(&rig.engine(), false);
    assert_eq!(rig.sink.events.borrow()[0].0, "consolidation:started");
}

#[test]
fn should_return_interrupted_when_signal_is_aborted_before_processing() {
    let rig = Rig::new();
    rig.put(vectored("r1", "cycle test A", [1.0, 0.0, 0.0, 0.0]));
    rig.put(vectored("r2", "cycle test B", [0.9, 0.1, 0.0, 0.0]));
    rig.hits(&[("r1", 1.0), ("r2", 0.85)]);
    let result = cycle(&rig.engine(), true);
    assert_eq!(result.status, CycleStatus::Interrupted);
    assert_eq!(result.processed, 0.0);
    assert!(result.remaining > 0.0);
}

#[test]
fn should_continue_processing_remaining_clusters_after_one_fails() {
    let mut rig = Rig::new();
    for (id, content, vector, tier) in [
        (
            "f1",
            "fail cluster A",
            [1.0, 0.0, 0.0, 0.0],
            MemoryTier::Working,
        ),
        (
            "f2",
            "fail cluster B",
            [0.9, 0.1, 0.0, 0.0],
            MemoryTier::Working,
        ),
        (
            "s1",
            "success cluster A",
            [0.0, 1.0, 0.0, 0.0],
            MemoryTier::Ephemeral,
        ),
        (
            "s2",
            "success cluster B",
            [0.0, 0.9, 0.1, 0.0],
            MemoryTier::Ephemeral,
        ),
    ] {
        let mut e = vectored(id, content, vector);
        e.state.tier = tier;
        rig.put(e);
    }
    rig.script(|query| {
        if query[0] > 0.5 {
            vec![("f1", 1.0), ("f2", 0.85)]
        } else {
            vec![("s1", 1.0), ("s2", 0.85)]
        }
    });
    let calls = Rc::new(Cell::new(0));
    rig.summarize = Rc::new(move |_| {
        calls.set(calls.get() + 1);
        ready(if calls.get() == 1 {
            Err(AppError::new("LLM failure"))
        } else {
            Ok(SummarizeResult {
                summary: "Summary".into(),
                cost: 0.001,
                model: "test".to_owned(),
            })
        })
    });
    let result = cycle(&rig.engine(), false);
    let meta = rig
        .logged(Level::Warn, "Skipped cluster due to error")
        .unwrap();
    assert_eq!(meta.get("error"), Some(&Value::from("Error: LLM failure")));
    assert_eq!(result.status, CycleStatus::Completed);
    assert_eq!((result.processed, result.clusters_found), (1.0, 2.0));
}

#[test]
fn does_not_resurrect_a_member_deleted_while_the_summary_was_being_generated_mem_16() {
    let mut rig = Rig::new();
    rig.put(mem("d1", "keep this note"));
    rig.put(mem("d2", "forget this note"));
    let entries = rig.sqlite.entries.clone();
    rig.summarize = Rc::new(move |contents| {
        entries.borrow_mut().delete("d2");
        let joined: Vec<String> = contents.iter().map(JsString::to_string_lossy).collect();
        ready(Ok(SummarizeResult {
            summary: joined.join(" + ").as_str().into(),
            cost: 0.002,
            model: "test-model".to_owned(),
        }))
    });
    let result = process(&rig.engine(), &["d1", "d2"]).unwrap();
    assert_eq!(
        result,
        ClusterOutcome {
            cost: 0.002,
            skipped: true
        }
    );
    assert_eq!(rig.ids(), ["d1"]);
    assert!(rig.store.upserted.borrow().is_empty() && rig.store.removed.borrow().is_empty());
}

#[test]
fn does_not_consolidate_a_member_rewritten_while_the_summary_was_being_generated_mem_16() {
    let mut rig = Rig::new();
    rig.put(mem("u1", "first"));
    let second = rig.put(mem("u2", "second"));
    rig.embed = Rc::new(move |_| {
        let mut e = second.borrow_mut();
        e.state.version = Some(2.0);
        e.base.content = "second, edited".into();
        ready(Ok(VECTOR.to_vec()))
    });
    let result = process(&rig.engine(), &["u1", "u2"]).unwrap();
    assert!(result.skipped);
    assert_eq!(sorted(rig.ids()), ["u1", "u2"]);
}

fn pair(rig: &Rig, a: &str, b: &str) {
    rig.put(mem(a, "content A"));
    rig.put(mem(b, "content B"));
}

#[test]
fn should_create_summary_entry_and_remove_original_entries_from_memory() {
    let rig = Rig::new();
    rig.put(owned("pc1", "content A", "chat-1", None, None));
    rig.put(owned("pc2", "content B", "chat-1", None, None));
    let result = process(&rig.engine(), &["pc1", "pc2"]).unwrap();
    assert_eq!(result.cost, 0.001);
    assert_eq!(rig.ids().len(), 1);
    let summary = rig.first();
    assert_eq!(
        summary.base.content.to_string_lossy(),
        "Consolidated summary"
    );
    assert_eq!(summary.state.tier, MemoryTier::Ephemeral);
}

#[test]
fn should_call_hnsw_remove_on_originals_and_upsert_for_summary() {
    let rig = Rig::new();
    pair(&rig, "h1", "h2");
    process(&rig.engine(), &["h1", "h2"]).unwrap();
    assert_eq!(*rig.store.removed.borrow(), [["h1", "h2"]]);
    assert_eq!(rig.store.upserted.borrow()[0][0].vector, VECTOR);
}

#[test]
fn should_use_hnsw_write_mutex_when_provided() {
    let mut rig = Rig::new();
    let mutex = Rc::new(HnswWriteMutex::new());
    rig.mutex = Some(mutex.clone());
    pair(&rig, "m1", "m2");
    let engine = rig.engine();
    let store = rig.store.clone();
    run(async move {
        let held = start(async move {
            mutex
                .with_lock(|| async move {
                    sleep(5.0).await;
                    store.order.borrow_mut().push("released".to_owned());
                })
                .await;
        });
        engine
            .process_cluster(cluster(&["m1", "m2"]))
            .await
            .unwrap();
        held.await;
    });
    assert_eq!(rig.store.order.borrow()[0], "released");
}

#[test]
fn should_track_consolidation_depth_correctly() {
    let rig = Rig::new();
    rig.put(with_depth(mem("d1", "depth test A"), 2.0));
    rig.put(mem("d2", "depth test B"));
    process(&rig.engine(), &["d1", "d2"]).unwrap();
    let summary = rig.first();
    let depth = summary
        .base
        .metadata
        .get("consolidation")
        .and_then(|c| c.get("depth").cloned());
    assert_eq!(depth, Some(Value::Number(3.0)));
}

#[test]
fn should_rollback_sqlite_on_hnsw_failure_and_re_throw_production_path_asserts_sql_state() {
    let rig = Rig::new();
    pair(&rig, "rb1", "rb2");
    rig.store.fail_remove.set(true);
    let error = process(&rig.engine(), &["rb1", "rb2"]).unwrap_err();
    assert!(error.to_string().contains("HNSW crash"));
    assert!(
        rig.logged(
            Level::Error,
            "[Consolidation] HNSW update failed, rolling back SQLite commit"
        )
        .is_some()
    );
    assert_eq!(sorted(rig.ids()), ["rb1", "rb2"]);
    let rows = rig.rows("SELECT id, consolidated_into, consolidated_at FROM memories ORDER BY id");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row.get("consolidated_into"), Some(&Value::Null));
        assert_eq!(row.get("consolidated_at"), Some(&Value::Null));
    }
    assert_eq!(rig.statuses(), ["failed"]);
}

#[test]
fn should_write_pending_log_intent_before_mutating_memories_two_phase_commit() {
    let rig = Rig::new();
    pair(&rig, "tp1", "tp2");
    let engine = rig.engine();
    // What the log held when each row was soft-deleted.
    rig.exec("CREATE TABLE seen(status TEXT); CREATE TRIGGER watch BEFORE UPDATE OF consolidated_into ON memories BEGIN INSERT INTO seen SELECT status FROM consolidation_log; END;".to_owned());
    process(&engine, &["tp1", "tp2"]).unwrap();
    assert_eq!(rig.statuses(), ["completed"]);
    let seen = rig.rows("SELECT status FROM seen");
    assert_eq!(seen.len(), 2);
    for row in seen {
        assert_eq!(row.get("status"), Some(&Value::from("pending")));
    }
}

#[test]
fn should_preserve_fifo_ordering_under_write_mutex_with_concurrent_store_entry_consolidation() {
    let mut rig = Rig::new();
    let mutex = Rc::new(HnswWriteMutex::new());
    rig.mutex = Some(mutex.clone());
    rig.store.delay_ms.set(5.0);
    pair(&rig, "fi1", "fi2");
    let engine = rig.engine();
    let store = Shared(rig.store.clone());
    run(async move {
        let external = start(async move {
            mutex
                .with_lock(|| async move {
                    let chunk = sb_memory::memory::unified::agentdb_vector::to_vector_entry(
                        "external-A",
                        &"".into(),
                        None,
                        VECTOR.to_vec(),
                        sb_rt::date_now(),
                        0.0,
                    );
                    store.upsert(vec![chunk]).await.unwrap();
                })
                .await;
        });
        let task = start(async move {
            engine
                .process_cluster(cluster(&["fi1", "fi2"]))
                .await
                .map_err(|e| e.to_string())
        });
        external.await;
        task.await.unwrap();
    });
    let order = rig.store.order.borrow();
    assert_eq!(order[0], "upsert:external-A");
    assert_eq!(order[1], "remove:fi1,fi2");
    assert!(order[2].starts_with("upsert:") && order[2] != "upsert:external-A");
    assert_eq!(rig.statuses(), ["completed"]);
}

#[test]
fn should_preserve_the_highest_importance_score_from_members() {
    let rig = Rig::new();
    for (id, score) in [("imp1", 0.3), ("imp2", 0.9)] {
        let mut e = mem(id, "importance");
        e.state.importance_score = score;
        rig.put(e);
    }
    process(&rig.engine(), &["imp1", "imp2"]).unwrap();
    assert_eq!(rig.first().state.importance_score, 0.9);
}

fn preview(
    engine: &Rc<MemoryConsolidationEngine>,
) -> sb_memory::memory::unified::consolidation_types::ConsolidationPreview {
    let engine = engine.clone();
    run(async move { engine.preview().await.unwrap() })
}

#[test]
fn should_return_empty_clusters_and_zero_cost_when_nothing_to_consolidate() {
    let out = preview(&Rig::new().engine());
    assert!(out.clusters.is_empty());
    assert_eq!(
        (out.estimated_cost_per_cluster, out.total_estimated_cost),
        (0.0, 0.0)
    );
}

#[test]
fn should_estimate_cost_based_on_content_length() {
    let rig = Rig::new();
    rig.put(vectored("pv1", &"a".repeat(4000), [1.0, 0.0, 0.0, 0.0]));
    rig.put(vectored("pv2", &"b".repeat(4000), [0.9, 0.1, 0.0, 0.0]));
    rig.hits(&[("pv1", 1.0), ("pv2", 0.85)]);
    let out = preview(&rig.engine());
    assert!(!out.clusters.is_empty() && out.total_estimated_cost > 0.0);
}

#[test]
fn should_not_modify_entries_during_preview() {
    let rig = Rig::new();
    pair(&rig, "safe1", "safe2");
    rig.hits(&[("safe1", 1.0), ("safe2", 0.85)]);
    preview(&rig.engine());
    assert_eq!(sorted(rig.ids()), ["safe1", "safe2"]);
}

#[test]
fn should_reject_if_log_entry_not_found() {
    let error = undo(&Rig::new().engine(), "nonexistent-id").unwrap_err();
    assert_eq!(
        error.to_string(),
        "Consolidation log entry not found: nonexistent-id"
    );
}

/// A log row and the soft-deleted source rows it names.
fn merged(rig: &Rig, log: &str, status: &str, summary: &str, sources: &[(&str, &str)]) {
    let ids: Vec<String> = sources.iter().map(|(id, _)| format!("\"{id}\"")).collect();
    rig.exec(format!(
        "INSERT INTO consolidation_log (id, summary_entry_id, source_entry_ids, similarity_score, model_used, timestamp, status) VALUES ('{log}', '{summary}', '[{}]', 0, 'm', 0, '{status}')",
        ids.join(",")
    ));
    for (at, (id, value)) in sources.iter().enumerate() {
        if !value.is_empty() {
            rig.exec(format!(
                "INSERT INTO memories (id, key, value, metadata, embedding, created_at, updated_at, consolidated_into) VALUES ('{id}', 'note', '{value}', '{{}}', NULL, {at}, {at}, '{summary}')"
            ));
        }
    }
}

#[test]
fn should_reject_if_log_entry_status_is_not_completed() {
    let rig = Rig::new();
    let engine = rig.engine();
    merged(
        &rig,
        "failed-log",
        "failed",
        "sum1",
        &[("s1", ""), ("s2", "")],
    );
    let error = undo(&engine, "failed-log").unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Cannot undo consolidation with status 'failed'")
    );
}

#[test]
fn awaits_the_hnsw_restore_before_resolving_no_fire_and_forget() {
    let rig = Rig::new();
    let engine = rig.engine();
    merged(
        &rig,
        "log1",
        "completed",
        "sum1",
        &[
            ("s1", r#"{"type":"note","content":"a"}"#),
            ("s2", r#"{"type":"note","content":"b"}"#),
        ],
    );
    rig.put(mem("sum1", "summary entry"));
    rig.store.delay_ms.set(5.0);
    let store = rig.store.clone();
    let done = {
        let engine = engine.clone();
        run(async move {
            let before = sb_rt::date_now();
            engine.undo("log1".to_owned()).await.unwrap();
            sb_rt::date_now() - before
        })
    };
    assert!(done >= 4.0, "{done}");
    assert_eq!(*store.removed.borrow(), [["sum1"]]);
    assert!(store.upserted.borrow().is_empty());
    assert_eq!(rig.statuses(), ["undone"]);
    assert!(!rig.sqlite.entries.borrow().has("sum1"));
}

#[test]
fn should_return_per_tier_breakdown_and_lifetime_totals() {
    let stats = Rig::new().engine().get_stats().unwrap();
    assert_eq!(stats.per_tier.len(), 3);
    assert_eq!(
        (
            stats.lifetime_savings,
            stats.total_runs,
            stats.total_cost_usd
        ),
        (0.0, 0.0, 0.0)
    );
}

#[test]
fn should_count_entries_per_tier_correctly() {
    let rig = Rig::new();
    rig.put(tiered("st1", "working", MemoryTier::Working));
    rig.put(mem("st2", "ephemeral"));
    rig.put(mem("st3", "ephemeral 2"));
    let stats = rig.engine().get_stats().unwrap();
    for (tier, count) in [
        (MemoryTier::Working, 1.0),
        (MemoryTier::Ephemeral, 2.0),
        (MemoryTier::Persistent, 0.0),
    ] {
        let found = stats.per_tier.iter().find(|(t, _)| *t == tier).unwrap();
        assert_eq!(found.1.pending, count);
    }
}

#[test]
fn process_cluster_upserts_the_summary_with_chunk_id_entry_id_and_the_summary_content() {
    let rig = Rig::new();
    rig.put(owned("c1", "chunk A", "chat-9", None, None));
    rig.put(owned("c2", "chunk B", "chat-9", None, None));
    process(&rig.engine(), &["c1", "c2"]).unwrap();
    let id = rig.ids()[0].clone();
    let upserted = rig.store.upserted.borrow();
    assert_eq!((upserted.len(), upserted[0].len()), (1, 1));
    let entry = &upserted[0][0];
    assert_eq!((&entry.id, &entry.chunk.base.id), (&id, &id));
    assert_eq!(
        entry.chunk.base.content.to_string_lossy(),
        "Consolidated summary"
    );
}

#[test]
fn undo_re_adds_originals_with_chunk_id_entry_id_and_the_restored_content() {
    let rig = Rig::new();
    let engine = rig.engine();
    merged(
        &rig,
        "log-u",
        "completed",
        "sum-u",
        &[
            (
                "o1",
                r#"{"type":"note","content":"original one","chatId":"chat-u"}"#,
            ),
            (
                "o2",
                r#"{"type":"note","content":"original two","chatId":"chat-u"}"#,
            ),
        ],
    );
    rig.exec("UPDATE memories SET embedding = x'0000003F0000003F0000003F0000003F'".to_owned());
    rig.put(mem("sum-u", "summary"));
    undo(&engine, "log-u").unwrap();
    let upserted = rig.store.upserted.borrow();
    assert_eq!(upserted.len(), 1);
    let found: Vec<(&str, &str, String)> = upserted[0]
        .iter()
        .map(|u| {
            (
                u.id.as_str(),
                u.chunk.base.id.as_str(),
                u.chunk.base.content.to_string_lossy(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("o1", "o1", "original one".to_owned()),
            ("o2", "o2", "original two".to_owned())
        ]
    );
}

fn seed_index(rig: &Rig) {
    for e in rig.sqlite.entries.borrow().values() {
        let content = e.borrow().base.content.to_string_lossy();
        rig.index
            .borrow_mut()
            .add_document(&extract_terms(&content));
    }
}

fn df(rig: &Rig, term: &str) -> Option<f64> {
    rig.index
        .borrow()
        .serialize()
        .df
        .get(term)
        .and_then(Value::as_number)
}

fn documents(rig: &Rig) -> f64 {
    rig.index.borrow().serialize().doc_count
}

#[test]
fn process_cluster_removes_member_terms_and_adds_summary_terms_keeping_doc_count_entries_size() {
    let rig = Rig::new();
    rig.put(mem("t1", "hydraulic press calibration telemetry"));
    rig.put(mem("t2", "hydraulic press telemetry drift"));
    rig.put(mem("t3", "unrelated cooking recipe"));
    seed_index(&rig);
    assert_eq!(documents(&rig), 3.0);
    assert_eq!(df(&rig, "telemetry"), Some(2.0));
    process(&rig.engine(), &["t1", "t2"]).unwrap();
    assert_eq!(rig.ids().len(), 2);
    assert_eq!(documents(&rig), 2.0);
    assert_eq!((df(&rig, "telemetry"), df(&rig, "hydraulic")), (None, None));
    assert_eq!(
        (
            df(&rig, "consolidated"),
            df(&rig, "summary"),
            df(&rig, "recipe")
        ),
        (Some(1.0), Some(1.0), Some(1.0))
    );
}

#[test]
fn undo_removes_the_summary_terms_and_re_registers_the_restored_originals() {
    let rig = Rig::new();
    let engine = rig.engine();
    merged(
        &rig,
        "log-t",
        "completed",
        "sum-t",
        &[
            ("r1", r#"{"type":"note","content":"restored alpha beacon"}"#),
            ("r2", r#"{"type":"note","content":"restored beta beacon"}"#),
        ],
    );
    rig.put(mem("sum-t", "merged beacon summary"));
    rig.put(mem("other", "unrelated cooking recipe"));
    seed_index(&rig);
    assert_eq!(documents(&rig), 2.0);
    undo(&engine, "log-t").unwrap();
    assert_eq!(rig.ids().len(), 3);
    assert_eq!(documents(&rig), 3.0);
    assert_eq!((df(&rig, "merged"), df(&rig, "summary")), (None, None));
    assert_eq!(
        (df(&rig, "beacon"), df(&rig, "restored"), df(&rig, "recipe")),
        (Some(2.0), Some(2.0), Some(1.0))
    );
}

#[test]
fn warns_at_construction_when_no_text_index_is_supplied_a_skipped_mirror_must_not_look_like_a_mirrored_one()
 {
    let mut rig = Rig::new();
    rig.with_index = false;
    rig.engine();
    assert!(
        rig.logged(Level::Warn, "No TF-IDF index supplied")
            .is_some()
    );
}

fn row(chat: &str) -> OwnedRow {
    OwnedRow {
        chat_id: Some(chat.to_owned()),
        ..OwnedRow::default()
    }
}

fn shared(chat: &str) -> OwnedRow {
    OwnedRow {
        shared: Some(true),
        ..row(chat)
    }
}

fn of(chat: &str, user: &str, project: &str) -> OwnedRow {
    OwnedRow {
        user_id: Some(user.to_owned()),
        project_id: Some(project.to_owned()),
        ..row(chat)
    }
}

fn only_chat(chat: &str) -> SummaryOwnership {
    SummaryOwnership {
        chat_id: chat.to_owned(),
        ..SummaryOwnership::default()
    }
}

#[test]
fn summary_ownership_a_single_chat_cluster_keeps_its_chat_unowned_stays_unowned_a_cross_owner_list_is_never_shared()
 {
    for (members, chat) in [
        ([row("chat-1"), row("chat-1")], "chat-1"),
        ([row("default"), row("default")], "default"),
        ([row("chat-1"), row("chat-2")], "chat-1"),
        ([row("chat-1"), row("default")], "chat-1"),
        ([row("chat-1"), shared("chat-1")], "chat-1"),
    ] {
        assert_eq!(summary_ownership(&members), only_chat(chat));
    }
    assert_eq!(
        summary_ownership(&[shared("chat-1"), shared("chat-2")]),
        SummaryOwnership {
            shared: true,
            ..only_chat("chat-1")
        }
    );
    assert_eq!(summary_ownership(&[]), only_chat("default"));
}

#[test]
fn a_cluster_spanning_two_chats_is_not_consolidated_at_all_neither_chats_memory_is_published_finding_17()
 {
    let rig = Rig::new();
    rig.put(owned("x1", "content A", "chat-1", None, None));
    rig.put(owned("x2", "content B", "chat-2", None, None));
    process(&rig.engine(), &["x1", "x2"]).unwrap();
    assert_eq!(sorted(rig.ids()), ["x1", "x2"]);
    assert_eq!(rig.rows("SELECT id FROM memories").len(), 2);
}

#[test]
fn a_cluster_owned_by_one_chat_stays_that_chats_memory_not_shared() {
    let rig = Rig::new();
    rig.put(owned("y1", "content A", "chat-7", None, None));
    rig.put(owned("y2", "content B", "chat-7", None, None));
    process(&rig.engine(), &["y1", "y2"]).unwrap();
    let summary = rig.first();
    assert_eq!(summary.base.chat_id.as_deref(), Some("chat-7"));
    assert_eq!(summary.base.shared, None);
}

fn alice_and_bob() -> [OwnedRow; 2] {
    [
        of("chat-A", "alice", "proj-A"),
        of("chat-B", "bob", "proj-B"),
    ]
}

#[test]
fn summary_ownership_keeps_a_mixed_owner_summary_private_and_preserves_user_id_project_id() {
    assert_eq!(
        summary_ownership(&alice_and_bob()),
        SummaryOwnership {
            user_id: Some("alice".to_owned()),
            project_id: Some("proj-A".to_owned()),
            ..only_chat("chat-A")
        }
    );
}

fn found_by(owner: &SummaryOwnership, user: &str, chat: &str, project: &str) -> bool {
    let entry = FilterableEntry {
        entry_type: Some("note".to_owned()),
        importance: "medium".to_owned(),
        created_at: sb_rt::date_now(),
        chat_id: Some(owner.chat_id.clone()),
        user_id: owner.user_id.clone(),
        project_id: owner.project_id.clone(),
        ..FilterableEntry::default()
    };
    let filters = RetrievalFilters {
        scope: Some(MemoryScope {
            user_id: Some(user.to_owned()),
            chat_id: Some(chat.to_owned()),
            project_id: Some(project.to_owned()),
        }),
        ..RetrievalFilters::default()
    };
    matches_retrieval_filters(&entry, &filters, None).unwrap()
}

#[test]
fn a_mixed_owner_summary_does_not_match_an_unrelated_third_persons_scoped_search() {
    let summary = summary_ownership(&alice_and_bob());
    assert!(!found_by(&summary, "carol", "chat-C", "proj-C"));
}

#[test]
fn ownership_key_separates_owners_and_joins_identical_ones() {
    let [a, b] = alice_and_bob();
    assert_eq!(ownership_key(&a), ownership_key(&a.clone()));
    assert_ne!(ownership_key(&a), ownership_key(&b));
    assert_ne!(
        ownership_key(&row("default")),
        ownership_key(&row("chat-A"))
    );
    let mut via_meta = row("chat-A");
    via_meta.metadata.insert("userId", Value::from("alice"));
    let mut direct = row("chat-A");
    direct.user_id = Some("alice".to_owned());
    assert_eq!(ownership_key(&via_meta), ownership_key(&direct));
}

#[test]
fn a_private_chat_named_like_the_shared_sentinel_is_not_the_shared_partition_round_9_9() {
    let sentinel = of("*shared*", "alice", "proj-A");
    let truly = OwnedRow {
        shared: Some(true),
        ..of("chat-A", "alice", "proj-A")
    };
    assert_ne!(ownership_key(&sentinel), ownership_key(&truly));
    for members in [
        [truly.clone(), sentinel.clone()],
        [sentinel.clone(), truly.clone()],
    ] {
        let owner = summary_ownership(&members);
        assert!(!owner.shared);
        assert_eq!(owner.user_id.as_deref(), Some("alice"));
        assert_eq!(owner.project_id.as_deref(), Some("proj-A"));
    }
    let other = OwnedRow {
        shared: Some(true),
        ..of("chat-B", "alice", "proj-A")
    };
    assert_eq!(ownership_key(&truly), ownership_key(&other));
    assert!(summary_ownership(&[truly, other]).shared);
}

#[test]
fn find_clusters_never_puts_two_owners_in_one_cluster() {
    let rig = Rig::new();
    rig.put(owned(
        "o1",
        "alpha beta gamma",
        "chat-A",
        Some("alice"),
        Some("proj-A"),
    ));
    rig.put(owned(
        "o2",
        "alpha beta delta",
        "chat-B",
        Some("bob"),
        Some("proj-B"),
    ));
    rig.hits(&[("o1", 0.99), ("o2", 0.98)]);
    assert!(find(&rig.engine(), MemoryTier::Ephemeral).is_empty());
}

#[test]
fn process_cluster_refuses_a_mixed_owner_cluster_nothing_summarized_both_rows_left_live() {
    let rig = Rig::new();
    rig.put(owned(
        "m1",
        "content A",
        "chat-A",
        Some("alice"),
        Some("proj-A"),
    ));
    rig.put(owned(
        "m2",
        "content B",
        "chat-B",
        Some("bob"),
        Some("proj-B"),
    ));
    let engine = rig.engine();
    let result = process(&engine, &["m1", "m2"]).unwrap();
    assert_eq!(result.cost, 0.0);
    assert_eq!(rig.asked.get(), 0);
    assert_eq!(sorted(rig.ids()), ["m1", "m2"]);
    assert!(
        rig.rows("SELECT id FROM memories WHERE consolidated_into IS NOT NULL")
            .is_empty()
    );
    assert!(rig.statuses().is_empty());
    assert!(rig.logged(Level::Warn, "mixed ownership").is_some());
}

#[test]
fn two_owners_produce_two_single_owner_clusters_no_member_lost() {
    let rig = Rig::new();
    for (id, chat, user) in [
        ("g1", "chat-A", "alice"),
        ("g2", "chat-A", "alice"),
        ("g3", "chat-B", "bob"),
        ("g4", "chat-B", "bob"),
    ] {
        rig.put(owned(id, id, chat, Some(user), None));
    }
    rig.hits(&[("g1", 0.99), ("g2", 0.98), ("g3", 0.97), ("g4", 0.96)]);
    let clusters = find(&rig.engine(), MemoryTier::Ephemeral);
    let mut members: Vec<String> = clusters
        .iter()
        .map(|c| sorted(c.member_ids.clone()).join(","))
        .collect();
    members.sort();
    assert_eq!(members, ["g1,g2", "g3,g4"]);
}

fn stored_value(rig: &Rig, id: &str) -> Value {
    let rows = rig.rows("SELECT id, value FROM memories");
    let row = rows
        .iter()
        .find(|r| r.get("id") == Some(&Value::from(id)))
        .unwrap();
    match row.get("value") {
        Some(Value::String(s)) => json::parse_js(s).unwrap(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_single_owner_cluster_still_consolidates_and_the_summary_keeps_the_owner_memory_sqlite_row() {
    let rig = Rig::new();
    rig.put(owned(
        "s1",
        "content A",
        "chat-7",
        Some("alice"),
        Some("proj-A"),
    ));
    rig.put(owned(
        "s2",
        "content B",
        "chat-7",
        Some("alice"),
        Some("proj-A"),
    ));
    process(&rig.engine(), &["s1", "s2"]).unwrap();
    assert_eq!(rig.ids().len(), 1);
    let summary = rig.first();
    assert_eq!(summary.base.chat_id.as_deref(), Some("chat-7"));
    assert_eq!(summary.base.user_id.as_deref(), Some("alice"));
    assert_eq!(summary.base.project_id.as_deref(), Some("proj-A"));
    assert_eq!(summary.base.shared, None);
    let value = stored_value(&rig, &summary.base.id);
    assert_eq!(value.get("userId"), Some(&Value::from("alice")));
    assert_eq!(value.get("projectId"), Some(&Value::from("proj-A")));
    assert_eq!(value.get("chatId"), Some(&Value::from("chat-7")));
    assert_eq!(value.get("shared"), None);
    let owner = SummaryOwnership {
        chat_id: "chat-7".to_owned(),
        user_id: summary.base.user_id,
        project_id: summary.base.project_id,
        ..SummaryOwnership::default()
    };
    assert!(found_by(&owner, "alice", "chat-7", "proj-A"));
}

#[test]
fn a_summary_of_explicitly_shared_rows_stays_shared() {
    let rig = Rig::new();
    for (id, chat) in [("h1", "chat-1"), ("h2", "chat-2")] {
        let mut e = owned(id, "content", chat, None, None);
        e.base.shared = Some(true);
        rig.put(e);
    }
    process(&rig.engine(), &["h1", "h2"]).unwrap();
    assert_eq!(rig.ids().len(), 1);
    let summary = rig.first();
    assert_eq!(summary.base.shared, Some(true));
    assert_eq!(
        stored_value(&rig, &summary.base.id).get("shared"),
        Some(&Value::Bool(true))
    );
}

#[test]
fn undo_restores_the_owner_it_soft_deleted_so_a_restored_row_is_not_an_unowned_match_for_everybody()
{
    let rig = Rig::new();
    rig.put(owned(
        "u1",
        "content A",
        "chat-9",
        Some("alice"),
        Some("proj-A"),
    ));
    rig.put(owned(
        "u2",
        "content B",
        "chat-9",
        Some("alice"),
        Some("proj-A"),
    ));
    let engine = rig.engine();
    process(&engine, &["u1", "u2"]).unwrap();
    let log = rig.rows("SELECT id FROM consolidation_log")[0]
        .get("id")
        .and_then(Value::as_str)
        .unwrap()
        .to_string_lossy();
    undo(&engine, &log).unwrap();
    let restored = rig
        .sqlite
        .entries
        .borrow()
        .get("u1")
        .unwrap()
        .borrow()
        .clone();
    assert_eq!(restored.base.user_id.as_deref(), Some("alice"));
    assert_eq!(restored.base.project_id.as_deref(), Some("proj-A"));
    let owner = SummaryOwnership {
        chat_id: restored.base.chat_id.unwrap(),
        user_id: restored.base.user_id,
        project_id: restored.base.project_id,
        ..SummaryOwnership::default()
    };
    assert!(!found_by(&owner, "bob", "chat-9", "proj-A"));
}
