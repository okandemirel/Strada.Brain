//! `src/rag/embeddings/hash-embeddings.test.ts`.

#![allow(clippy::unwrap_used)]

mod w4_ret2_emb;

use std::rc::Rc;

use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::EmbeddingBatch;
use sb_retrieval::rag::embeddings::hash_embeddings::{
    DEFAULT_HASH_EMBEDDING_DIMENSIONS, HashEmbeddingOptions, HashEmbeddingProvider,
};
use w4_ret2_emb::{embed, run};

fn hashed(dimensions: Option<f64>) -> Rc<HashEmbeddingProvider> {
    Rc::new(HashEmbeddingProvider::new(HashEmbeddingOptions {
        dimensions,
    }))
}

async fn batch(provider: &Rc<HashEmbeddingProvider>, texts: &[&str]) -> EmbeddingBatch {
    embed(provider, texts).await.unwrap()
}

#[test]
fn is_deterministic_same_text_identical_vector() {
    run(async {
        let p = hashed(None);
        let a = batch(&p, &["the quick brown fox"]).await;
        let b = batch(&p, &["the quick brown fox"]).await;
        assert_eq!(a.embeddings.len(), 1);
        assert_eq!(a.embeddings, b.embeddings);
    });
}

#[test]
fn produces_vectors_of_the_configured_dimension() {
    run(async {
        let p = hashed(Some(64.0));
        assert_eq!(p.dimensions(), 64.0);
        let v = batch(&p, &["hello world"]).await;
        assert_eq!(v.embeddings[0].len(), 64);
    });
}

#[test]
fn defaults_to_default_hash_embedding_dimensions_and_guards_bad_dims() {
    for dimensions in [None, Some(0.0), Some(-5.0)] {
        assert_eq!(
            hashed(dimensions).dimensions(),
            DEFAULT_HASH_EMBEDDING_DIMENSIONS
        );
    }
}

#[test]
fn l2_normalizes_non_empty_text_norm_1() {
    run(async {
        let v = batch(&hashed(None), &["unity gameobject transform component"]).await;
        let norm = v.embeddings[0].iter().map(|x| x * x).sum::<f64>().sqrt();
        // `toBeCloseTo(1, 5)`.
        assert!((norm - 1.0).abs() < 5e-6, "{norm}");
    });
}

#[test]
fn returns_a_zero_vector_for_token_less_text() {
    run(async {
        let v = batch(&hashed(Some(16.0)), &["   !!!  "]).await;
        assert_eq!(v.embeddings[0], vec![0.0; 16]);
    });
}

#[test]
fn texts_sharing_tokens_are_more_similar_than_unrelated_texts() {
    run(async {
        let e = batch(
            &hashed(Some(512.0)),
            &[
                "player movement controller script",
                "player movement input handler",
                "database migration sql schema",
            ],
        )
        .await
        .embeddings;
        let cos = |x: &[f64], y: &[f64]| x.iter().zip(y).map(|(a, b)| a * b).sum::<f64>();
        assert!(cos(&e[0], &e[1]) > cos(&e[0], &e[2]));
    });
}

#[test]
fn reports_token_usage_and_model_name() {
    run(async {
        let result = batch(&hashed(None), &["one two three"]).await;
        assert_eq!(result.usage.total_tokens, 3.0);
        assert_eq!(result.model.as_deref(), Some("hash-fallback"));
    });
}
