//! `src/rag/hnsw/hnsw-exact-fallback.test.ts`: the exact index, which is the only one here.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::rag::types::VectorEntry;
use sb_replay::TempDir;
use sb_retrieval::rag::hnsw::hnsw_vector_store::{HnswVectorStore, create_hnsw_vector_store};
use support::{config, entry, n, run, text};

const DIMS: usize = 16;

fn vector(seed: f64) -> Vec<f64> {
    (0..DIMS)
        .map(|i| (seed * 13.0 + i as f64 * 3.1).sin())
        .collect()
}

fn numbered(ids: std::ops::Range<usize>) -> Vec<VectorEntry> {
    ids.map(|i| {
        let id = format!("c{i}");
        entry(&id, &format!("/t/{id}.cs"), &id, vector(i as f64))
    })
    .collect()
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
    dot(a, b) / (dot(a, a) * dot(b, b)).sqrt()
}

async fn open(dir: &str) -> HnswVectorStore {
    let settings = config(
        DIMS,
        &[
            ("maxElements", n(50)),
            ("M", n(8)),
            ("efConstruction", n(50)),
            ("efSearch", n(32)),
            ("metric", text("cosine")),
            ("quantization", text("none")),
        ],
    );
    create_hnsw_vector_store(dir, &settings).await.unwrap()
}

#[test]
fn answers_searches_exactly_with_the_opt_in() {
    run(async {
        let dir = TempDir::new().unwrap();
        let store = open(&dir.path()).await;
        store.upsert(numbered(0..30)).await.unwrap();
        let query = vector(7.5);
        let mut expected: Vec<(String, f64)> = (0..30)
            .map(|i| (format!("c{i}"), cosine(&query, &vector(i as f64))))
            .collect();
        expected.sort_by(|a, b| b.1.total_cmp(&a.1));

        let hits = store.search(&query, 5.0).unwrap();
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        let best: Vec<&str> = expected[..5].iter().map(|e| e.0.as_str()).collect();
        assert_eq!(ids, best);
        assert!((hits[0].score - expected[0].1).abs() < 5e-7);

        store.remove(vec![expected[0].0.clone()]).await.unwrap();
        assert_eq!(store.search(&query, 1.0).unwrap()[0].id, expected[1].0);
        let refused = store.upsert_batch(numbered(100..130)).await.unwrap_err();
        assert!(refused.to_string().contains("capacity"), "{refused}");
        store.shutdown().await.unwrap();
    });
}

#[test]
fn reopens_from_its_own_saved_files() {
    run(async {
        let dir = TempDir::new().unwrap();
        let store = open(&dir.path()).await;
        store.upsert(numbered(0..10)).await.unwrap();
        store.shutdown().await.unwrap();

        let reopened = open(&dir.path()).await;
        assert_eq!(reopened.count(), 10.0);
        assert_eq!(reopened.search(&vector(3.0), 1.0).unwrap()[0].id, "c3");
        reopened.shutdown().await.unwrap();
    });
}
