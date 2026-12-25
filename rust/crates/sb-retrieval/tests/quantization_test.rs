//! `src/rag/hnsw/quantization.test.ts`. The quantized copies are left out; what is left of
//! them is what a store's statistics report: their type, and how many bytes they would take.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_replay::TempDir;
use sb_retrieval::rag::hnsw::hnsw_vector_store::create_hnsw_vector_store;
use support::{config, entry, run, text};

/// A sine wave for variety.
fn test_vector(dimensions: usize) -> Vec<f64> {
    (0..dimensions)
        .map(|i| f64::from(((i as f64 * 0.1).sin() * 2.0) as f32))
        .collect()
}

struct Copies {
    /// How many points have a copy's type reported.
    kind: String,
    ratio: f64,
    /// What the statistics add to the memory estimate for the copies.
    bytes: f64,
}

/// A store of `count` test vectors with copies of `kind`, beside the same store without.
fn copies(kind: &'static str, dimensions: usize, count: usize) -> Copies {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_string();
    let found = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = found.clone();
    run(async move {
        let mut usage = Vec::new();
        for quantization in ["none", kind] {
            let settings = config(dimensions, &[("quantization", text(quantization))]);
            let store = create_hnsw_vector_store(&format!("{dir}/{quantization}"), &settings)
                .await
                .unwrap();
            let entries = (0..count)
                .map(|i| entry(&format!("q{i}"), "/test/q.cs", "q", test_vector(dimensions)))
                .collect();
            store.upsert(entries).await.unwrap();
            usage.push(store.get_hnsw_stats().unwrap());
            store.shutdown().await.unwrap();
        }
        let stats = usage.pop().unwrap();
        let without = usage.pop().unwrap();
        let quantization = stats.quantization.unwrap();
        *out.borrow_mut() = Some(Copies {
            kind: quantization.kind.as_str().to_owned(),
            ratio: quantization.compression_ratio,
            bytes: stats.memory_usage_bytes - without.memory_usage_bytes,
        });
    });
    found.take().unwrap()
}

#[test]
fn should_quantize_and_reconstruct_vector_binary() {
    let found = copies("binary", 128, 1);
    assert_eq!(found.kind, "binary");
    assert_eq!(found.bytes, 16.0);
}

#[test]
fn should_achieve_32x_compression() {
    let found = copies("binary", 768, 1);
    assert_eq!(found.bytes, 96.0);
    assert_eq!(found.ratio, 32.0);
}

#[test]
fn should_quantize_and_reconstruct_vector_scalar() {
    let found = copies("scalar", 128, 1);
    assert_eq!(found.kind, "scalar");
    assert_eq!(found.bytes, 128.0);
}

#[test]
fn should_achieve_4x_compression() {
    let found = copies("scalar", 768, 1);
    assert_eq!(found.bytes, 768.0);
    assert_eq!(found.ratio, 4.0);
}

#[test]
fn should_quantize_batch_of_vectors() {
    let found = copies("scalar", 128, 10);
    assert_eq!(found.kind, "scalar");
    assert_eq!(found.bytes, 10.0 * 128.0);
}

#[test]
fn should_handle_binary_batch_quantization() {
    let found = copies("binary", 128, 10);
    assert_eq!(found.kind, "binary");
    assert_eq!(found.bytes, 10.0 * 16.0);
}
