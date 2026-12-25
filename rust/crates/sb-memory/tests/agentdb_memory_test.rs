//! `memory/unified/agentdb-memory.test.ts`. Where the original stores with `storeNote` or
//! `storeConversation`, `store_entry` is given what those built.

#![allow(clippy::unwrap_used)]

mod agentdb_memory_common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use agentdb_memory_common::*;
use sb_contracts::AppError;
use sb_contracts::intelligence::strada_analyzer::StradaProjectAnalysis;
use sb_contracts::memory::memory_interface::{
    MemoryEntryType, RetrievalMode, RetrievalOptions, TextMode, TypeMode,
};
use sb_contracts::memory::unified::unified_memory_interface::{
    UnifiedMemoryConfig, UnifiedMemoryQuery,
};
use sb_js::json::{self, Object, Value};
use sb_log::set_sanitization_callback;
use sb_memory::memory::text_index::TextIndex;
use sb_memory::memory::unified::agentdb_memory::OpenStore;
use sb_memory::memory::unified::agentdb_tiering::AgentDbTieringContext;
use sb_memory::memory::unified::agentdb_time::{reset_now_fn, set_now_fn};
use sb_memory::memory::unified::agentdb_vector::{infer_provenance, is_hash_based_embedding};
use sb_memory::memory::unified::consolidation_engine::{
    ConsolidationEmitter, ConsolidationEngineOptions, ConsolidationLogger,
    MemoryConsolidationEngine, SummarizeResult, TextIndexContract,
};
use sb_memory::memory::unified::consolidation_types::{ConsolidationConfig, MemoryCluster};

const MARKER: &str = "re_embed_complete_v1";

/// Runs `body` on a memory of the standard config.
fn with_memory<F: Future<Output = ()> + 'static>(body: impl FnOnce(Mem, TempDir) -> F + 'static) {
    run(async {
        let dir = TempDir::new();
        let mem = Mem::open(standard(&dir.path())).await;
        let kept = mem.clone();
        body(mem, dir).await;
        kept.close().await;
    });
}

fn hash_of(mem: &Mem, id: &str) -> Vec<f64> {
    mem.held(id)
        .unwrap()
        .borrow()
        .base
        .embedding
        .clone()
        .unwrap()
}

/// A key shaped like a provider's, put together here so that none is in the source.
fn fake_key(rest: &str) -> String {
    ["sk", "-proj-", rest].concat()
}

const KEY_BODY: &str = "abc123DEF456ghi789JKL012mno345PQR678stu901VWX234";

fn content_of(entry: &sb_memory::memory::unified::agentdb_sqlite::EntryRef) -> String {
    entry.borrow().base.content.to_string_lossy()
}

// --- isHashBasedEmbedding ----------------------------------------------------------------

#[test]
fn detects_hash_based_embeddings() {
    let hash: Vec<f64> = (0..128).map(|i| f64::from(i + 1) / 128.0).collect();
    let magnitude = hash.iter().fold(0.0, |a, b| a + b * b).sqrt();
    let normalized: Vec<f64> = hash.iter().map(|v| v / magnitude).collect();
    assert!(is_hash_based_embedding(&normalized));
}

#[test]
fn does_not_flag_real_embeddings() {
    let real: Vec<f64> = (0..128)
        .map(|i| {
            let n = f64::from(i + 1);
            if i % 2 == 0 { 0.1 * n } else { -0.05 * n }
        })
        .collect();
    assert!(!is_hash_based_embedding(&real));
}

#[test]
fn handles_empty_array() {
    assert!(!is_hash_based_embedding(&[]));
}

#[test]
fn handles_single_element_array() {
    assert!(is_hash_based_embedding(&[0.5]));
}

#[test]
fn handles_a_missing_embedding() {
    // The function takes a slice; the caller that may have none is `infer_provenance`.
    assert_eq!(infer_provenance(None), None);
}

#[test]
fn detects_zero_vector_from_empty_content() {
    assert!(is_hash_based_embedding(&[0.0; 128]));
}

#[test]
fn detects_the_hash_fallback_of_a_stored_note() {
    with_memory(|mem, _dir| async move {
        let entry = mem
            .note(
                "Test content for hash detection",
                &["test"],
                PERSISTENT,
                0.831,
            )
            .await;
        let embedding = hash_of(&mem, &id_of(&entry));
        if !embedding.is_empty() {
            assert!(is_hash_based_embedding(&embedding));
        }
    });
}

#[test]
fn does_not_flag_a_single_negative_value() {
    let mut almost = [0.1; 128];
    almost[64] = -0.001;
    assert!(!is_hash_based_embedding(&almost));
}

// --- persistence failures and markers ----------------------------------------------------

#[test]
fn returns_an_error_and_rolls_back_hnsw_when_sqlite_persistence_fails() {
    with_memory(|mem, _dir| async move {
        mem.exec(
            "CREATE TRIGGER refuse BEFORE INSERT ON memories \
             BEGIN SELECT RAISE(ABORT, 'SQL write failed'); END",
        );
        let mut entry = note_entry("rollback target", &[], PERSISTENT, 0.5);
        entry.entry.tags = vec!["rollback".into()];
        let result = mem.store_entry(entry).await;
        assert!(result.unwrap_err().message.contains("SQL write failed"));
        assert_eq!(mem.indexed(), 0.0);
        assert_eq!(mem.held_count(), 0);
    });
}

#[test]
fn returns_false_for_a_marker_that_does_not_exist() {
    with_memory(|mem, _dir| async move {
        assert!(!mem.has_migration_marker("nonexistent_key").await);
    });
}

#[test]
fn sets_and_detects_a_marker() {
    with_memory(|mem, _dir| async move {
        mem.set_migration_marker("test_marker_v1", None).await;
        assert!(mem.has_migration_marker("test_marker_v1").await);
    });
}

fn object(members: &[(&str, f64)]) -> Object {
    let mut out = Object::new();
    for (name, value) in members {
        out.insert(*name, Value::Number(*value));
    }
    out
}

#[test]
fn setting_the_same_marker_twice_is_idempotent() {
    with_memory(|mem, _dir| async move {
        mem.set_migration_marker("idempotent_key", Some(object(&[("attempt", 1.0)])))
            .await;
        mem.set_migration_marker("idempotent_key", Some(object(&[("attempt", 2.0)])))
            .await;
        assert!(mem.has_migration_marker("idempotent_key").await);
    });
}

#[test]
fn stores_metadata_with_a_marker() {
    with_memory(|mem, _dir| async move {
        let metadata = object(&[("migrated", 10.0), ("total", 15.0), ("skipped", 5.0)]);
        mem.set_migration_marker("meta_key", Some(metadata)).await;
        assert!(mem.has_migration_marker("meta_key").await);
    });
}

#[test]
fn handles_a_marker_without_metadata() {
    with_memory(|mem, _dir| async move {
        mem.set_migration_marker("no_meta", None).await;
        assert!(mem.has_migration_marker("no_meta").await);
    });
}

#[test]
fn distinguishes_between_marker_keys() {
    with_memory(|mem, _dir| async move {
        mem.set_migration_marker("key_a", None).await;
        assert!(mem.has_migration_marker("key_a").await);
        assert!(!mem.has_migration_marker("key_b").await);
    });
}

// --- restarts ----------------------------------------------------------------------------

#[test]
fn rebuilds_persisted_hnsw_state_when_reopened_with_a_larger_capacity() {
    run(async {
        let dir = TempDir::new();
        let small = config(&dir.path(), 128.0, [0.0, 0.0, 1.0], true, 60_000.0);
        let first = Mem::open(small).await;
        first.note("Seed note", &["seed"], PERSISTENT, 0.809).await;
        first.close().await;

        let large = config(&dir.path(), 128.0, [10.0, 10.0, 10.0], true, 60_000.0);
        let reopened = Mem::open(large).await;
        reopened
            .note("Follow-up note", &["follow-up"], PERSISTENT, 0.814)
            .await;
        let stats = reopened.get_stats().unwrap();
        assert_eq!(stats.base.total_entries, 2.0);
        assert_eq!(stats.hnsw_stats.current_count, 2.0);
        reopened.close().await;
    });
}

fn untiered(path: &str, dimensions: f64) -> UnifiedMemoryConfig {
    config(path, dimensions, [10.0, 50.0, 100.0], false, 60_000.0)
}

#[test]
fn discards_the_persisted_index_and_reloads_every_row_on_a_dimension_change() {
    run(async {
        let dir = TempDir::new();
        let first = Mem::open(untiered(&dir.path(), 8.0)).await;
        first
            .note("First note about the player", &["a"], PERSISTENT, 0.827)
            .await;
        first
            .note("Second note about the enemy", &["b"], PERSISTENT, 0.827)
            .await;
        first.close().await;

        let reopened = Mem::new(untiered(&dir.path(), 4.0));
        assert!(reopened.initialize().await.is_ok());
        assert_eq!(reopened.held_count(), 2);
        reopened
            .note("Third note at four dimensions", &["c"], PERSISTENT, 0.829)
            .await;
        assert_eq!(reopened.held_count(), 3);
        reopened.close().await;
    });
}

#[test]
fn closes_the_sqlite_handle_when_initialize_fails() {
    run(async {
        let dir = TempDir::new();
        let failing = Mem::new(untiered(&dir.path(), 8.0));
        let open: OpenStore =
            Rc::new(|_, _| Box::pin(std::future::ready(Err(AppError::new("boom")))));
        failing.set_store_opener(open);
        assert!(failing.initialize().await.is_err());
        assert!(failing.get_consolidation_internals().sqlite_db.is_none());
    });
}

/// Says nothing.
struct Quiet;

impl ConsolidationLogger for Quiet {
    fn log(&self, _level: sb_log::Level, _message: &str, _meta: Object) {}
}

impl ConsolidationEmitter for Quiet {
    fn emit(&self, _event: &str, _payload: Object) {}
}

#[test]
fn loads_only_the_summary_not_the_soft_deleted_originals() {
    run(async {
        let dir = TempDir::new();
        let config = untiered(&dir.path(), 128.0);
        let first = Mem::open(config.clone()).await;
        let mut members = Vec::new();
        for (content, score) in [
            ("Player health regenerates slowly", 0.832),
            ("Player health regenerates over time", 0.835),
            ("Health regen for the player is slow", 0.835),
        ] {
            members.push(id_of(
                &first.note(content, &["hp"], PERSISTENT, score).await,
            ));
        }

        let internals = first.get_consolidation_internals();
        let engine = MemoryConsolidationEngine::new(ConsolidationEngineOptions {
            db: first.db.clone(),
            sqlite_db: internals.sqlite_db.unwrap(),
            entries: internals.entries.clone(),
            hnsw_store: internals.hnsw_store.unwrap(),
            hnsw_write_mutex: Some(internals.hnsw_write_mutex),
            text_index: Some(
                internals.text_index as Rc<RefCell<TextIndex>> as Rc<dyn TextIndexContract>,
            ),
            config: ConsolidationConfig {
                enabled: true,
                idle_minutes: 5.0,
                threshold: 0.7,
                batch_size: 10.0,
                min_cluster_size: 2.0,
                max_depth: 3.0,
                model_tier: "fast".to_owned(),
                min_age_ms: 0.0,
            },
            generate_embedding: provider(|_| Ok(alternating(128, 0.1))).unwrap(),
            summarize_with_llm: Rc::new(|_| {
                Box::pin(std::future::ready(Ok(SummarizeResult {
                    summary: "Player health regenerates slowly".into(),
                    cost: 0.0,
                    model: "test".to_owned(),
                })))
            }),
            event_emitter: Rc::new(Quiet),
            logger: Rc::new(Quiet),
            exempt_domains: Vec::new(),
        })
        .unwrap();
        let tier = first.held(&members[0]).unwrap().borrow().state.tier.clone();
        engine
            .process_cluster(MemoryCluster {
                seed_id: members[0].clone(),
                member_ids: members.clone(),
                avg_similarity: 0.9,
                tier,
            })
            .await
            .unwrap();
        assert_eq!(first.held_count(), 1);
        first.close().await;

        let reopened = Mem::new(config);
        assert!(reopened.initialize().await.is_ok());
        let loaded: Vec<String> = reopened.all().iter().map(id_of).collect();
        assert_eq!(loaded.len(), 1);
        for id in &members {
            assert!(!loaded.contains(id));
        }
        reopened.close().await;
    });
}

// --- index health ------------------------------------------------------------------------

#[test]
fn reports_a_failed_integrity_check_as_an_issue_and_unhealthy() {
    with_memory(|mem, _dir| async move {
        assert!(mem.get_index_health().unwrap().is_healthy);
        AgentDbTieringContext::sqlite(&mem.memory)
            .sqlite_integrity_failed
            .set(Some(true));
        let health = mem.get_index_health().unwrap();
        assert!(!health.is_healthy);
        assert!(
            health
                .issues
                .iter()
                .any(|i| i.to_string_lossy().contains("integrity_check"))
        );
    });
}

#[test]
fn names_an_in_memory_fallback_store_as_degraded() {
    run(async {
        let dir = TempDir::new();
        std::fs::create_dir(dir.0.join("memory.db")).unwrap();
        let volatile = Mem::new(standard(&dir.path()));
        assert!(volatile.initialize().await.is_ok());
        // The fallback ran: the main database has no file.
        let databases = volatile.rows("PRAGMA database_list", Vec::new());
        let file = databases[0].get("file").and_then(Value::as_str).unwrap();
        assert_eq!(file.to_string_lossy(), "");

        let health = volatile.get_index_health().unwrap();
        assert!(!health.is_healthy);
        assert!(
            health
                .issues
                .iter()
                .any(|i| i.to_string_lossy().to_lowercase().contains("in-memory"))
        );
        // The adapter calls an unhealthy store with at most two issues "degraded".
        assert!(health.issues.len() <= 2);
        volatile.close().await;
    });
}

// --- tier moves --------------------------------------------------------------------------

fn stored_value(mem: &Mem, id: &str) -> Value {
    let rows = mem.rows(
        "SELECT value FROM memories WHERE id = ?",
        vec![Value::from(id)],
    );
    let text = rows[0]
        .get("value")
        .and_then(Value::as_str)
        .unwrap()
        .clone();
    json::parse(&text.to_string_lossy()).unwrap()
}

#[test]
fn clears_expires_at_when_demoting_ephemeral_to_persistent() {
    with_memory(|mem, _dir| async move {
        let content = "ephemeral note that will be demoted";
        let stored = mem.note(content, &["demote"], EPHEMERAL, 0.535).await;
        let id = id_of(&stored);
        let entry = mem.held(&id).unwrap();
        assert!(entry.borrow().state.expires_at.is_some());
        entry.borrow_mut().state.expires_at = Some(sb_rt::date_now() - 60_000.0);

        assert!(mem.demote_entry(&id, PERSISTENT).await.is_ok());
        assert_eq!(entry.borrow().state.tier, PERSISTENT);
        assert_eq!(entry.borrow().state.expires_at, None);

        let hits = mem.semantic(content, limit(5.0)).await;
        assert!(ids(&hits).contains(&id));

        let value = stored_value(&mem, &id);
        assert_eq!(value.as_object().unwrap().get("expiresAt"), None);
    });
}

#[test]
fn never_gives_a_persistent_origin_entry_a_ttl() {
    with_memory(|mem, _dir| async move {
        let stored = mem
            .note("user note kept forever", &["keep"], PERSISTENT, 0.822)
            .await;
        let id = id_of(&stored);
        let entry = mem.held(&id).unwrap();

        mem.promote_entry(&id, EPHEMERAL).await.unwrap();
        assert_eq!(entry.borrow().state.expires_at, None);
        mem.promote_entry(&id, WORKING).await.unwrap();
        mem.demote_entry(&id, EPHEMERAL).await.unwrap();
        assert_eq!(entry.borrow().state.expires_at, None);

        let later = sb_rt::date_now() + 25.0 * 3_600_000.0;
        set_now_fn(move || later);
        let cleaned = mem.cleanup_expired().await;
        reset_now_fn();
        cleaned.unwrap();
        assert!(mem.held(&id).is_some());

        let value = stored_value(&mem, &id);
        assert_eq!(
            value.as_object().unwrap().get("persistentOrigin"),
            Some(&Value::Bool(true))
        );
    });
}

#[test]
fn still_gives_a_working_entry_demoted_to_ephemeral_its_ttl() {
    with_memory(|mem, _dir| async move {
        let stored = mem
            .note("scratch working note", &["tmp"], WORKING, 0.32)
            .await;
        let id = id_of(&stored);
        mem.demote_entry(&id, EPHEMERAL).await.unwrap();
        assert!(mem.held(&id).unwrap().borrow().state.expires_at.is_some());
    });
}

#[test]
fn an_entry_that_trips_index_capacity_is_still_inserted_into_the_rebuilt_index() {
    run(async {
        let dir = TempDir::new();
        let mem = Mem::open(config(&dir.path(), 128.0, [0.0, 0.0, 3.0], false, 60_000.0)).await;
        mem.note("alpha one", &["a"], PERSISTENT, 0.809).await;
        mem.note("beta two", &["b"], PERSISTENT, 0.808).await;
        mem.note("gamma three", &["c"], PERSISTENT, 0.811).await;
        assert_eq!(mem.get_stats().unwrap().hnsw_stats.current_count, 3.0);

        let content = "important delta four: the entry that trips the HNSW capacity guard";
        let tripping = id_of(&mem.note(content, &["d"], PERSISTENT, 0.966).await);
        assert!(mem.held(&tripping).is_some());
        assert!(mem.hnsw_store().unwrap().has(&tripping));

        let hits = mem.semantic(content, limit(5.0)).await;
        assert!(ids(&hits).contains(&tripping));
        mem.close().await;
    });
}

// --- reEmbedHashEntries ------------------------------------------------------------------

#[test]
fn repairs_a_hash_vector_written_after_the_migration_marker_was_set() {
    run(async {
        let dir = TempDir::new();
        let outage = Rc::new(Cell::new(false));
        let calls = Rc::new(Cell::new(0));
        let mut config = untiered(&dir.path(), 128.0);
        let (down, count) = (outage.clone(), calls.clone());
        config.embedding_provider = provider(move |_| {
            count.set(count.get() + 1);
            if down.get() {
                return Err(AppError::new("429 rate limited"));
            }
            Ok(alternating(128, 0.05))
        });
        let mem = Mem::open(config).await;

        mem.re_embed().await;
        assert!(mem.has_migration_marker(MARKER).await);

        outage.set(true);
        let poisoned = id_of(
            &mem.note("written during the outage", &["outage"], PERSISTENT, 0.825)
                .await,
        );
        assert!(is_hash_based_embedding(&hash_of(&mem, &poisoned)));

        outage.set(false);
        let before = calls.get();
        let result = mem.re_embed().await;
        assert_eq!(result.hash_detected, 1.0);
        assert_eq!(result.migrated, 1.0);
        assert_eq!(result.total, 1.0);
        assert_eq!(calls.get(), before + 1);
        assert!(!is_hash_based_embedding(&hash_of(&mem, &poisoned)));
        mem.close().await;
    });
}

#[test]
fn returns_zeros_when_no_embedding_provider() {
    with_memory(|mem, _dir| async move {
        mem.note("Note to migrate", &["test"], PERSISTENT, 0.815)
            .await;
        let result = mem.re_embed().await;
        assert_eq!(result.migrated, 0.0);
        assert_eq!(result.total, 0.0);
        assert_eq!(result.skipped, 0.0);
    });
}

#[test]
fn sets_the_migration_marker_after_completion() {
    run(async {
        let dir = TempDir::new();
        let mut config = standard(&dir.path());
        config.embedding_provider = provider(|_| Ok(alternating(128, 0.1)));
        let mem = Mem::open(config).await;
        mem.re_embed().await;
        assert!(mem.has_migration_marker(MARKER).await);
        mem.close().await;
    });
}

/// The config of the re-embedding cases that open the same directory twice.
fn lasting(path: &str) -> UnifiedMemoryConfig {
    config(path, 128.0, [10.0, 50.0, 100.0], true, 60_000.0)
}

/// Stores `notes` without a provider and closes.
async fn seed_without_provider(path: &str, notes: &[(&str, &str, f64)]) {
    let mem = Mem::open(lasting(path)).await;
    for (content, tag, score) in notes {
        mem.note(content, &[tag], PERSISTENT, *score).await;
    }
    mem.close().await;
}

/// A memory whose provider answers with a real vector and counts its calls.
async fn counted(path: &str) -> (Mem, Rc<Cell<usize>>) {
    let calls = Rc::new(Cell::new(0));
    let count = calls.clone();
    let mut config = lasting(path);
    config.embedding_provider = provider(move |_| {
        count.set(count.get() + 1);
        Ok(alternating(128, 0.05))
    });
    (Mem::open(config).await, calls)
}

#[test]
fn migrates_hash_based_entries_when_a_provider_is_available() {
    run(async {
        let dir = TempDir::new();
        seed_without_provider(
            &dir.path(),
            &[
                ("First note about TypeScript", "ts", 0.827),
                ("Second note about Python", "py", 0.824),
            ],
        )
        .await;
        let (mem, calls) = counted(&dir.path()).await;
        let result = mem.re_embed().await;
        assert!(result.total > 0.0);
        assert!(result.migrated > 0.0);
        assert!(calls.get() > 0);
        assert!(mem.has_migration_marker(MARKER).await);
        mem.close().await;
    });
}

#[test]
fn a_second_call_on_a_clean_store_calls_no_provider() {
    run(async {
        let dir = TempDir::new();
        let (mem, calls) = counted(&dir.path()).await;
        mem.note("real from the start", &["idem"], PERSISTENT, 0.819)
            .await;
        mem.re_embed().await;
        let after_first = calls.get();
        let second = mem.re_embed().await;
        assert_eq!(second.total, 1.0);
        assert_eq!(second.hash_detected, 0.0);
        assert_eq!(second.migrated, 0.0);
        assert_eq!(calls.get(), after_first);
        mem.close().await;
    });
}

#[test]
fn skips_entries_that_already_have_real_embeddings() {
    run(async {
        let dir = TempDir::new();
        let (mem, calls) = counted(&dir.path()).await;
        mem.note("Already real embedding", &["test"], PERSISTENT, 0.822)
            .await;
        let after_store = calls.get();
        let result = mem.re_embed().await;
        assert!(result.skipped >= 1.0);
        assert_eq!(calls.get(), after_store);
        mem.close().await;
    });
}

#[test]
fn handles_embedding_provider_failures_gracefully() {
    run(async {
        let dir = TempDir::new();
        seed_without_provider(
            &dir.path(),
            &[("Entry that will fail re-embed", "test", 0.829)],
        )
        .await;
        let mut config = lasting(&dir.path());
        config.embedding_provider = provider(|_| Err(AppError::new("Provider unavailable")));
        let mem = Mem::open(config).await;
        let result = mem.re_embed().await;
        assert_eq!(result.migrated, 0.0);
        assert!(result.skipped > 0.0);
        mem.close().await;
    });
}

#[test]
fn does_not_set_the_migration_marker_when_sqlite_persistence_fails() {
    run(async {
        let dir = TempDir::new();
        seed_without_provider(
            &dir.path(),
            &[("Entry that will fail to persist", "test", 0.831)],
        )
        .await;
        let (mem, _calls) = counted(&dir.path()).await;
        mem.exec(
            "CREATE TRIGGER full_insert BEFORE INSERT ON memories \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END; \
             CREATE TRIGGER full_update BEFORE UPDATE ON memories \
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        );
        let result = mem.re_embed().await;
        assert_eq!(result.migrated, 0.0);
        assert!(result.skipped > 0.0);
        assert!(!mem.has_migration_marker(MARKER).await);
        mem.close().await;
    });
}

// --- secret redaction on the write paths -------------------------------------------------

#[test]
fn redacts_api_keys_in_note_content_before_persisting() {
    with_memory(|mem, _dir| async move {
        let leaked = fake_key(KEY_BODY);
        let content = format!("Here is my API key: {leaked} — do not leak.");
        let stored = mem.note(&content, &[], PERSISTENT, 0.991).await;
        assert!(!content_of(&stored).contains(&leaked));
        assert!(content_of(&stored).contains("[REDACTED"));

        // `getById` read the entry the memory holds.
        let fetched = mem.held(&id_of(&stored)).unwrap();
        assert!(!content_of(&fetched).contains(&leaked));
        assert!(content_of(&fetched).contains("[REDACTED"));
    });
}

#[test]
fn redacts_secrets_in_conversation_messages() {
    with_memory(|mem, _dir| async move {
        let leaked = fake_key(KEY_BODY);
        let summary = format!("User leaked {leaked} while asking a question");
        let mut entry = conversation_entry("chat-sanitize-test", &summary, &[], WORKING, 0.392);
        entry
            .entry
            .metadata
            .insert("userMessage", format!("My key is {leaked}"));
        entry.entry.metadata.insert(
            "assistantMessage",
            format!("I noticed the key {leaked} — do not share it"),
        );
        let stored = mem.store_entry(entry).await.unwrap();

        assert!(!content_of(&stored).contains(&leaked));
        let held = stored.borrow();
        for name in ["userMessage", "assistantMessage"] {
            if let Some(text) = held.base.metadata.get(name).and_then(Value::as_str) {
                assert!(!text.to_string_lossy().contains(&leaked), "{name}");
            }
        }
    });
}

#[test]
fn does_not_modify_structural_fields_when_sanitizing() {
    with_memory(|mem, _dir| async move {
        let safe = "Just a safe note with no secrets.";
        let stored = mem.note(safe, &["tag1"], PERSISTENT, 0.833).await;
        assert_eq!(content_of(&stored), safe);
        assert_eq!(stored.borrow().state.tier, PERSISTENT);
        assert!(!id_of(&stored).is_empty());
    });
}

thread_local! {
    static REDACTIONS: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn sanitizes_content_exactly_once() {
    with_memory(|mem, _dir| async move {
        // Every redaction that found something reports itself, on the thread that did it.
        set_sanitization_callback(Some(std::sync::Arc::new(|_| {
            REDACTIONS.set(REDACTIONS.get() + 1);
        })));
        let leaked = fake_key("doubleCheckABC123DEF456ghi789JKL012mno345PQR678stu");
        let content = format!("secret={leaked}");
        let stored = mem.note(&content, &[], PERSISTENT, 0.865).await;
        assert!(!content_of(&stored).contains(&leaked));
        assert!(content_of(&stored).contains("[REDACTED"));
        // Only the content holds a secret: one redaction for the whole write.
        assert_eq!(REDACTIONS.get(), 1);
        set_sanitization_callback(None);
    });
}

// --- provenance and identity scope -------------------------------------------------------

const DIMS: usize = 16;

/// The provider of the provenance block, and the switch that takes it down.
fn provenance_config(path: &str, down: &Rc<Cell<bool>>) -> UnifiedMemoryConfig {
    let mut config = untiered(path, 16.0);
    let down = down.clone();
    config.embedding_provider = provider(move |text| {
        if down.get() {
            return Err(AppError::new("provider down"));
        }
        let length = text.len();
        let v: Vec<f64> = (0..DIMS)
            .map(|i| ((i + length) as f64).sin() * if i % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        let n = v.iter().fold(0.0, |s, x| s + x * x).sqrt();
        let n = if n == 0.0 { 1.0 } else { n };
        Ok(v.iter().map(|x| x / n).collect())
    });
    config.embedding_provider_id = Some("test-embedder".to_owned());
    config
}

fn with_provider<F: Future<Output = ()> + 'static>(
    body: impl FnOnce(Mem, Rc<Cell<bool>>, TempDir) -> F + 'static,
) {
    run(async {
        let dir = TempDir::new();
        let down = Rc::new(Cell::new(false));
        let mem = Mem::open(provenance_config(&dir.path(), &down)).await;
        let kept = mem.clone();
        body(mem, down, dir).await;
        kept.close().await;
    });
}

fn provenance_of_entry(
    entry: &sb_memory::memory::unified::agentdb_sqlite::EntryRef,
) -> Option<String> {
    entry.borrow().state.embedding_provenance.clone()
}

#[test]
fn a_histogram_vector_written_during_an_outage_never_lands_in_the_provider_index() {
    with_provider(|mem, down, _dir| async move {
        let good = mem
            .note("provider vector one", &["ok"], PERSISTENT, 0.819)
            .await;
        assert_eq!(provenance_of_entry(&good).as_deref(), Some("test-embedder"));
        assert_eq!(mem.indexed(), 1.0);

        down.set(true);
        let bad = mem
            .note(
                "histogram vector during outage",
                &["outage"],
                PERSISTENT,
                0.83,
            )
            .await;
        assert_eq!(provenance_of_entry(&bad).as_deref(), Some("histogram"));
        assert_eq!(mem.indexed(), 1.0);
        assert!(!mem.hnsw_store().unwrap().has(&id_of(&bad)));
        assert!(mem.held(&id_of(&bad)).is_some());
    });
}

fn chat_of(entry: &sb_memory::memory::unified::agentdb_sqlite::EntryRef) -> Option<String> {
    entry.borrow().base.chat_id.clone()
}

async fn two_chats(mem: &Mem) {
    for (chat, tag) in [("chat-A", "a"), ("chat-B", "b")] {
        mem.conversation(
            chat,
            "staging deploy pipeline failed",
            &[tag],
            EPHEMERAL,
            0.53,
        )
        .await;
    }
}

#[test]
fn a_provider_failure_retrieval_falls_back_to_text_and_honours_the_chat_filter() {
    with_provider(|mem, down, _dir| async move {
        two_chats(&mem).await;
        down.set(true);
        let mut query = limit(10.0);
        query.chat_id = Some("chat-B".to_owned());
        let hits = mem.semantic("staging deploy pipeline", query).await;
        assert_eq!(hits.len(), 1);
        assert_eq!(chat_of(&hits[0].entry).as_deref(), Some("chat-B"));
    });
}

fn kind_of(entry: &sb_memory::memory::unified::agentdb_sqlite::EntryRef) -> String {
    entry
        .borrow()
        .body
        .entry_type()
        .unwrap()
        .as_str()
        .to_owned()
}

fn scoped(chat_id: &str) -> UnifiedMemoryQuery {
    let mut query = limit(10.0);
    query.base.scope = chat_scope(chat_id);
    query
}

#[test]
fn retrieve_with_a_chat_scope_returns_only_that_chats_memories() {
    with_provider(|mem, _down, _dir| async move {
        two_chats(&mem).await;
        let mut entry = note_entry(
            "staging deploy pipeline for the project",
            &[],
            PERSISTENT,
            0.9,
        );
        entry.entry.body = sb_contracts::memory::memory_interface::MemoryEntryBody::Other(Some(
            "project".to_owned(),
        ));
        entry.entry.tags = Vec::new();
        entry.entry.importance = "high".into();
        entry.entry.project_id = Some("proj-1".to_owned());
        assert!(mem.store_entry(entry).await.is_ok());

        let query = "staging deploy pipeline";
        let text = |scope| {
            let mut options = RetrievalOptions {
                base: Default::default(),
                mode: RetrievalMode::Text(TextMode {
                    query: query.into(),
                    use_tf_idf: None,
                }),
            };
            options.base.limit = Some(10.0);
            options.base.scope = scope;
            options
        };
        let found = mem
            .retrieve(&query.into(), &text(chat_scope("chat-A")))
            .await
            .unwrap();
        let chats: Vec<_> = found.iter().map(|h| chat_of(&h.entry).unwrap()).collect();
        assert_eq!(chats, ["chat-A"]);
        assert!(found.iter().all(|h| kind_of(&h.entry) != "project"));

        let semantic = mem.semantic(query, scoped("chat-A")).await;
        let chats: Vec<_> = semantic
            .iter()
            .map(|h| chat_of(&h.entry).unwrap())
            .collect();
        assert_eq!(chats, ["chat-A"]);

        let project = sb_contracts::memory::memory_interface::MemoryScope {
            user_id: None,
            chat_id: None,
            project_id: Some("proj-1".to_owned()),
        };
        let by_project = mem
            .retrieve(&query.into(), &text(Some(project)))
            .await
            .unwrap();
        assert!(by_project.iter().any(|h| kind_of(&h.entry) == "project"));
    });
}

#[test]
fn provenance_and_identity_survive_a_reopen_and_gate_the_rebuilt_index() {
    with_provider(|mem, down, dir| async move {
        mem.note("provider vector survives", &["ok"], PERSISTENT, 0.824)
            .await;
        down.set(true);
        mem.note("histogram vector survives", &["outage"], PERSISTENT, 0.825)
            .await;
        mem.close().await;

        down.set(false);
        let reopened = Mem::open(provenance_config(&dir.path(), &down)).await;
        let mut found: Vec<String> = reopened
            .all()
            .iter()
            .map(|e| provenance_of_entry(e).unwrap())
            .collect();
        found.sort();
        assert_eq!(found, ["histogram", "test-embedder"]);
        assert_eq!(reopened.indexed(), 1.0);
        reopened.close().await;
    });
}

#[test]
fn a_note_with_an_owner_is_recalled_in_that_scope_only() {
    with_provider(|mem, _down, _dir| async move {
        let mut entry = note_entry(
            "staging deploy pipeline owned by chat A",
            &["n"],
            PERSISTENT,
            0.839,
        );
        entry.entry.chat_id = Some("chat-A".to_owned());
        let owned = mem.store_entry(entry).await.unwrap();
        let unowned = mem
            .note(
                "staging deploy pipeline owned by nobody",
                &["n"],
                PERSISTENT,
                0.839,
            )
            .await;
        assert_eq!(chat_of(&owned).as_deref(), Some("chat-A"));
        assert_eq!(chat_of(&unowned).as_deref(), Some("default"));

        let query = "staging deploy pipeline";
        let in_a = mem.semantic(query, scoped("chat-A")).await;
        assert_eq!(ids(&in_a), [id_of(&owned)]);
        let in_b = mem.semantic(query, scoped("chat-B")).await;
        assert!(ids(&in_b).is_empty());

        let mut unscoped = ids(&mem.semantic(query, limit(10.0)).await);
        unscoped.sort();
        let mut both = [id_of(&owned), id_of(&unowned)];
        both.sort();
        assert_eq!(unscoped, both);
    });
}

fn analysis(analyzed_at: f64, cs_file_count: f64) -> StradaProjectAnalysis {
    StradaProjectAnalysis {
        modules: Vec::new(),
        systems: Vec::new(),
        components: Vec::new(),
        services: Vec::new(),
        mediators: Vec::new(),
        controllers: Vec::new(),
        events: Vec::new(),
        dependencies: Vec::new(),
        asmdefs: Vec::new(),
        prefabs: Vec::new(),
        scenes: Vec::new(),
        cs_file_count,
        analyzed_file_count: cs_file_count,
        skipped_files: Vec::new(),
        analyzed_at,
    }
}

#[test]
fn cache_analysis_writes_a_shared_row_recalled_by_every_chat() {
    with_provider(|mem, _down, _dir| async move {
        let cached = mem
            .cache_analysis(analysis(sb_rt::date_now(), 1.0), "/some/project")
            .await;
        assert!(cached.is_ok());
        let rows: Vec<_> = mem
            .all()
            .into_iter()
            .filter(|e| kind_of(e) == "analysis")
            .collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].borrow().base.shared, Some(true));

        let query = "modules systems components";
        let mut options = RetrievalOptions {
            base: Default::default(),
            mode: RetrievalMode::Type(TypeMode {
                query: Some(query.into()),
            }),
        };
        options.base.types = Some(vec![MemoryEntryType::from("analysis")]);
        options.base.limit = Some(10.0);
        options.base.scope = chat_scope("chat-Z");
        let found = mem.retrieve(&query.into(), &options).await.unwrap();
        let kinds: Vec<_> = found.iter().map(|h| kind_of(&h.entry)).collect();
        assert_eq!(kinds, ["analysis"]);
    });
}
