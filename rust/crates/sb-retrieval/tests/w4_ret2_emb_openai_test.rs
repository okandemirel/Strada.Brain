//! `src/rag/embeddings/openai-embeddings.test.ts`.

#![allow(clippy::unwrap_used)]

mod w4_ret2_emb;

use std::rc::Rc;

use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::json::Value;
use sb_replay::object;
use sb_retrieval::rag::embeddings::openai_embeddings::{
    OpenAIEmbeddingOptions, OpenAIEmbeddingProvider,
};
use sb_rt::use_virtual_time;
use w4_ret2_emb::{Reply, Scripted, embed, list, num, ok, run, status, vector};

fn embedding(dims: usize, seed: usize) -> Vec<f64> {
    (0..dims).map(|i| (seed + i) as f64 / 1000.0).collect()
}

/// A fake key, which looks like no provider's.
fn api_key() -> String {
    ["test", "-placeholder"].concat()
}

fn data(items: &[(&[f64], usize)], total_tokens: f64) -> Reply {
    ok(object([
        (
            "data",
            list(items.iter().map(|(embedding, index)| {
                object([
                    ("embedding", vector(embedding)),
                    ("index", num(*index as f64)),
                ])
            })),
        ),
        (
            "usage",
            object([
                ("prompt_tokens", num(total_tokens)),
                ("total_tokens", num(total_tokens)),
            ]),
        ),
    ]))
}

fn response(embeddings: &[Vec<f64>], total_tokens: f64) -> Reply {
    let items: Vec<(&[f64], usize)> = embeddings
        .iter()
        .enumerate()
        .map(|(i, v)| (v.as_slice(), i))
        .collect();
    data(&items, total_tokens)
}

fn make(options: OpenAIEmbeddingOptions, fetch: &Rc<Scripted>) -> Rc<OpenAIEmbeddingProvider> {
    Rc::new(OpenAIEmbeddingProvider::new(
        OpenAIEmbeddingOptions {
            api_key: api_key(),
            ..options
        },
        fetch.clone(),
    ))
}

fn default_provider(fetch: &Rc<Scripted>) -> Rc<OpenAIEmbeddingProvider> {
    make(OpenAIEmbeddingOptions::default(), fetch)
}

fn of(model: Option<&str>, dimensions: Option<f64>) -> Rc<OpenAIEmbeddingProvider> {
    make(
        OpenAIEmbeddingOptions {
            model: model.map(str::to_owned),
            dimensions,
            ..OpenAIEmbeddingOptions::default()
        },
        &Scripted::once([]),
    )
}

fn texts(count: usize, prefix: &str) -> Vec<String> {
    (0..count).map(|i| format!("{prefix}{i}")).collect()
}

fn input_length(fetch: &Scripted, call: usize) -> usize {
    match &fetch.calls.borrow()[call].member("input") {
        Value::Array(items) => items.len(),
        other => panic!("input is no list: {other:?}"),
    }
}

#[test]
fn uses_default_model_and_dimensions_when_none_are_supplied() {
    let provider = of(None, None);
    assert_eq!(provider.name(), "OpenAI:text-embedding-3-small");
    assert_eq!(provider.dimensions(), 1536.0);
}

#[test]
fn resolves_dimensions_from_the_known_models_map_for_text_embedding_3_large() {
    assert_eq!(
        of(Some("text-embedding-3-large"), None).dimensions(),
        3072.0
    );
}

#[test]
fn respects_an_explicit_dimensions_override() {
    assert_eq!(
        of(Some("text-embedding-3-small"), Some(512.0)).dimensions(),
        512.0
    );
}

#[test]
fn falls_back_to_1536_for_an_unknown_model() {
    assert_eq!(of(Some("custom-model-xyz"), None).dimensions(), 1536.0);
}

#[test]
fn returns_empty_embeddings_and_zero_tokens_for_empty_input() {
    run(async {
        let fetch = Scripted::once([]);
        let result = embed(&default_provider(&fetch), &[]).await.unwrap();
        assert!(result.embeddings.is_empty());
        assert_eq!(result.usage.total_tokens, 0.0);
        assert_eq!(fetch.count(), 0);
    });
}

#[test]
fn embeds_a_single_text_successfully() {
    run(async {
        let fetch = Scripted::once([response(&[embedding(1536, 1)], 7.0)]);

        let result = embed(&default_provider(&fetch), &["hello world"])
            .await
            .unwrap();

        assert_eq!(result.embeddings, [embedding(1536, 1)]);
        assert_eq!(result.usage.total_tokens, 7.0);
    });
}

#[test]
fn embeds_multiple_texts_within_a_single_batch() {
    run(async {
        let embeddings = [embedding(1536, 1), embedding(1536, 2)];
        let fetch = Scripted::once([response(&embeddings, 14.0)]);

        let result = embed(&default_provider(&fetch), &["foo", "bar"])
            .await
            .unwrap();

        assert_eq!(result.embeddings, embeddings);
        assert_eq!(result.usage.total_tokens, 14.0);
    });
}

#[test]
fn sends_correct_authorization_header_and_content_type() {
    run(async {
        let fetch = Scripted::once([response(&[embedding(1536, 1)], 10.0)]);

        embed(&default_provider(&fetch), &["test"]).await.unwrap();

        assert_eq!(fetch.count(), 1);
        assert_eq!(fetch.url(0), "https://api.openai.com/v1/embeddings");
        let calls = fetch.calls.borrow();
        assert_eq!(
            calls[0].header("Authorization"),
            Some(format!("Bearer {}", api_key()).as_str())
        );
        assert_eq!(calls[0].header("Content-Type"), Some("application/json"));
    });
}

#[test]
fn uses_a_custom_baseurl_when_provided() {
    run(async {
        let fetch = Scripted::once([response(&[embedding(1536, 1)], 10.0)]);
        let provider = make(
            OpenAIEmbeddingOptions {
                base_url: Some("https://my-proxy.example.com/v1".to_owned()),
                ..OpenAIEmbeddingOptions::default()
            },
            &fetch,
        );

        embed(&provider, &["test"]).await.unwrap();

        assert_eq!(fetch.url(0), "https://my-proxy.example.com/v1/embeddings");
    });
}

#[test]
fn splits_150_texts_into_two_batches_of_100_and_50() {
    run(async {
        let texts = texts(150, "text-");
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let first: Vec<_> = (0..100).map(|i| embedding(1536, i)).collect();
        let second: Vec<_> = (0..50).map(|i| embedding(1536, i + 100)).collect();
        let fetch = Scripted::once([response(&first, 500.0), response(&second, 250.0)]);

        let result = embed(&default_provider(&fetch), &texts).await.unwrap();

        assert_eq!(fetch.count(), 2);
        assert_eq!(result.embeddings.len(), 150);
        assert_eq!(result.usage.total_tokens, 750.0);
        assert_eq!(input_length(&fetch, 0), 100);
        assert_eq!(input_length(&fetch, 1), 50);
    });
}

#[test]
fn splits_exactly_200_texts_into_two_batches_of_100_each() {
    run(async {
        let texts = texts(200, "t");
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let batch: Vec<_> = (0..100).map(|i| embedding(1536, i)).collect();
        let fetch = Scripted::once([response(&batch, 100.0), response(&batch, 100.0)]);

        let result = embed(&default_provider(&fetch), &texts).await.unwrap();

        assert_eq!(fetch.count(), 2);
        assert_eq!(result.embeddings.len(), 200);
        assert_eq!(result.usage.total_tokens, 200.0);
    });
}

fn rate_limited() -> Reply {
    status(429.0, "rate limited")
}

#[test]
fn retries_on_http_429_and_succeeds_on_the_second_attempt() {
    run(async {
        use_virtual_time();
        let fetch = Scripted::once([rate_limited(), response(&[embedding(1536, 1)], 5.0)]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(fetch.count(), 2);
        assert_eq!(result.embeddings[0], embedding(1536, 1));
    });
}

#[test]
fn retries_on_http_429_and_succeeds_on_the_third_attempt() {
    run(async {
        use_virtual_time();
        let fetch = Scripted::once([
            rate_limited(),
            rate_limited(),
            response(&[embedding(1536, 1)], 5.0),
        ]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(fetch.count(), 3);
        assert_eq!(result.embeddings[0], embedding(1536, 1));
    });
}

#[test]
fn retries_on_http_500_and_succeeds_on_the_second_attempt() {
    run(async {
        use_virtual_time();
        let fetch = Scripted::once([
            status(500.0, "internal server error"),
            response(&[embedding(1536, 1)], 5.0),
        ]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(fetch.count(), 2);
        assert_eq!(result.embeddings[0], embedding(1536, 1));
    });
}

/// Embeds against an answer that never changes; what was thrown and the number of calls.
async fn refused(reply: Reply) -> (String, usize) {
    use_virtual_time();
    let fetch = Scripted::always(reply);
    let error = embed(&default_provider(&fetch), &["hello"])
        .await
        .unwrap_err();
    (error.message, fetch.count())
}

#[test]
fn throws_after_exhausting_all_retries_on_persistent_http_500() {
    run(async {
        let (message, calls) = refused(status(500.0, "internal server error")).await;
        assert!(message.contains("API error 500"), "{message}");
        // The first attempt and three retries.
        assert_eq!(calls, 4);
    });
}

#[test]
fn throws_after_exhausting_all_retries_on_persistent_http_429() {
    run(async {
        // An exhausted 429 is reported as rate-limited.
        let (message, calls) = refused(rate_limited()).await;
        assert!(
            message.to_lowercase().contains("rate-limited (http 429)"),
            "{message}"
        );
        assert_eq!(calls, 4);
    });
}

#[test]
fn throws_immediately_on_http_401_without_retrying() {
    run(async {
        let (message, calls) = refused(status(401.0, "unauthorized")).await;
        assert!(message.contains("API error 401"), "{message}");
        assert_eq!(calls, 1);
    });
}

#[test]
fn throws_immediately_on_http_400_without_retrying() {
    run(async {
        let (message, calls) = refused(status(400.0, "bad request")).await;
        assert!(message.contains("API error 400"), "{message}");
        assert_eq!(calls, 1);
    });
}

#[test]
fn preserves_input_order_even_when_the_api_returns_data_out_of_order() {
    run(async {
        let (first, second) = (embedding(1536, 1), embedding(1536, 2));
        // The items come in reverse index order.
        let fetch = Scripted::once([data(&[(&second, 1), (&first, 0)], 10.0)]);

        let result = embed(&default_provider(&fetch), &["first", "second"])
            .await
            .unwrap();

        assert_eq!(result.embeddings, [first, second]);
    });
}
