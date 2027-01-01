//! `src/rag/embeddings/embedding-cache.test.ts`. There are no cache statistics here: what they
//! showed is read from the inner provider's calls and the persisted file.

#![allow(clippy::unwrap_used)]

mod w4_ret2_emb;

use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_replay::TempDir;
use sb_retrieval::rag::embeddings::embedding_cache::{
    CachedEmbeddingProvider, CachedEmbeddingProviderOptions,
};
use sb_retrieval::rag::embeddings::embedding_cache_codec::decode_embedding_cache;
use sb_rt::start;
use w4_ret2_emb::{Inner, answer, embed, run};

fn inner() -> Rc<Inner> {
    Inner::new("test-provider", 128.0)
}

fn embedding_of(seed: usize, dims: usize) -> Vec<f64> {
    (0..dims).map(|i| (seed + i) as f64 / 1000.0).collect()
}

fn embedding(seed: usize) -> Vec<f64> {
    embedding_of(seed, 128)
}

fn provider(
    inner: &Rc<Inner>,
    max_cache_size: Option<f64>,
    persist_path: Option<&str>,
) -> Rc<CachedEmbeddingProvider> {
    Rc::new(CachedEmbeddingProvider::new(
        inner.clone(),
        CachedEmbeddingProviderOptions {
            max_cache_size,
            persist_path: persist_path.map(str::to_owned),
        },
    ))
}

fn cached(inner: &Rc<Inner>) -> Rc<CachedEmbeddingProvider> {
    provider(inner, Some(100.0), None)
}

async fn shutdown(provider: &Rc<CachedEmbeddingProvider>) {
    let provider = provider.clone();
    start(async move { provider.shutdown().await })
        .await
        .unwrap();
}

/// The number of entries of the file under `dir`.
fn persisted(dir: &str) -> usize {
    let bytes = fs::read(Path::new(dir).join("embedding-cache.bin")).unwrap();
    decode_embedding_cache(&bytes).unwrap().entries.len()
}

#[test]
fn exposes_the_inner_providers_name() {
    assert_eq!(cached(&inner()).name(), "test-provider");
}

#[test]
fn exposes_the_inner_providers_dimensions() {
    assert_eq!(cached(&inner()).dimensions(), 128.0);
}

#[test]
fn delegates_to_inner_provider_on_cache_miss() {
    run(async {
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);

        let result = embed(&cached(&inner), &["hello"]).await.unwrap();

        assert_eq!(*inner.calls.borrow(), [["hello"]]);
        assert_eq!(result.embeddings, [embedding(1)]);
        assert_eq!(result.usage.total_tokens, 5.0);
    });
}

#[test]
fn returns_cached_embedding_on_second_call_cache_hit() {
    run(async {
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);
        let cached = cached(&inner);

        embed(&cached, &["hello"]).await.unwrap();
        let result = embed(&cached, &["hello"]).await.unwrap();

        assert_eq!(inner.count(), 1);
        assert_eq!(result.embeddings[0], embedding(1));
        assert_eq!(result.usage.total_tokens, 0.0);
    });
}

#[test]
fn only_fetches_uncached_texts_when_some_are_already_cached() {
    run(async {
        let inner = inner();
        let cached = cached(&inner);
        inner.answer(vec![embedding(1), embedding(2)], 10.0);
        embed(&cached, &["hello", "world"]).await.unwrap();

        inner.answer(vec![embedding(3)], 3.0);
        let result = embed(&cached, &["hello", "foo", "world"]).await.unwrap();

        assert_eq!(inner.count(), 2);
        assert_eq!(inner.calls.borrow()[1], ["foo"]);
        assert_eq!(result.embeddings[0], embedding(1));
        assert_eq!(result.embeddings[1], embedding(3));
        assert_eq!(result.embeddings[2], embedding(2));
    });
}

#[test]
fn returns_empty_result_for_empty_input_without_calling_inner_provider() {
    run(async {
        let inner = inner();
        let result = embed(&cached(&inner), &[]).await.unwrap();

        assert_eq!(inner.count(), 0);
        assert!(result.embeddings.is_empty());
        assert_eq!(result.usage.total_tokens, 0.0);
    });
}

#[test]
fn evicts_oldest_entries_when_cache_exceeds_maxcachesize() {
    run(async {
        let inner = inner();
        let small = provider(&inner, Some(3.0), None);
        for i in 0..3 {
            inner.answer(vec![embedding(i)], 1.0);
            embed(&small, &[&format!("text-{i}")]).await.unwrap();
        }

        inner.answer(vec![embedding(99)], 1.0);
        embed(&small, &["text-new"]).await.unwrap();
        assert_eq!(inner.count(), 4);

        inner.answer(vec![embedding(0)], 1.0);
        embed(&small, &["text-0"]).await.unwrap();
        assert_eq!(inner.count(), 5);
    });
}

#[test]
fn tracks_hits_and_misses_in_cache_stats() {
    run(async {
        let temp = TempDir::new().unwrap();
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);
        let cached = provider(&inner, Some(100.0), Some(&temp.path()));

        let miss = embed(&cached, &["hello"]).await.unwrap();
        let first_hit = embed(&cached, &["hello"]).await.unwrap();
        let second_hit = embed(&cached, &["hello"]).await.unwrap();

        // One miss, two hits, one entry.
        assert_eq!(inner.count(), 1);
        assert_eq!(miss.usage.total_tokens, 5.0);
        assert_eq!(first_hit.usage.total_tokens, 0.0);
        assert_eq!(second_hit.usage.total_tokens, 0.0);
        shutdown(&cached).await;
        assert_eq!(persisted(&temp.path()), 1);

        // The size limit is 100: 99 more texts leave the first one held, and no more.
        for i in 0..99 {
            inner.answer(vec![embedding(i + 2)], 1.0);
            embed(&cached, &[&format!("more-{i}")]).await.unwrap();
        }
        embed(&cached, &["hello"]).await.unwrap();
        assert_eq!(inner.count(), 100);
        inner.answer(vec![embedding(500)], 1.0);
        embed(&cached, &["one-too-many"]).await.unwrap();
        shutdown(&cached).await;
        assert_eq!(persisted(&temp.path()), 100);
    });
}

#[test]
fn marks_cache_as_dirty_after_fetching_new_embeddings() {
    run(async {
        let temp = TempDir::new().unwrap();
        let file = Path::new(&temp.path()).join("embedding-cache.bin");
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);
        let cached = provider(&inner, Some(100.0), Some(&temp.path()));

        // A clean cache is not written.
        shutdown(&cached).await;
        assert!(!file.exists());

        embed(&cached, &["hello"]).await.unwrap();
        shutdown(&cached).await;
        assert!(file.exists());
    });
}

#[test]
fn reports_persistpath_in_stats() {
    run(async {
        let temp = TempDir::new().unwrap();
        let dir = format!("{}/test-cache", temp.path());
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);
        let with_path = provider(&inner, None, Some(&dir));

        embed(&with_path, &["hello"]).await.unwrap();
        shutdown(&with_path).await;

        assert_eq!(persisted(&dir), 1);
    });
}

#[test]
fn reports_undefined_persistpath_when_none_set() {
    run(async {
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);
        let cached = cached(&inner);

        embed(&cached, &["hello"]).await.unwrap();
        shutdown(&cached).await;

        // With no path there is no file, here least of all.
        assert!(!Path::new("embedding-cache.bin").exists());
    });
}

#[test]
fn produces_different_cache_keys_for_different_provider_names() {
    run(async {
        let (inner1, inner2) = (
            Inner::new("provider-a", 128.0),
            Inner::new("provider-b", 128.0),
        );
        let (cached1, cached2) = (cached(&inner1), cached(&inner2));
        inner1.answer(vec![embedding(1)], 10.0);
        inner2.answer(vec![embedding(2)], 10.0);

        embed(&cached1, &["same text"]).await.unwrap();
        embed(&cached2, &["same text"]).await.unwrap();

        assert_eq!(inner1.count(), 1);
        assert_eq!(inner2.count(), 1);
    });
}

#[test]
fn produces_different_cache_keys_for_different_dimensions() {
    run(async {
        let (inner1, inner2) = (
            Inner::new("test-provider", 128.0),
            Inner::new("test-provider", 256.0),
        );
        let (cached1, cached2) = (cached(&inner1), cached(&inner2));
        inner1.answer(vec![embedding(1)], 10.0);
        inner2.answer(vec![embedding_of(2, 256)], 10.0);

        embed(&cached1, &["same text"]).await.unwrap();
        embed(&cached2, &["same text"]).await.unwrap();

        assert_eq!(inner1.count(), 1);
        assert_eq!(inner2.count(), 1);
    });
}

#[test]
fn handles_batch_of_all_miss_texts_correctly() {
    run(async {
        let inner = inner();
        let embs = vec![embedding(1), embedding(2), embedding(3)];
        inner.answer(embs.clone(), 15.0);

        let result = embed(&cached(&inner), &["a", "b", "c"]).await.unwrap();

        assert_eq!(result.embeddings, embs);
        assert_eq!(result.usage.total_tokens, 15.0);
    });
}

#[test]
fn handles_batch_of_all_hit_texts_no_inner_provider_call() {
    run(async {
        let inner = inner();
        inner.answer(vec![embedding(1), embedding(2)], 10.0);
        let cached = cached(&inner);

        embed(&cached, &["x", "y"]).await.unwrap();
        inner.calls.borrow_mut().clear();

        let result = embed(&cached, &["x", "y"]).await.unwrap();

        assert_eq!(inner.count(), 0);
        assert_eq!(result.embeddings.len(), 2);
        assert_eq!(result.usage.total_tokens, 0.0);
    });
}

#[test]
fn a_hit_is_not_evicted_by_a_miss_in_the_same_embed_call_audited_2026_09_02() {
    run(async {
        // A 5-entry cache in LRU order A..E, so A and B sit at the LRU front.
        let inner = inner();
        let small = provider(&inner, Some(5.0), None);
        for (i, text) in ["A", "B", "C", "D", "E"].into_iter().enumerate() {
            inner.answer(vec![embedding(i)], 1.0);
            embed(&small, &[text]).await.unwrap();
        }
        inner.calls.borrow_mut().clear();

        // Two hits (the oldest) and two misses, each of which evicts the LRU front.
        inner.answer(vec![embedding(88), embedding(89)], 2.0);
        let result = embed(&small, &["A", "B", "X", "Y"]).await.unwrap();

        assert_eq!(*inner.calls.borrow(), [["X", "Y"]]);
        assert_eq!(result.embeddings.len(), 4);
        for vector in &result.embeddings {
            assert_eq!(vector.len(), 128);
        }
        assert_eq!(result.embeddings[0], embedding(0));
        assert_eq!(result.embeddings[1], embedding(1));
        assert_eq!(result.embeddings[2], embedding(88));
        assert_eq!(result.embeddings[3], embedding(89));
    });
}

#[test]
fn throws_on_a_short_misaligned_provider_batch_instead_of_poisoning_the_cache() {
    run(async {
        // Two uncached texts, but the provider returns only one embedding.
        let inner = inner();
        inner.always.replace(Some(answer(vec![embedding(1)], 10.0)));
        let cached = cached(&inner);
        let refused = embed(&cached, &["alpha", "beta"]).await.unwrap_err();
        assert!(
            refused.message.contains("embeddings for 2 texts"),
            "{}",
            refused.message
        );

        // A retry with a well-behaved provider returns real vectors for both texts.
        inner
            .always
            .replace(Some(answer(vec![embedding(1), embedding(2)], 10.0)));
        let retried = embed(&cached, &["alpha", "beta"]).await.unwrap();
        assert_eq!(retried.embeddings, [embedding(1), embedding(2)]);
    });
}

/// The turns of the loop until `call` has settled.
async fn turns_of(call: impl Future<Output = ()> + 'static) -> u32 {
    let done = Rc::new(Cell::new(false));
    let settled = done.clone();
    let task = sb_rt::start(async move {
        call.await;
        settled.set(true);
    });
    let mut turns = 0;
    while !done.get() {
        sb_rt::set_immediate().await;
        turns += 1;
    }
    task.await;
    turns
}

#[test]
fn each_file_call_of_the_cache_is_awaited_from_the_system() {
    run(async {
        let dir = TempDir::new().unwrap();
        let inner = inner();
        inner.answer(vec![embedding(1)], 5.0);
        let first = provider(&inner, None, Some(&dir.path()));
        let (empty, kept) = (first.clone(), first.clone());
        // Neither form of the file is there: both are asked for.
        let looked = turns_of(async move { empty.initialize().await.unwrap() }).await;
        embed(&first, &["hello"]).await.unwrap();
        // The folder and the file.
        let saved = turns_of(async move { kept.shutdown().await.unwrap() }).await;
        let second = provider(&inner, None, Some(&dir.path()));
        let loaded = turns_of(async move { second.initialize().await.unwrap() }).await;
        assert_eq!((looked, saved, loaded), (2, 2, 1));
    });
}
