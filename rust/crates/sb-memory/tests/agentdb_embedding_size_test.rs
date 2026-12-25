//! `memory/unified/agentdb-embedding-size.test.ts`: the memory index and the vectors it is
//! searched with must have one size.
//!
//! The log is one for the process, so these run one at a time and read what follows their
//! own mark.

#![allow(clippy::unwrap_used)]

mod agentdb_memory_common;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard, PoisonError};

use agentdb_memory_common::*;
use sb_contracts::memory::unified::unified_memory_interface::{
    UnifiedMemoryConfig, UnifiedMemoryQuery,
};
use sb_js::JsString;
use sb_log::{get_log_ring_buffer, log};

const NOTES: [(&str, f64); 3] = [
    ("prefer SystemBase for ECS systems", 0.833),
    ("the build pipeline uses IL2CPP", 0.83),
    ("enemy spawner lives in the Combat module", 0.84),
];

/// The log from here on.
struct Logs {
    mark: String,
}

/// Held for the whole of every test.
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Logs {
    fn start() -> Logs {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if sb_log::get_logger().is_err() {
            let file = std::env::temp_dir().join(format!(
                "agentdb-embedding-size.{}.test.log",
                std::process::id()
            ));
            sb_log::create_logger("warn", file.to_str().unwrap()).unwrap();
        }
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mark = format!("test mark {n}");
        log!(Warn, mark.as_str());
        Logs { mark }
    }

    fn count(&self, level: sb_log::Level, pattern: &str) -> usize {
        let entries = get_log_ring_buffer();
        let from = entries
            .iter()
            .position(|e| e.message.to_string_lossy() == self.mark)
            .expect("the mark is still in the ring");
        entries[from..]
            .iter()
            .filter(|e| e.level == level && e.message.to_string_lossy().contains(pattern))
            .count()
    }

    fn search_failures(&self) -> usize {
        self.count(sb_log::Level::Error, "Search failed")
    }

    fn warnings(&self, pattern: &str) -> usize {
        self.count(sb_log::Level::Warn, pattern)
    }
}

fn memory_config(path: &str, dimensions: f64) -> UnifiedMemoryConfig {
    let mut config = config(path, dimensions, [20.0, 20.0, 20.0], false, 60_000.0);
    config.cache_size = 10.0;
    config
}

/// A provider-style vector (signed components, unit length) of `size` for `text`.
fn provider_vector(text: &JsString, size: usize) -> Vec<f64> {
    let mut vector = vec![0.0; size];
    for (i, unit) in text.units().iter().enumerate() {
        vector[i % size] += (f64::from(*unit) * (i + 1) as f64).sin();
    }
    let norm = vector.iter().fold(0.0, |a, x| a + x * x).sqrt();
    let norm = if norm == 0.0 { 1.0 } else { norm };
    vector.iter().map(|x| x / norm).collect()
}

fn embed(text: &str, size: usize) -> Vec<f64> {
    provider_vector(&text.into(), size)
}

fn with_embedding(vector: Vec<f64>) -> UnifiedMemoryQuery {
    let mut query = limit(5.0);
    query.embedding = Some(vector);
    query
}

async fn add_notes(memory: &Mem) {
    for (note, score) in NOTES {
        memory.note(note, &[], PERSISTENT, score).await;
    }
}

/// `vi.waitFor(.., { timeout: 5_000 })`.
async fn wait_for(mut holds: impl FnMut() -> bool) {
    for _ in 0..500 {
        if holds() {
            return;
        }
        sb_rt::sleep(10.0).await;
    }
    assert!(holds(), "not within 5 s");
}

fn store_dimensions(memory: &Mem) -> f64 {
    memory.hnsw_store().unwrap().dimensions().unwrap()
}

fn configured_dimensions(memory: &Mem) -> f64 {
    let stats = memory.hnsw_store().unwrap().hnsw_stats().unwrap().unwrap();
    match stats.config.get("dimensions") {
        Some(sb_js::json::Value::Number(n)) => *n,
        other => panic!("dimensions: {other:?}"),
    }
}

#[test]
fn a_provider_less_memory_given_another_sizes_query_vector_serves_the_search_and_warns_once() {
    let _alone = alone();
    run(async {
        let logs = Logs::start();
        let dir = TempDir::new();
        let memory = Mem::new(memory_config(&dir.join("agent"), 16.0));
        let searches = spy_on_search(&memory);
        assert!(memory.initialize().await.is_ok());
        add_notes(&memory).await;

        let query_vector = embed("SystemBase ECS", 8);
        for _ in 0..3 {
            let hits = memory
                .semantic("SystemBase ECS", with_embedding(query_vector.clone()))
                .await;
            assert!(contents(&hits).contains(&NOTES[0].0.to_owned()));
        }

        assert_eq!(logs.search_failures(), 0);
        assert_eq!(searches.failures.get(), 0);
        assert_eq!(logs.warnings("Ignoring caller-supplied query vector"), 1);
        memory.close().await;
    });
}

#[test]
fn a_provider_less_memory_never_compares_a_same_size_provider_vector() {
    let _alone = alone();
    run(async {
        let _logs = Logs::start();
        let dir = TempDir::new();
        let memory = Mem::new(memory_config(&dir.join("agent"), 8.0));
        let searches = spy_on_search(&memory);
        assert!(memory.initialize().await.is_ok());
        add_notes(&memory).await;
        searches.queries.borrow_mut().clear();

        let query_vector = embed("SystemBase ECS", 8);
        memory
            .semantic("SystemBase ECS", with_embedding(query_vector.clone()))
            .await;

        let queries = searches.queries.borrow().clone();
        assert!(!queries.is_empty());
        assert_ne!(queries[0], query_vector);
        // The memory's own (histogram) embedding of the query text.
        assert!(queries[0].iter().all(|x| *x >= 0.0));
        memory.close().await;
    });
}

#[test]
fn rebuilds_the_index_once_for_the_new_size_and_searches_it() {
    let _alone = alone();
    run(async {
        let logs = Logs::start();
        let dir = TempDir::new();
        let size = Rc::new(Cell::new(8));
        let now = size.clone();
        let mut config = memory_config(&dir.join("main"), 8.0);
        config.embedding_provider = provider(move |text| Ok(provider_vector(&text, now.get())));
        config.embedding_provider_id = Some("smoke:model:8d".to_owned());
        let memory = Mem::new(config);
        let searches = spy_on_search(&memory);
        assert!(memory.initialize().await.is_ok());
        add_notes(&memory).await;
        let store = memory.hnsw_store().unwrap();
        assert_eq!(memory.indexed(), 3.0);

        size.set(4);
        // The first search after the change must not fail; it may be served by text.
        memory.semantic("SystemBase ECS systems", limit(5.0)).await;

        wait_for(|| configured_dimensions(&memory) == 4.0 && memory.indexed() == 3.0).await;
        // Rebuilt in place: holders of the store keep a live index.
        let after = memory.hnsw_store().unwrap();
        assert!(std::ptr::addr_eq(Rc::as_ptr(&store), Rc::as_ptr(&after)));

        searches.queries.borrow_mut().clear();
        for _ in 0..3 {
            let hits = memory.semantic("SystemBase ECS systems", limit(5.0)).await;
            assert!(contents(&hits).contains(&NOTES[0].0.to_owned()));
        }
        assert_eq!(searches.queries.borrow().len(), 3);
        for vector in searches.queries.borrow().iter() {
            assert_eq!(vector.len(), 4);
        }

        memory
            .note(
                "audio mixer groups are in Assets/Audio",
                &[],
                PERSISTENT,
                0.838,
            )
            .await;
        assert_eq!(memory.indexed(), 4.0);

        assert_eq!(logs.search_failures(), 0);
        assert_eq!(searches.failures.get(), 0);
        assert_eq!(logs.warnings("Embedding size changed"), 1);
        memory.close().await;
    });
}

fn four_wide(path: &str) -> UnifiedMemoryConfig {
    // Declared 8, real 4.
    let mut config = memory_config(path, 8.0);
    config.embedding_provider = provider(|text| Ok(provider_vector(&text, 4)));
    config.embedding_provider_id = Some("custom:model:8d".to_owned());
    config
}

#[test]
fn adopts_the_providers_real_size_when_it_differs_from_the_declared_one() {
    let _alone = alone();
    run(async {
        let dir = TempDir::new();
        let memory = Mem::new(four_wide(&dir.join("main")));
        let searches = spy_on_search(&memory);
        let logs = Logs::start();
        assert!(memory.initialize().await.is_ok());

        add_notes(&memory).await;
        wait_for(|| configured_dimensions(&memory) == 4.0 && memory.indexed() == 3.0).await;

        let hits = memory.semantic("enemy spawner Combat", limit(5.0)).await;
        assert!(contents(&hits).contains(&NOTES[2].0.to_owned()));
        assert_eq!(logs.search_failures(), 0);
        assert_eq!(searches.failures.get(), 0);
        assert_eq!(logs.warnings("Embedding size changed"), 1);
        assert_eq!(
            logs.warnings("Skipping entry with mismatched dimensions"),
            0
        );
        memory.close().await;
    });
}

#[test]
fn recall_with_the_orchestrators_vectors_adopts_the_size_instead_of_discarding_them() {
    let _alone = alone();
    run(async {
        let logs = Logs::start();
        let dir = TempDir::new();
        let memory = Mem::new(four_wide(&dir.join("main")));
        let searches = spy_on_search(&memory);
        assert!(memory.initialize().await.is_ok());

        let query = "IL2CPP build pipeline";
        memory
            .semantic(query, with_embedding(embed(query, 4)))
            .await;
        memory.note(NOTES[1].0, &[], PERSISTENT, NOTES[1].1).await;
        wait_for(|| store_dimensions(&memory) == 4.0).await;
        wait_for(|| memory.indexed() == 1.0).await;

        searches.queries.borrow_mut().clear();
        let hits = memory
            .semantic(query, with_embedding(embed(query, 4)))
            .await;
        assert!(contents(&hits).contains(&NOTES[1].0.to_owned()));
        assert_eq!(searches.queries.borrow().len(), 1);

        assert_eq!(logs.warnings("Embedding size changed"), 1);
        assert_eq!(logs.warnings("Ignoring caller-supplied query vector"), 0);
        assert_eq!(logs.search_failures(), 0);
        assert_eq!(searches.failures.get(), 0);
        memory.close().await;
    });
}

#[test]
fn a_restart_with_another_size_serves_the_old_entries_and_re_embeds_them() {
    let _alone = alone();
    run(async {
        let dir = TempDir::new();
        let path = dir.join("main");
        // Run 1: no provider, 16-wide histogram vectors.
        let first = Mem::open(memory_config(&path, 16.0)).await;
        add_notes(&first).await;
        first.close().await;

        // Run 2: a provider with 8-wide vectors.
        let mut config = memory_config(&path, 8.0);
        config.embedding_provider = provider(|text| Ok(provider_vector(&text, 8)));
        config.embedding_provider_id = Some("qwen:text-embedding-v3:8d".to_owned());
        let second = Mem::new(config);
        let searches = spy_on_search(&second);
        assert!(second.initialize().await.is_ok());
        let logs = Logs::start();

        let query = "IL2CPP build pipeline";
        let before = second.semantic(query, limit(5.0)).await;
        assert!(contents(&before).contains(&NOTES[1].0.to_owned()));

        second.re_embed().await;
        assert_eq!(configured_dimensions(&second), 8.0);
        assert_eq!(second.indexed(), 3.0);
        let after = second.semantic(query, limit(5.0)).await;
        assert!(contents(&after).contains(&NOTES[1].0.to_owned()));

        assert_eq!(logs.search_failures(), 0);
        assert_eq!(searches.failures.get(), 0);
        second.close().await;
    });
}
