//! `memory/unified/consolidation-semantic-gate.test.ts`, and the AgentDB memory case of
//! `rag/hnsw/hnsw-exact-fallback.test.ts`: the real memory and the real engine.

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::memory::memory_interface::{MemoryEntryBody, MemoryImportance, NewMemoryEntry};
use sb_contracts::memory::unified::unified_memory_interface::{
    EmbeddingFn, HISTOGRAM_PROVENANCE, MaxEntriesPerTier, MemoryTier, NewUnifiedEntry,
    UnifiedMemoryConfig, UnifiedMemoryQuery, UnifiedState, default_memory_config,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Level;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::consolidation_engine::*;
use sb_memory::memory::unified::consolidation_types::{ConsolidationConfig, MemoryCluster};
use sb_replay::TempDir;
use sb_rt::{AbortController, start};
use sb_sqlite::{Db, Handle};

const DIMENSIONS: usize = 1536;

const UNRELATED: [&str; 4] = [
    "User prefers dark theme in every editor window",
    "Boss fight music loop should crossfade at 2 min",
    "Player jump height is 2.5 units on all levels",
    "Android keystore expired; renew before release",
];

const SLOW: [&str; 2] = [
    "Player health regenerates slowly",
    "Health regen for the player is slow",
];

fn run(body: impl Future<Output = ()> + 'static) {
    let done = Rc::new(RefCell::new(false));
    let kept = done.clone();
    sb_rt::run(async move {
        body.await;
        *kept.borrow_mut() = true;
    })
    .unwrap();
    assert!(*done.borrow(), "the case did not run to its end");
}

fn ready<T: 'static>(value: T) -> std::pin::Pin<Box<dyn Future<Output = T>>> {
    Box::pin(std::future::ready(value))
}

fn memory_config(dir: &str, dimensions: usize) -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        db_path: dir.to_owned(),
        dimensions: dimensions as f64,
        max_entries_per_tier: MaxEntriesPerTier {
            working: 100.0,
            ephemeral: 1000.0,
            persistent: 10000.0,
        },
        hnsw_params: sb_contracts::memory::unified::unified_memory_interface::HnswParams {
            ef_construction: 50.0,
            m: 8.0,
            ef_search: 32.0,
        },
        quantization_type:
            sb_contracts::memory::unified::unified_memory_interface::QuantizationType::None,
        cache_size: 100.0,
        enable_auto_tiering: false,
        ..default_memory_config()
    }
}

fn provider_config(dir: &str, embed: EmbeddingFn) -> UnifiedMemoryConfig {
    UnifiedMemoryConfig {
        embedding_provider: Some(embed),
        embedding_provider_id: Some("toy-embedder:8d".to_owned()),
        ..memory_config(dir, 8)
    }
}

/// One axis per topic; `rest` is the value off the axis.
fn topics(rest: f64) -> EmbeddingFn {
    Rc::new(move |text: JsString| {
        let text = text.to_string_lossy().to_lowercase();
        let mut vector = vec![rest; 8];
        let axis = usize::from(!(text.contains("health") || text.contains("regen")));
        vector[axis] = 1.0;
        ready(Ok(vector))
    })
}

#[derive(Clone)]
struct Open {
    memory: AgentDbMemory,
    db: Db,
}

async fn open(config: UnifiedMemoryConfig) -> Open {
    let db = Db::spawn().unwrap();
    let memory = AgentDbMemory::new(config, db.clone());
    memory.initialize().await.unwrap();
    Open { memory, db }
}

/// What `storeNote` built for `storeEntry`.
async fn store_note(
    memory: &AgentDbMemory,
    content: &str,
    tags: &[&str],
    chat_id: Option<&str>,
) -> String {
    // `calculateImportanceScore` at the persistent tier.
    let lower = content.to_lowercase();
    let keyword = ["important", "critical", "key", "main", "essential", "vital"]
        .iter()
        .any(|word| lower.contains(word));
    let score = 0.8
        + f64::min(sb_js::len16(content) as f64 / 1000.0, 0.2)
        + if keyword { 0.1 } else { 0.0 };
    let mut tags: Vec<JsString> = tags.iter().map(|t| JsString::from(*t)).collect();
    tags.push("note".into());
    let entry = NewUnifiedEntry {
        entry: NewMemoryEntry {
            content: content.into(),
            last_accessed_at: None,
            tags,
            importance: MemoryImportance::from("medium"),
            archived: false,
            embedding: None,
            metadata: Object::new(),
            chat_id: chat_id.map(str::to_owned),
            user_id: None,
            project_id: None,
            shared: None,
            body: MemoryEntryBody::Other(Some("note".to_owned())),
            read_from: Object::new(),
        },
        state: UnifiedState {
            embedding_provenance: None,
            domain: None,
            tier: MemoryTier::Persistent,
            expires_at: None,
            importance_score: f64::min(score, 1.0),
            decayed_at: None,
            persistent_origin: None,
            hnsw_index: None,
            version: None,
        },
        created_at: None,
    };
    let stored = memory.store_entry(entry).await.unwrap();
    let held = stored.borrow();
    held.base.id.clone()
}

async fn store_all(memory: &AgentDbMemory, texts: &[&str]) -> Vec<String> {
    let mut ids = Vec::new();
    for text in texts {
        ids.push(store_note(memory, text, &[], Some("c1")).await);
    }
    ids
}

struct Quiet;

impl ConsolidationLogger for Quiet {
    fn log(&self, _level: Level, _message: &str, _meta: Object) {}
}

impl ConsolidationEmitter for Quiet {
    fn emit(&self, _event: &str, _payload: Object) {}
}

type Summaries = Rc<RefCell<Vec<Vec<String>>>>;

/// The engine over the memory's internals, with the production defaults but the minimum age.
fn engine_for(
    open: &Open,
    summaries: Summaries,
    generate_embedding: EmbeddingFn,
) -> Rc<MemoryConsolidationEngine> {
    let internals = open.memory.get_consolidation_internals();
    MemoryConsolidationEngine::new(ConsolidationEngineOptions {
        db: open.db.clone(),
        sqlite_db: internals.sqlite_db.unwrap(),
        entries: internals.entries,
        hnsw_store: internals.hnsw_store.unwrap(),
        hnsw_write_mutex: Some(internals.hnsw_write_mutex),
        text_index: Some(internals.text_index as Rc<dyn TextIndexContract>),
        config: ConsolidationConfig {
            enabled: true,
            idle_minutes: 5.0,
            threshold: 0.85,
            batch_size: 50.0,
            min_cluster_size: 2.0,
            max_depth: 3.0,
            model_tier: "cheap".to_owned(),
            min_age_ms: 0.0,
        },
        generate_embedding,
        summarize_with_llm: Rc::new(move |contents: Vec<JsString>| {
            let contents: Vec<String> = contents.iter().map(JsString::to_string_lossy).collect();
            let summary = contents.join(" / ");
            summaries.borrow_mut().push(contents);
            ready(Ok(SummarizeResult {
                summary: summary.into(),
                cost: 0.0,
                model: "test".to_owned(),
            }))
        }),
        event_emitter: Rc::new(Quiet),
        logger: Rc::new(Quiet),
        exempt_domains: Vec::new(),
    })
    .unwrap()
}

fn query(db: &Db, handle: &Handle, sql: &'static str, params: Vec<Value>) -> Vec<Object> {
    db.with(handle, move |c| sb_sqlite::all(c, sql, &params))
        .unwrap()
}

fn texts(rows: &[Object], column: &str) -> Vec<String> {
    rows.iter()
        .map(|r| r.get(column).unwrap().as_str().unwrap().to_string_lossy())
        .collect()
}

fn holds(memory: &AgentDbMemory, id: &str) -> bool {
    memory
        .get_consolidation_internals()
        .entries
        .borrow()
        .has(id)
}

fn provenance(memory: &AgentDbMemory, id: &str) -> Option<String> {
    let entries = memory.get_consolidation_internals().entries;
    let entry = entries.borrow().get(id).unwrap();
    let held = entry.borrow();
    held.state.embedding_provenance.clone()
}

async fn cycle(engine: &Rc<MemoryConsolidationEngine>) -> f64 {
    let controller = AbortController::new();
    engine
        .clone()
        .run_cycle(controller.signal().clone())
        .await
        .unwrap()
        .processed
}

async fn merge(engine: &Rc<MemoryConsolidationEngine>, ids: &[&str], similarity: f64) {
    engine
        .clone()
        .process_cluster(MemoryCluster {
            seed_id: ids[0].to_owned(),
            member_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            avg_similarity: similarity,
            tier: MemoryTier::Persistent,
        })
        .await
        .unwrap();
}

#[test]
fn does_not_cluster_unrelated_memories_on_histograms() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let open = open(memory_config(&path, DIMENSIONS)).await;
        let ids = store_all(&open.memory, &UNRELATED).await;
        for id in &ids {
            assert_eq!(
                provenance(&open.memory, id).as_deref(),
                Some(HISTOGRAM_PROVENANCE)
            );
        }

        let summaries = Summaries::default();
        let vector: Vec<f64> = (0..DIMENSIONS)
            .map(|i| (i % 7) as f64 / 7.0 - 0.5)
            .collect();
        let engine = engine_for(
            &open,
            summaries.clone(),
            Rc::new(move |_| ready(Ok(vector.clone()))),
        );
        let processed = cycle(&engine).await;

        assert!(summaries.borrow().is_empty());
        assert_eq!(processed, 0.0);
        let internals = open.memory.get_consolidation_internals();
        let merged = query(
            &open.db,
            &internals.sqlite_db.unwrap(),
            "SELECT COUNT(*) AS n FROM memories WHERE consolidated_into IS NOT NULL",
            Vec::new(),
        );
        assert_eq!(merged[0].get("n"), Some(&Value::Number(0.0)));
        for id in &ids {
            assert!(holds(&open.memory, id));
        }
        let clusters = engine
            .clone()
            .find_clusters(MemoryTier::Persistent)
            .await
            .unwrap();
        assert!(clusters.is_empty());
        open.memory.shutdown().await.unwrap();
    });
}

#[test]
fn merges_related_memories_and_keeps_the_providers_provenance() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let open_first = open(provider_config(&path, topics(0.01))).await;
        store_all(&open_first.memory, &SLOW).await;
        let other = store_all(&open_first.memory, &["Android keystore expired"])
            .await
            .remove(0);

        let summaries = Summaries::default();
        let engine = engine_for(&open_first, summaries.clone(), topics(0.01));
        assert_eq!(cycle(&engine).await, 1.0);
        assert_eq!(summaries.borrow().len(), 1);
        assert!(summaries.borrow()[0].iter().all(|c| {
            let c = c.to_lowercase();
            c.contains("health") || c.contains("regen")
        }));
        assert!(holds(&open_first.memory, &other));
        let summary = open_first
            .memory
            .get_consolidation_internals()
            .entries
            .borrow()
            .values()
            .into_iter()
            .find(|e| e.borrow().base.metadata.get("consolidation").is_some())
            .unwrap();
        assert_eq!(
            summary.borrow().state.embedding_provenance.as_deref(),
            Some("toy-embedder:8d")
        );
        let summary_id = summary.borrow().base.id.clone();

        open_first.memory.shutdown().await.unwrap();
        let reopened = open(provider_config(&path, topics(0.01))).await;
        assert_eq!(
            provenance(&reopened.memory, &summary_id).as_deref(),
            Some("toy-embedder:8d")
        );
        reopened.memory.shutdown().await.unwrap();
    });
}

/// The SHA-256 stand-in: noise with negative components.
fn stand_in() -> EmbeddingFn {
    Rc::new(|text: JsString| {
        let length = text.units().len() as f64;
        let vector = (0..DIMENSIONS)
            .map(|i| (length * 31.0 + i as f64).sin())
            .collect();
        ready(Ok(vector))
    })
}

#[test]
fn lists_histogram_merges_newest_first_and_undo_restores_every_original() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let open = open(memory_config(&path, DIMENSIONS)).await;
        let ids = store_all(&open.memory, &UNRELATED).await;
        let untouched = store_all(&open.memory, &["Release notes go out on Fridays"])
            .await
            .remove(0);

        let engine = engine_for(&open, Summaries::default(), stand_in());
        let db = open.db.clone();
        let handle = open.memory.get_consolidation_internals().sqlite_db.unwrap();
        merge(&engine, &[&ids[0], &ids[1]], 0.9).await;
        merge(&engine, &[&ids[2], &ids[3]], 0.88).await;
        let summaries = texts(
            &query(
                &db,
                &handle,
                "SELECT summary_entry_id AS id FROM consolidation_log ORDER BY rowid",
                Vec::new(),
            ),
            "id",
        );
        assert_eq!(summaries.len(), 2);
        merge(&engine, &[&summaries[0], &summaries[1]], 0.86).await;
        let logs = texts(
            &query(
                &db,
                &handle,
                "SELECT id FROM consolidation_log WHERE status = 'completed' ORDER BY rowid",
                Vec::new(),
            ),
            "id",
        );
        assert_eq!(logs.len(), 3);
        for id in &ids {
            assert!(!holds(&open.memory, id));
        }

        let snapshot = || {
            let mut entries: Vec<String> = open
                .memory
                .get_consolidation_internals()
                .entries
                .borrow()
                .values()
                .iter()
                .map(|e| e.borrow().base.id.clone())
                .collect();
            entries.sort();
            (
                query(
                    &db,
                    &handle,
                    "SELECT id, consolidated_into, value FROM memories ORDER BY id",
                    Vec::new(),
                ),
                query(
                    &db,
                    &handle,
                    "SELECT id, status FROM consolidation_log ORDER BY id",
                    Vec::new(),
                ),
                entries,
            )
        };
        let before = snapshot();

        let merges = engine.find_histogram_merges().unwrap();

        let listed: Vec<&String> = merges.iter().map(|m| &m.log_id).collect();
        assert_eq!(listed, [&logs[2], &logs[1], &logs[0]]);
        assert_eq!(merges[2].summary_entry_id, summaries[0]);
        assert_eq!(merges[2].source_entry_ids, [ids[0].clone(), ids[1].clone()]);
        assert_eq!(snapshot(), before);

        for found in &merges {
            engine.clone().undo(found.log_id.clone()).await.unwrap();
        }
        for id in ids.iter().chain([&untouched]) {
            assert!(holds(&open.memory, id));
        }
        assert!(engine.find_histogram_merges().unwrap().is_empty());
        open.memory.shutdown().await.unwrap();
    });
}

#[test]
fn does_not_list_merges_made_on_provider_vectors() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let open = open(provider_config(&path, topics(-0.01))).await;
        store_all(&open.memory, &SLOW).await;
        let engine = engine_for(&open, Summaries::default(), topics(-0.01));
        assert_eq!(cycle(&engine).await, 1.0);
        assert!(engine.find_histogram_merges().unwrap().is_empty());
        open.memory.shutdown().await.unwrap();
    });
}

/// Stores `notes`, strips their provenance and merges the first two.
async fn merge_unstamped(
    open: &Open,
    notes: &[&str],
    embed: EmbeddingFn,
) -> (Rc<MemoryConsolidationEngine>, String, Vec<String>) {
    let ids = store_all(&open.memory, notes).await;
    let handle = open.memory.get_consolidation_internals().sqlite_db.unwrap();
    for id in &ids {
        let params = vec![Value::from(id.as_str())];
        open.db
            .with(&handle, move |c| {
                sb_sqlite::run(
                    c,
                    "UPDATE memories SET value = json_remove(value, '$.embeddingProvenance') WHERE id = ?",
                    &params,
                )
                .map(drop)
            })
            .unwrap();
    }
    let engine = engine_for(open, Summaries::default(), embed);
    let members: Vec<&str> = ids.iter().map(String::as_str).collect();
    merge(&engine, &members, 0.9).await;
    for id in &ids {
        let rows = query(
            &open.db,
            &handle,
            "SELECT json_extract(value, '$.embeddingProvenance') AS p FROM memories WHERE id = ?",
            vec![Value::from(id.as_str())],
        );
        assert_eq!(rows[0].get("p"), Some(&Value::Null));
    }
    let log = texts(
        &query(
            &open.db,
            &handle,
            "SELECT id FROM consolidation_log WHERE status = 'completed'",
            Vec::new(),
        ),
        "id",
    )
    .remove(0);
    (engine, log, ids)
}

#[test]
fn lists_a_merge_whose_unstamped_sources_hold_histogram_vectors() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let open = open(memory_config(&path, DIMENSIONS)).await;
        let (engine, log, sources) = merge_unstamped(&open, &UNRELATED[..2], stand_in()).await;
        let merges = engine.find_histogram_merges().unwrap();
        assert_eq!(merges.len(), 1);
        assert_eq!(merges[0].log_id, log);
        assert_eq!(merges[0].source_entry_ids, sources);
        open.memory.shutdown().await.unwrap();
    });
}

#[test]
fn does_not_list_a_merge_whose_unstamped_sources_hold_provider_vectors() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let open = open(provider_config(&path, topics(-0.01))).await;
        let (engine, _, _) = merge_unstamped(&open, &SLOW, topics(-0.01)).await;
        assert!(engine.find_histogram_merges().unwrap().is_empty());
        open.memory.shutdown().await.unwrap();
    });
}

#[test]
fn agentdb_memory_initializes_and_indexes_vectors_without_hnswlib() {
    let dir = TempDir::new().unwrap();
    let path = dir.path();
    run(async move {
        let config = UnifiedMemoryConfig {
            max_entries_per_tier: MaxEntriesPerTier {
                working: 10.0,
                ephemeral: 10.0,
                persistent: 10.0,
            },
            cache_size: 10.0,
            ephemeral_ttl_ms: 60_000.0,
            ..memory_config(&path, 32)
        };
        let open = open(config).await;
        store_note(&open.memory, "Player health regenerates", &["hp"], None).await;
        store_note(&open.memory, "Enemy spawner wave timer", &["waves"], None).await;
        let store = open.memory.hnsw_store().unwrap();
        assert_eq!(store.count().unwrap().unwrap(), 2.0);
        let mut options = UnifiedMemoryQuery::default();
        options.base.limit = Some(1.0);
        let memory = open.memory.clone();
        let found = start(async move {
            memory
                .retrieve_semantic(&"Player health regenerates".into(), options)
                .await
        })
        .await
        .unwrap();
        assert_eq!(
            found[0].entry.borrow().base.content,
            JsString::from("Player health regenerates")
        );
        open.memory.shutdown().await.unwrap();
    });
}
