//! `src/rag/embeddings/ollama-embeddings.test.ts`.

#![allow(clippy::unwrap_used)]

mod w4_ret2_emb;

use std::rc::Rc;

use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_js::json::Value;
use sb_replay::object;
use sb_retrieval::rag::embeddings::ollama_embeddings::{
    OllamaEmbeddingOptions, OllamaEmbeddingProvider,
};
use w4_ret2_emb::{Reply, Scripted, embed, list, num, ok, run, status, text, vector};

fn embedding(dims: usize, seed: usize) -> Vec<f64> {
    (0..dims).map(|i| (seed + i) as f64 / 1000.0).collect()
}

/// The answer of `/api/embed`.
fn batch_response(embeddings: &[Vec<f64>], prompt_eval_count: Option<f64>) -> Reply {
    let mut body = object([("embeddings", list(embeddings.iter().map(|v| vector(v))))]);
    if let (Value::Object(members), Some(count)) = (&mut body, prompt_eval_count) {
        members.insert("prompt_eval_count", num(count));
    }
    ok(body)
}

/// The answer of `/api/embeddings`.
fn single_response(embedding: &[f64]) -> Reply {
    ok(object([("embedding", vector(embedding))]))
}

fn not_found() -> Reply {
    status(404.0, "not found")
}

fn make(
    model: Option<&str>,
    base_url: Option<&str>,
    fetch: &Rc<Scripted>,
) -> Rc<OllamaEmbeddingProvider> {
    Rc::new(OllamaEmbeddingProvider::new(
        OllamaEmbeddingOptions {
            model: model.map(str::to_owned),
            base_url: base_url.map(str::to_owned),
        },
        fetch.clone(),
    ))
}

fn default_provider(fetch: &Rc<Scripted>) -> Rc<OllamaEmbeddingProvider> {
    make(None, None, fetch)
}

fn of_model(model: &str) -> Rc<OllamaEmbeddingProvider> {
    make(Some(model), None, &Scripted::once([]))
}

#[test]
fn uses_default_model_and_baseurl_when_none_are_supplied() {
    let provider = default_provider(&Scripted::once([]));
    assert_eq!(provider.name(), "ollama:nomic-embed-text");
    assert_eq!(provider.dimensions(), 768.0);
}

#[test]
fn resolves_dimensions_for_mxbai_embed_large() {
    let provider = of_model("mxbai-embed-large");
    assert_eq!(provider.name(), "ollama:mxbai-embed-large");
    assert_eq!(provider.dimensions(), 1024.0);
}

#[test]
fn resolves_dimensions_for_all_minilm() {
    assert_eq!(of_model("all-minilm").dimensions(), 384.0);
}

#[test]
fn resolves_dimensions_for_bge_m3() {
    assert_eq!(of_model("bge-m3").dimensions(), 1024.0);
}

#[test]
fn strips_tag_suffix_when_resolving_dimensions_e_g_bge_m3_latest() {
    let provider = of_model("bge-m3:latest");
    assert_eq!(provider.dimensions(), 1024.0);
    assert_eq!(provider.name(), "ollama:bge-m3:latest");
}

#[test]
fn falls_back_to_768_dimensions_for_an_unknown_model() {
    assert_eq!(of_model("custom-llm").dimensions(), 768.0);
}

#[test]
fn accepts_a_custom_baseurl() {
    let provider = make(None, Some("http://remote-host:11434"), &Scripted::once([]));
    assert_eq!(provider.name(), "ollama:nomic-embed-text");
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
fn embeds_a_single_text_via_the_api_embed_endpoint() {
    run(async {
        let fetch = Scripted::once([batch_response(&[embedding(768, 1)], Some(5.0))]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(result.embeddings, [embedding(768, 1)]);
        assert_eq!(result.usage.total_tokens, 5.0);
    });
}

#[test]
fn embeds_multiple_texts_via_the_api_embed_endpoint() {
    run(async {
        let embeddings = [embedding(768, 1), embedding(768, 2)];
        let fetch = Scripted::once([batch_response(&embeddings, Some(12.0))]);

        let result = embed(&default_provider(&fetch), &["foo", "bar"])
            .await
            .unwrap();

        assert_eq!(result.embeddings, embeddings);
        assert_eq!(result.usage.total_tokens, 12.0);
    });
}

#[test]
fn sends_the_model_and_input_array_in_the_api_embed_request_body() {
    run(async {
        let fetch = Scripted::once([batch_response(&[embedding(768, 1)], None)]);

        let provider = make(Some("nomic-embed-text"), None, &fetch);
        embed(&provider, &["test text"]).await.unwrap();

        assert_eq!(fetch.count(), 1);
        assert_eq!(fetch.url(0), "http://localhost:11434/api/embed");
        let calls = fetch.calls.borrow();
        assert_eq!(calls[0].member("model"), text("nomic-embed-text"));
        assert_eq!(calls[0].member("input"), list([text("test text")]));
    });
}

#[test]
fn uses_a_custom_baseurl_for_the_api_embed_call() {
    run(async {
        let fetch = Scripted::once([batch_response(&[embedding(768, 1)], None)]);

        let provider = make(None, Some("http://gpu-box:11434"), &fetch);
        embed(&provider, &["test"]).await.unwrap();

        assert_eq!(fetch.url(0), "http://gpu-box:11434/api/embed");
    });
}

#[test]
fn returns_zero_totaltokens_when_prompt_eval_count_is_absent_from_the_batch_response() {
    run(async {
        let fetch = Scripted::once([batch_response(&[embedding(768, 1)], None)]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(result.usage.total_tokens, 0.0);
    });
}

#[test]
fn falls_back_to_api_embeddings_when_api_embed_returns_a_non_ok_status() {
    run(async {
        // An older Ollama without batch support.
        let fetch = Scripted::once([not_found(), single_response(&embedding(768, 1))]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(fetch.count(), 2);
        assert_eq!(fetch.url(1), "http://localhost:11434/api/embeddings");
        assert_eq!(result.embeddings, [embedding(768, 1)]);
    });
}

#[test]
fn falls_back_to_api_embeddings_when_api_embed_throws_a_network_error() {
    run(async {
        let fetch = Scripted::once([
            Reply::Throws("ECONNREFUSED"),
            single_response(&embedding(768, 1)),
        ]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(fetch.count(), 2);
        assert_eq!(result.embeddings[0], embedding(768, 1));
    });
}

#[test]
fn embeds_multiple_texts_sequentially_via_api_embeddings_fallback() {
    run(async {
        let embeddings = [embedding(768, 1), embedding(768, 2)];
        let fetch = Scripted::once([
            not_found(),
            single_response(&embeddings[0]),
            single_response(&embeddings[1]),
        ]);

        let result = embed(&default_provider(&fetch), &["foo", "bar"])
            .await
            .unwrap();

        // One batch attempt and two sequential calls.
        assert_eq!(fetch.count(), 3);
        assert_eq!(result.embeddings, embeddings);
    });
}

#[test]
fn sends_model_and_prompt_fields_in_the_api_embeddings_request_body() {
    run(async {
        let fetch = Scripted::once([not_found(), single_response(&embedding(768, 1))]);

        let provider = make(Some("nomic-embed-text"), None, &fetch);
        embed(&provider, &["my text"]).await.unwrap();

        let calls = fetch.calls.borrow();
        assert_eq!(calls[1].member("model"), text("nomic-embed-text"));
        assert_eq!(calls[1].member("prompt"), text("my text"));
    });
}

#[test]
fn returns_zero_totaltokens_for_the_api_embeddings_sequential_path() {
    run(async {
        let fetch = Scripted::once([not_found(), single_response(&embedding(768, 1))]);

        let result = embed(&default_provider(&fetch), &["hello"]).await.unwrap();

        assert_eq!(result.usage.total_tokens, 0.0);
    });
}

#[test]
fn throws_when_both_api_embed_and_api_embeddings_fail() {
    run(async {
        let fetch = Scripted::once([not_found(), status(500.0, "internal server error")]);

        let refused = embed(&default_provider(&fetch), &["hello"])
            .await
            .unwrap_err();

        assert!(refused.message.contains("HTTP 500"), "{}", refused.message);
    });
}

#[test]
fn throws_on_a_sequential_api_embeddings_failure_mid_batch() {
    run(async {
        let fetch = Scripted::once([
            not_found(),
            single_response(&embedding(768, 1)),
            status(500.0, "model not loaded"),
        ]);

        let refused = embed(&default_provider(&fetch), &["first", "second"])
            .await
            .unwrap_err();

        assert!(refused.message.contains("HTTP 500"), "{}", refused.message);
    });
}
