//! The exact index at 100,000 vectors. Run by hand:
//! `cargo test --release -p sb-retrieval --test bench -- --ignored --nocapture`

// Test code may unwrap and print.
#![allow(clippy::unwrap_used, clippy::print_stdout)]

use std::time::Instant;

use sb_contracts::rag::types::VectorEntry;
use sb_js::json::{Object, Value};
use sb_replay::{TempDir, object};
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::hnsw::hnsw_vector_store::HnswVectorStore;

const COUNT: usize = 100_000;
const QUERIES: usize = 100;

fn vector(seed: usize, dimensions: usize) -> Vec<f64> {
    let mut state = (seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..dimensions)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 2001) as f64 / 1000.0 - 1.0
        })
        .collect()
}

fn entry(i: usize, dimensions: usize) -> VectorEntry {
    let id = format!("c{i}");
    VectorEntry {
        vector: vector(i, dimensions),
        chunk: chunk_from_value(&object([
            ("id", id.as_str().into()),
            ("filePath", format!("/p/f{}.cs", i / 20).as_str().into()),
            ("content", "class C { void Update() { } }".into()),
            ("kind", "class".into()),
        ])),
        id,
        added_at: 0.0,
        access_count: 0.0,
        last_accessed_at: None,
    }
}

fn run(dimensions: usize) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().to_string();
    sb_log::create_logger("error", &format!("{path}/bench.log")).unwrap();
    let mut config = Object::new();
    config.insert("dimensions", Value::Number(dimensions as f64));
    config.insert("maxElements", Value::Number(COUNT as f64));
    sb_rt::run(async move {
        let store_path = format!("{path}/store");
        let store = HnswVectorStore::new(&store_path, &config);
        store.initialize().await.unwrap();
        let entries: Vec<_> = (0..COUNT).map(|i| entry(i, dimensions)).collect();

        let started = Instant::now();
        store.upsert_batch(entries).await.unwrap();
        println!(
            "dimensions {dimensions}: add {COUNT} {:?}",
            started.elapsed()
        );

        let queries: Vec<_> = (0..QUERIES)
            .map(|i| vector(COUNT + i, dimensions))
            .collect();
        let mut times: Vec<f64> = queries
            .iter()
            .map(|q| {
                let started = Instant::now();
                assert_eq!(store.search(q, 10.0).unwrap().len(), 10);
                started.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "dimensions {dimensions}: search top 10, median {:.2} ms, p95 {:.2} ms, max {:.2} ms",
            times[QUERIES / 2],
            times[QUERIES * 95 / 100],
            times[QUERIES - 1]
        );

        let started = Instant::now();
        store.save_index(&store_path).await.unwrap();
        println!("dimensions {dimensions}: save {:?}", started.elapsed());
        println!(
            "dimensions {dimensions}: memory usage {} bytes",
            store.get_memory_usage().unwrap()
        );

        let again = HnswVectorStore::new(&store_path, &config);
        let started = Instant::now();
        again.initialize().await.unwrap();
        println!("dimensions {dimensions}: open {:?}", started.elapsed());
        assert_eq!(again.count(), COUNT as f64);
    })
    .unwrap();
}

#[test]
#[ignore = "a benchmark, run by hand in release"]
fn exact_index_at_100_000_vectors() {
    for dimensions in [384, 1536] {
        run(dimensions);
    }
}
