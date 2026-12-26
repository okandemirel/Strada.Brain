//! `src/rag/embeddings/embedding-cache-codec.test.ts`.

#![allow(clippy::unwrap_used)]

mod w4_ret2_emb;

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use sb_js::json::stringify;
use sb_replay::{TempDir, object};
use sb_retrieval::rag::embeddings::embedding_cache::{
    CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
};
use sb_retrieval::rag::embeddings::embedding_cache_codec::{
    EmbeddingCacheEntry, EmbeddingCachePayload, decode_embedding_cache, encode_embedding_cache,
};
use sb_rt::start;
use w4_ret2_emb::{Inner, embed, list, num, run, text, vector};

const DIMENSIONS: usize = 8;

/// Irrational-looking values: float32 narrowing would show up as inequality.
fn embedding(seed: usize) -> Vec<f64> {
    (0..DIMENSIONS)
        .map(|i| ((seed * 31 + i * 7) as f64).sin() / 3.0)
        .collect()
}

fn entry(key: &str, embedding: Vec<f64>) -> EmbeddingCacheEntry {
    EmbeddingCacheEntry {
        key: key.to_owned(),
        embedding,
    }
}

fn payload() -> EmbeddingCachePayload {
    EmbeddingCachePayload {
        provider_name: "openai".to_owned(),
        dimensions: DIMENSIONS as f64,
        entries: vec![
            entry(&"a".repeat(64), embedding(1)),
            entry(&"b".repeat(64), embedding(2)),
        ],
    }
}

/// `StubProvider`, with the answer to two texts.
fn stub() -> Rc<Inner> {
    let inner = Inner::new("stub", DIMENSIONS as f64);
    inner.answer(vec![embedding(1), embedding(2)], 2.0);
    inner
}

fn open(inner: Rc<Inner>, dir: &str) -> Rc<CachedEmbeddingProvider> {
    Rc::new(CachedEmbeddingProvider::new(
        inner,
        CachedEmbeddingProviderOptions {
            max_cache_size: None,
            persist_path: Some(dir.to_owned()),
        },
    ))
}

async fn initialize(provider: &Rc<CachedEmbeddingProvider>) {
    let provider = provider.clone();
    start(async move { provider.initialize().await })
        .await
        .unwrap();
}

async fn shutdown(provider: &Rc<CachedEmbeddingProvider>) {
    let provider = provider.clone();
    start(async move { provider.shutdown().await })
        .await
        .unwrap();
}

fn file(dir: &str, name: &str) -> PathBuf {
    PathBuf::from(dir).join(name)
}

#[test]
fn round_trips_exactly_at_full_double_precision() {
    let payload = payload();
    let encoded = encode_embedding_cache(&payload).unwrap();
    assert_eq!(decode_embedding_cache(&encoded), Some(payload.clone()));

    // Guard the guard: the equality above would also hold under a lossy 4-byte format if every
    // value happened to be float32-representable.
    assert!(
        payload
            .entries
            .iter()
            .flat_map(|e| &e.embedding)
            .any(|&v| f64::from(v as f32) != v)
    );
}

#[test]
fn preserves_non_ascii_provider_names() {
    let encoded = encode_embedding_cache(&EmbeddingCachePayload {
        provider_name: "ollama-türkçe-模型".to_owned(),
        ..payload()
    })
    .unwrap();
    let decoded = decode_embedding_cache(&encoded).unwrap();
    // Byte length differs from character length here, which is exactly what a naive
    // length-in-characters header would get wrong.
    assert_eq!(decoded.provider_name, "ollama-türkçe-模型");
    assert_eq!(decoded.entries, payload().entries);
}

#[test]
fn rejects_a_foreign_or_truncated_file_instead_of_inventing_vectors() {
    let encoded = encode_embedding_cache(&payload()).unwrap();
    assert_eq!(decode_embedding_cache(b"not a cache file at all"), None);
    assert_eq!(decode_embedding_cache(&[]), None);
    assert_eq!(decode_embedding_cache(&encoded[..encoded.len() - 9]), None);

    // Right magic, wrong version.
    let mut wrong_version = encoded.clone();
    wrong_version[4..8].copy_from_slice(&99_u32.to_le_bytes());
    assert_eq!(decode_embedding_cache(&wrong_version), None);
}

#[test]
fn refuses_to_encode_a_row_of_the_wrong_width() {
    let refused = encode_embedding_cache(&EmbeddingCachePayload {
        entries: vec![entry("short", vec![1.0, 2.0, 3.0])],
        ..payload()
    })
    .unwrap_err();
    assert!(refused.to_string().contains("expected 8"), "{refused}");
}

#[test]
fn persists_to_the_binary_file_and_reloads_without_re_embedding() {
    run(async {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();

        let first = open(stub(), &dir);
        initialize(&first).await;
        embed(&first, &["alpha", "beta"]).await.unwrap();
        shutdown(&first).await;

        assert!(file(&dir, "embedding-cache.bin").exists());
        assert!(!file(&dir, "embedding-cache.json").exists());

        let inner = stub();
        let second = open(inner.clone(), &dir);
        initialize(&second).await;
        let result = embed(&second, &["alpha", "beta"]).await.unwrap();

        assert_eq!(inner.count(), 0);
        assert_eq!(result.embeddings, vec![embedding(1), embedding(2)]);
    });
}

#[test]
fn still_loads_a_cache_left_by_the_pre_binary_build() {
    run(async {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();
        // Exactly what the old shutdown() wrote.
        let legacy = object([
            ("version", num(1.0)),
            ("providerName", text("stub")),
            ("dimensions", num(DIMENSIONS as f64)),
            (
                "entries",
                list([object([
                    ("key", text("legacy-key")),
                    ("embedding", vector(&embedding(42))),
                ])]),
            ),
        ]);
        let written = stringify(&legacy).unwrap();
        fs::write(file(&dir, "embedding-cache.json"), written).unwrap();

        let provider = open(stub(), &dir);
        initialize(&provider).await;

        // The upgrade rewrites it in binary form, and leaves the JSON alone so a downgrade
        // still finds a usable cache.
        shutdown(&provider).await;
        assert!(file(&dir, "embedding-cache.bin").exists());
        assert!(file(&dir, "embedding-cache.json").exists());

        let bytes = fs::read(file(&dir, "embedding-cache.bin")).unwrap();
        let decoded = decode_embedding_cache(&bytes).unwrap();
        assert_eq!(decoded.entries, vec![entry("legacy-key", embedding(42))]);
    });
}

#[test]
fn discards_a_cache_written_by_a_different_provider() {
    run(async {
        let temp = TempDir::new().unwrap();
        let dir = temp.path().to_string();
        let foreign = encode_embedding_cache(&EmbeddingCachePayload {
            provider_name: "some-other-provider".to_owned(),
            dimensions: DIMENSIONS as f64,
            entries: vec![entry("k", embedding(1))],
        })
        .unwrap();
        fs::write(file(&dir, "embedding-cache.bin"), foreign).unwrap();

        let inner = Inner::new("stub", DIMENSIONS as f64);
        inner.answer(vec![embedding(2)], 1.0);
        let provider = open(inner, &dir);
        initialize(&provider).await;

        // What is held afterwards is what is written: the new entry and nothing of the file.
        embed(&provider, &["new"]).await.unwrap();
        shutdown(&provider).await;
        let bytes = fs::read(file(&dir, "embedding-cache.bin")).unwrap();
        let decoded = decode_embedding_cache(&bytes).unwrap();
        assert_eq!(decoded.provider_name, "stub");
        assert_eq!(decoded.entries.len(), 1);
        assert_ne!(decoded.entries[0].key, "k");
        assert_eq!(decoded.entries[0].embedding, embedding(2));
    });
}
