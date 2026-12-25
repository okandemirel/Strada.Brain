//! `src/rag/hnsw/hnsw-performance.test.ts`. The index here is the exact one: it compares
//! every vector, so the original's bounds on the nodes its graph visits have no counterpart.
//! The benchmarks the original runs on request are `#[ignore]`d.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::time::Instant;

use sb_contracts::rag::types::VectorEntry;
use sb_replay::TempDir;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{HnswVectorStore, create_hnsw_vector_store};
use support::{Random, config, entry, n, run, text};

const DIMENSIONS: usize = 384;

async fn open(
    dir: &str,
    max_elements: usize,
    ef_construction: usize,
    ef_search: usize,
) -> HnswVectorStore {
    let settings = config(
        DIMENSIONS,
        &[
            ("maxElements", n(max_elements)),
            ("M", n(16)),
            ("efConstruction", n(ef_construction)),
            ("efSearch", n(ef_search)),
            ("metric", text("cosine")),
        ],
    );
    create_hnsw_vector_store(dir, &settings).await.unwrap()
}

fn item(prefix: &str, i: usize, vector: Vec<f64>) -> VectorEntry {
    entry(
        &format!("{prefix}-{i}"),
        &format!("/test/file{}.cs", i % 100),
        &format!("Content for entry {i}"),
        vector,
    )
}

fn benchmark(count: usize, insert_limit_ms: u128) {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let mut random = Random::new(1);
        let store = open(&dir, count + 1000, 200, 64).await;
        let entries = (0..count)
            .map(|i| item("bench", i, random.unit_vector(DIMENSIONS)))
            .collect();
        let started = Instant::now();
        store.upsert_batch(entries).await.unwrap();
        let insert = started.elapsed();

        let searches = count.min(100);
        let started = Instant::now();
        for _ in 0..searches {
            let query = random.unit_vector(DIMENSIONS);
            assert_eq!(store.search(&query, 10.0).unwrap().len(), 10);
        }
        let search = started.elapsed() / searches as u32;
        println!("{count} vectors: insert {insert:?}, search {search:?} on average");
        store.shutdown().await.unwrap();
        assert!(insert.as_millis() < insert_limit_ms, "{insert:?}");
    });
}

#[test]
#[ignore = "a benchmark, as in the original"]
fn should_handle_10k_vectors_efficiently() {
    benchmark(10_000, 30_000);
}

#[test]
#[ignore = "a benchmark, as in the original"]
fn should_handle_100k_vectors_efficiently() {
    benchmark(100_000, 180_000);
}

#[test]
#[ignore = "a benchmark, as in the original"]
fn should_handle_1m_vectors() {
    benchmark(1_000_000, 600_000);
}

#[test]
fn is_a_scan_when_efsearch_is_as_large_as_the_store_what_the_test_above_guards_against() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let mut random = Random::new(12345);
        let store = open(&dir, 2010, 100, 2000).await;
        let entries = (0..2000)
            .map(|i| item("w", i, random.unit_vector(DIMENSIONS)))
            .collect();
        store.upsert_batch(entries).await.unwrap();
        // Every vector is compared: all of them can be asked for.
        for _ in 0..3 {
            let query = random.unit_vector(DIMENSIONS);
            assert_eq!(store.search(&query, 2000.0).unwrap().len(), 2000);
        }
        store.shutdown().await.unwrap();
    });
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot: f64 = a.iter().zip(b).map(|(a, b)| a * b).sum();
    let norm = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>();
    let (na, nb) = (norm(a), norm(b));
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

#[test]
fn should_have_high_recall_compared_to_brute_force() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    run(async move {
        let (count, top_k, queries) = (1000, 10, 50);
        let mut random = Random::new(3);
        let store = open(&dir, count + 100, 200, 128).await;
        let vectors: Vec<Vec<f64>> = (0..count).map(|_| random.unit_vector(DIMENSIONS)).collect();
        let entries = vectors
            .iter()
            .enumerate()
            .map(|(i, v)| item("recall", i, v.clone()))
            .collect();
        store.upsert_batch(entries).await.unwrap();

        let mut total = 0.0;
        for _ in 0..queries {
            let query = random.unit_vector(DIMENSIONS);
            let mut exact: Vec<(String, f64)> = vectors
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("recall-{i}"), cosine(&query, v)))
                .collect();
            exact.sort_by(|a, b| b.1.total_cmp(&a.1));
            exact.truncate(top_k);
            let found = store.search(&query, top_k as f64).unwrap();
            let matches = found
                .iter()
                .filter(|hit| exact.iter().any(|(id, _)| *id == hit.id))
                .count();
            total += matches as f64 / top_k as f64;
        }
        store.shutdown().await.unwrap();
        assert!(total / f64::from(queries) > 0.9);
    });
}
