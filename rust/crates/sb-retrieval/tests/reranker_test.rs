//! `src/rag/reranker.test.ts`.

// Test code may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use sb_contracts::rag::types::{SearchResult, VectorSearchHit};
use sb_js::json::Value;
use sb_retrieval::rag::chunk_json::chunk_from_value;
use sb_retrieval::rag::reranker::{Candidate, RerankerConfig, rerank_results};
use support::{chunk, text};

/// The original's `makeHit`: its chunk with some members replaced.
fn hit(score: f64, overrides: &[(&str, &str)]) -> Candidate {
    let mut value = chunk(
        "test-id",
        "Assets/Test.cs",
        "public class TestClass {}",
        "class",
    );
    let Value::Object(object) = &mut value else {
        unreachable!()
    };
    object.insert("endLine", Value::Number(5.0));
    for (key, replacement) in overrides {
        object.insert(*key, text(replacement));
    }
    Candidate::Hit(VectorSearchHit {
        id: String::new(),
        chunk: chunk_from_value(&value),
        score,
        distance_metric: None,
    })
}

fn ids(results: &[SearchResult]) -> Vec<&str> {
    results.iter().map(|r| r.chunk.base.id.as_str()).collect()
}

#[test]
fn higher_vectorscore_ranks_higher_when_keywords_and_structure_are_equal() {
    let results = rerank_results(
        &[
            hit(0.5, &[("id", "low"), ("content", "no relevant terms here")]),
            hit(
                0.9,
                &[("id", "high"), ("content", "no relevant terms here")],
            ),
        ],
        "something unrelated",
        None,
    );
    assert_eq!(ids(&results), ["high", "low"]);
}

#[test]
fn keyword_match_boosts_score_above_a_candidate_with_higher_vectorscore() {
    let results = rerank_results(
        &[
            hit(
                0.9,
                &[("id", "high-vector"), ("content", "unrelated content xyz")],
            ),
            hit(
                0.5,
                &[
                    ("id", "keyword-match"),
                    ("content", "damage system implementation"),
                ],
            ),
        ],
        "damage system",
        None,
    );
    assert_eq!(ids(&results)[0], "keyword-match");
}

#[test]
fn structural_boost_applies_for_class_kind() {
    let results = rerank_results(
        &[
            hit(
                0.7,
                &[
                    ("id", "method-chunk"),
                    ("kind", "method"),
                    ("content", "void Update() {}"),
                ],
            ),
            hit(
                0.7,
                &[
                    ("id", "class-chunk"),
                    ("kind", "class"),
                    ("content", "public class Foo {}"),
                ],
            ),
        ],
        "foo",
        None,
    );
    assert_eq!(ids(&results)[0], "class-chunk");
}

#[test]
fn structural_boost_applies_when_symbol_name_matches_a_query_term() {
    let method = |id, symbol, content| {
        hit(
            0.7,
            &[
                ("id", id),
                ("kind", "method"),
                ("symbol", symbol),
                ("content", content),
            ],
        )
    };
    let results = rerank_results(
        &[
            method(
                "unrelated-symbol",
                "UnrelatedMethod",
                "void UnrelatedMethod() {}",
            ),
            method(
                "matching-symbol",
                "DamageCalculator",
                "void DamageCalculator() {}",
            ),
        ],
        "damage",
        None,
    );
    assert_eq!(ids(&results)[0], "matching-symbol");
}

#[test]
fn system_suffix_gives_a_structural_boost() {
    let class = |id, symbol, content| {
        hit(
            0.7,
            &[
                ("id", id),
                ("kind", "class"),
                ("symbol", symbol),
                ("content", content),
            ],
        )
    };
    let results = rerank_results(
        &[
            class(
                "plain",
                "EnemyController",
                "public class EnemyController {}",
            ),
            class("system", "MovementSystem", "public class MovementSystem {}"),
        ],
        "unrelated query with no overlap",
        None,
    );
    assert_eq!(ids(&results)[0], "system");
}

#[test]
fn icomponent_content_gives_a_structural_boost() {
    let results = rerank_results(
        &[
            hit(
                0.7,
                &[
                    ("id", "plain"),
                    ("kind", "struct"),
                    ("content", "public struct PlainStruct { }"),
                ],
            ),
            hit(
                0.7,
                &[
                    ("id", "component"),
                    ("kind", "struct"),
                    ("content", "public struct HealthComponent : IComponent { }"),
                ],
            ),
        ],
        "unrelated",
        None,
    );
    assert_eq!(ids(&results)[0], "component");
}

#[test]
fn empty_query_returns_results_sorted_by_vectorscore_only() {
    let results = rerank_results(
        &[
            hit(0.4, &[("id", "low")]),
            hit(0.95, &[("id", "high")]),
            hit(0.7, &[("id", "mid")]),
        ],
        "",
        None,
    );
    assert_eq!(ids(&results)[0], "high");
    assert_eq!(ids(&results)[2], "low");
}

#[test]
fn empty_candidates_returns_empty_array() {
    assert!(rerank_results(&[], "some query", None).is_empty());
}

#[test]
fn finalscore_is_returned_on_each_result() {
    let results = rerank_results(&[hit(0.8, &[])], "test", None);
    assert!(results[0].final_score > 0.0);
    assert_eq!(results[0].vector_score, 0.8);
}

#[test]
fn custom_config_weights_are_applied() {
    let results = rerank_results(
        &[
            hit(0.9, &[("id", "high-vector"), ("content", "unrelated")]),
            hit(
                0.1,
                &[("id", "keyword-match"), ("content", "damage health combat")],
            ),
        ],
        "damage health combat",
        Some(RerankerConfig {
            vector_weight: Some(0.0),
            keyword_weight: Some(1.0),
            structural_weight: Some(0.0),
        }),
    );
    assert_eq!(ids(&results)[0], "keyword-match");
}
