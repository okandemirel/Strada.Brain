//! `src/rag/docs/composite-rag-pipeline.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline, IVectorStore};
use sb_contracts::rag::types::{
    ContextBudget, EmbeddingBatch, EmbeddingUsage, FormattedContext, SearchOptions, SearchResult,
    TruncationStrategy, VectorEntry, VectorSearchHit, estimate_tokens,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::object;
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::docs::{CompositeRAGPipeline, DocRAGPipeline};
use sb_retrieval::rag::rag_pipeline::{CodeStore, RAGPipeline, RAGPipelineConfig};
use support::{run, text};

/// Embeds every text as the first axis.
struct Stub;

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Stub {
    fn name(&self) -> String {
        "stub".to_owned()
    }

    fn dimensions(&self) -> f64 {
        4.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![1.0, 0.0, 0.0, 0.0]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

/// A store that answers every search with the same hits.
struct Canned(Vec<VectorSearchHit>);

#[async_trait::async_trait(?Send)]
impl IVectorStore for Canned {
    async fn initialize(&self) -> Result<(), AppError> {
        unreachable!()
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        unreachable!()
    }

    async fn upsert(&self, _entries: Vec<VectorEntry>) -> Result<(), AppError> {
        unreachable!()
    }

    async fn remove(&self, _ids: Vec<String>) -> Result<(), AppError> {
        unreachable!()
    }

    async fn remove_by_file(&self, _file_path: &str) -> Result<(), AppError> {
        unreachable!()
    }

    async fn search(&self, _v: &[f64], _k: f64) -> Result<Vec<VectorSearchHit>, AppError> {
        Ok(self.0.clone())
    }

    fn count(&self) -> Result<f64, AppError> {
        Ok(1.0)
    }

    fn has(&self, _id: &str) -> Result<bool, AppError> {
        unreachable!()
    }

    fn get_file_chunk_ids(&self, _file_path: &str) -> Result<Vec<String>, AppError> {
        unreachable!()
    }
}

fn composite_over(code: Vec<VectorSearchHit>, docs: Vec<VectorSearchHit>) -> CompositeRAGPipeline {
    let embedder: Rc<dyn IEmbeddingProvider> = Rc::new(Stub);
    let code = RAGPipeline::new(
        embedder.clone(),
        CodeStore::Other(Rc::new(Canned(code))),
        RAGPipelineConfig {
            use_hnsw: Some(false),
            ..RAGPipelineConfig::default()
        },
    );
    let docs = DocRAGPipeline::new(embedder.clone(), Rc::new(Canned(docs)));
    CompositeRAGPipeline::new(code, docs, embedder, Vec::new())
}

/// Formatting touches neither store nor the embedder.
fn composite() -> CompositeRAGPipeline {
    composite_over(Vec::new(), Vec::new())
}

fn result(chunk: &Value, score: f64) -> SearchResult {
    SearchResult {
        chunk: chunk_from_value(chunk),
        vector_score: score,
        rerank_score: None,
        final_score: score,
        matched_keywords: None,
        match_explanation: None,
    }
}

fn code_chunk(id: &str, content: &str, file: &str) -> Value {
    object([
        ("id", text(id)),
        ("content", text(content)),
        ("contentHash", text(&format!("hash-{id}"))),
        ("filePath", text(file)),
        ("indexedAt", Value::Number(1_700_000_000_000.0)),
        ("kind", text("class")),
        ("startLine", Value::Number(1.0)),
        ("endLine", Value::Number(20.0)),
        ("language", text("csharp")),
        ("symbol", text(id)),
    ])
}

fn doc_chunk(id: &str, content: &str, file: &str) -> Value {
    object([
        ("id", text(id)),
        ("content", text(content)),
        ("contentHash", text(&format!("hash-{id}"))),
        ("filePath", text(file)),
        ("indexedAt", Value::Number(1_700_000_000_000.0)),
        ("kind", text("markdown")),
        ("title", text(&format!("Doc {id}"))),
    ])
}

fn code_result(id: &str, content: &str, score: f64) -> SearchResult {
    result(&code_chunk(id, content, &format!("Assets/{id}.cs")), score)
}

fn doc_result(id: &str, content: &str, score: f64) -> SearchResult {
    result(&doc_chunk(id, content, &format!("Packages/{id}.md")), score)
}

fn budget(max_tokens: f64) -> ContextBudget {
    ContextBudget {
        max_tokens,
        truncation_strategy: TruncationStrategy::DropLowest,
        context_lines: 0.0,
        reserve_tokens: None,
    }
}

fn spans(
    composite: &CompositeRAGPipeline,
    results: &[SearchResult],
    max_tokens: f64,
) -> FormattedContext {
    composite
        .format_context_with_spans(results, Some(&budget(max_tokens)))
        .unwrap()
        .unwrap()
}

fn ids(results: &[SearchResult]) -> Vec<&str> {
    results.iter().map(|r| r.chunk.base.id.as_str()).collect()
}

fn holds(formatted: &FormattedContext, needle: &str) -> bool {
    formatted.text.to_string_lossy().contains(needle)
}

// ─── formatContext ───────────────────────────────────────────────────────────

#[test]
fn reports_exactly_the_spans_it_rendered_d48() {
    run(async {
        let composite = composite();
        let results = [
            code_result("Big", &"x".repeat(2000), 0.9),
            code_result("Tail", &"y".repeat(2000), 0.5),
        ];

        let formatted = spans(&composite, &results, 600.0);

        assert_eq!(ids(&formatted.included), ["Big"]);
        assert_eq!(ids(&formatted.dropped), ["Tail"]);
        assert!(holds(&formatted, "Big"));
        assert!(!holds(&formatted, &"y".repeat(2000)));
        // The plain call returns just the text.
        let plain = composite
            .format_context(&results, Some(&budget(600.0)))
            .unwrap();
        assert_eq!(plain, formatted.text);
    });
}

#[test]
fn guarantees_at_least_one_span_per_contributing_source_d48() {
    run(async {
        let results = [
            code_result("Pooling", &"c".repeat(2400), 0.9),
            doc_result("ObjectPool", "the framework's pooling contract", 0.8),
        ];

        let formatted = spans(&composite(), &results, 600.0);

        let included = ids(&formatted.included);
        assert!(included.contains(&"Pooling"));
        assert!(included.contains(&"ObjectPool"));
        assert!(holds(&formatted, "the framework's pooling contract"));
        assert_eq!(formatted.dropped.len(), 0);
    });
}

#[test]
fn truncates_the_guaranteed_span_instead_of_blowing_the_budget_d48_guard() {
    run(async {
        let results = [
            code_result("Pooling", &"c".repeat(2400), 0.9),
            doc_result("ObjectPool", &"d".repeat(4000), 0.8),
        ];

        let formatted = spans(&composite(), &results, 600.0);

        let doc = formatted
            .included
            .iter()
            .find(|r| r.chunk.base.id == "ObjectPool")
            .unwrap();
        assert!(doc.chunk.base.content.len() < 4000);
        assert!(holds(&formatted, &doc.chunk.base.content.to_string_lossy()));
        assert!(estimate_tokens(&formatted.text) <= 600.0);
    });
}

#[test]
fn counts_the_separator_a_budget_that_fits_two_spans_but_not_the_joiner_takes_one_round_10_18() {
    run(async {
        let composite = composite();
        // Two code spans, so the per-source guarantee does not enter into it.
        let first = code_result("First", &"a".repeat(200), 0.9);
        let second = code_result("Second", &"b".repeat(200), 0.8);
        let span = estimate_tokens(&spans(&composite, std::slice::from_ref(&first), 10_000.0).text);
        let pair = [first, second];
        let both = estimate_tokens(&spans(&composite, &pair, 10_000.0).text);
        let separator = both - 2.0 * span;
        assert!(separator > 0.0);

        // Exactly the two spans and nothing for the joiner: only one may be shown.
        let tight = spans(&composite, &pair, 2.0 * span);
        assert_eq!(tight.included.len(), 1);
        assert!(estimate_tokens(&tight.text) <= 2.0 * span);
        // With the joiner's tokens both fit.
        let roomy = spans(&composite, &pair, 2.0 * span + separator);
        assert_eq!(roomy.included.len(), 2);
    });
}

#[test]
fn never_exceeds_the_requested_budget_separators_included_down_to_a_tiny_one_round_10_18() {
    run(async {
        let composite = composite();
        let results = [
            code_result("Pooling", &"c".repeat(2400), 0.9),
            doc_result("ObjectPool", &"d".repeat(4000), 0.8),
        ];
        for max_tokens in [400.0, 200.0, 80.0, 40.0, 12.0] {
            let formatted = spans(&composite, &results, max_tokens);
            assert!(estimate_tokens(&formatted.text) <= max_tokens);
            // What it says it included is what the text carries.
            for included in &formatted.included {
                assert!(holds(
                    &formatted,
                    &included.chunk.base.content.to_string_lossy()
                ));
            }
            // A source that could not fit is reported as dropped, never as shown.
            let shown = ids(&formatted.included);
            for dropped in ids(&formatted.dropped) {
                assert!(!shown.contains(&dropped));
            }
        }
    });
}

#[test]
fn returns_nothing_for_no_results() {
    run(async {
        let formatted = spans(&composite(), &[], 600.0);
        assert_eq!(formatted.text.to_string_lossy(), "");
        assert!(formatted.included.is_empty());
        assert!(formatted.dropped.is_empty());
    });
}

// ─── search ──────────────────────────────────────────────────────────────────

fn hit(id: &str, chunk: &Value, score: f64) -> VectorSearchHit {
    VectorSearchHit {
        id: id.to_owned(),
        chunk: chunk_from_value(chunk),
        score,
        distance_metric: None,
    }
}

async fn paths(composite: &CompositeRAGPipeline, options: SearchOptions) -> Vec<String> {
    let found = composite
        .search(&"damage".into(), Some(options))
        .await
        .unwrap();
    found.into_iter().map(|r| r.chunk.base.file_path).collect()
}

#[test]
fn keeps_framework_docs_out_of_a_search_scoped_by_file_pattern() {
    run(async {
        const CODE: &str = "/game/Assets/Combat/Damage.cs";
        const DOC: &str = "/pkgs/Strada.Core/Docs/Guide.md";
        let code = code_chunk("Damage", "class Damage {}", CODE);
        let doc = doc_chunk("Guide", "damage guide", DOC);
        let composite = composite_over(
            vec![hit("Damage", &code, 0.9)],
            vec![hit("Guide", &doc, 0.95)],
        );

        let scoped = paths(
            &composite,
            SearchOptions {
                file_pattern: Some("**/Combat/**".into()),
                file_pattern_root: Some("/game".to_owned()),
                min_score: Some(0.0),
                ..SearchOptions::default()
            },
        )
        .await;
        assert_eq!(scoped, [CODE]);

        let mut unscoped = paths(
            &composite,
            SearchOptions {
                min_score: Some(0.0),
                ..SearchOptions::default()
            },
        )
        .await;
        unscoped.sort();
        assert_eq!(unscoped, [CODE, DOC]);
    });
}
