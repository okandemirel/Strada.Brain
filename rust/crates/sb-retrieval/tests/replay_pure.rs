//! The pure functions against cases recorded from the original
//! (`fixtures/sb-retrieval/W4-RET1/record-pure.ts`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use sb_contracts::rag::types::SearchResult;
use sb_js::json::{Value, stringify};
use sb_replay::{Case, Outcome, number, object, to_number};
use sb_retrieval::rag::chunk_json::{chunk_from_value, chunk_to_value};
use sb_retrieval::rag::chunker::{chunk_csharp_file, compute_content_hash, find_brace_range};
use sb_retrieval::rag::file_pattern::{
    FilePatternError, FilterOptions, create_file_pattern_filter, escapes_glob_root,
    file_pattern_problem, glob_pattern_problem,
};
use sb_retrieval::rag::reranker::{Candidate, RerankerConfig, rerank_results};
use sb_retrieval::rag::vector_math::dense_cosine_similarity;

fn member<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.as_object().unwrap().get(key).unwrap()
}

fn units(v: &Value) -> &[u16] {
    v.as_str().unwrap().units()
}

fn text(v: &Value) -> String {
    v.as_str().unwrap().to_string_lossy()
}

fn list(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}

fn numbers(v: &Value) -> Vec<f64> {
    list(v).iter().map(to_number).collect()
}

fn optional_text(value: Option<String>) -> Value {
    value.map_or(Value::Null, |s| Value::String(s.as_str().into()))
}

fn candidate(v: &Value) -> Candidate {
    let chunk = chunk_from_value(member(v, "chunk"));
    let object = v.as_object().unwrap();
    match object.get("score") {
        Some(score) => Candidate::Hit(sb_contracts::rag::types::VectorSearchHit {
            id: chunk.base.id.clone(),
            chunk,
            score: to_number(score),
            distance_metric: None,
        }),
        None => Candidate::Result(SearchResult {
            chunk,
            vector_score: to_number(member(v, "vectorScore")),
            rerank_score: None,
            final_score: 0.0,
            matched_keywords: None,
            match_explanation: None,
        }),
    }
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "cosine" => Outcome::Ok(number(dense_cosine_similarity(
            &numbers(member(input, "a")),
            &numbers(member(input, "b")),
        ))),
        "rerank" => {
            let candidates: Vec<Candidate> = list(member(input, "candidates"))
                .iter()
                .map(candidate)
                .collect();
            let config = member(input, "config").as_object().map(|c| RerankerConfig {
                vector_weight: c.get("vectorWeight").map(to_number),
                keyword_weight: c.get("keywordWeight").map(to_number),
                structural_weight: c.get("structuralWeight").map(to_number),
            });
            let ranked = rerank_results(&candidates, &text(member(input, "query")), config);
            Outcome::Ok(Value::Array(
                ranked
                    .iter()
                    .map(|r| {
                        object([
                            ("id", r.chunk.base.id.as_str().into()),
                            ("vectorScore", number(r.vector_score)),
                            ("finalScore", number(r.final_score)),
                        ])
                    })
                    .collect(),
            ))
        }
        "chunk" => {
            let content = member(input, "content").as_str().unwrap().clone();
            match chunk_csharp_file(&text(member(input, "path")), &content) {
                Ok(chunks) => {
                    let values = chunks
                        .into_iter()
                        .map(|mut c| {
                            c.base.indexed_at = 1_700_000_000_000.0;
                            chunk_to_value(&c.widen())
                        })
                        .collect();
                    Outcome::ok(stringify(&Value::Array(values)).unwrap().as_str())
                }
                Err(error) => error.into(),
            }
        }
        "chunkBig" => {
            let length = to_number(member(input, "length")) as usize;
            let mut content = "class A {}".to_owned();
            content.push_str(&" ".repeat(length - sb_js::len16(&content)));
            let chunks = chunk_csharp_file("a.cs", &content.as_str().into()).unwrap();
            Outcome::ok(number(chunks.len() as f64))
        }
        "brace" => {
            let range = find_brace_range(
                units(member(input, "content")),
                to_number(member(input, "line")),
            );
            Outcome::Ok(range.map_or(Value::Null, |r| {
                object([
                    ("startLine", number(r.start_line)),
                    ("endLine", number(r.end_line)),
                ])
            }))
        }
        "hash" => {
            Outcome::ok(compute_content_hash(member(input, "text").as_str().unwrap()).as_str())
        }
        "problem" => Outcome::Ok(optional_text(file_pattern_problem(
            units(member(input, "pattern")),
            None,
        ))),
        "glob" => match glob_pattern_problem(units(member(input, "pattern")), Some("pattern")) {
            Ok(problem) => Outcome::Ok(optional_text(problem)),
            Err(FilePatternError::Js(error)) => error.into(),
            Err(error) => Outcome::error("Error", error.to_string()),
        },
        "escapes" => Outcome::ok(Value::Bool(escapes_glob_root(&text(member(
            input, "pattern",
        ))))),
        "filter" => {
            let roots: Vec<String> = list(member(input, "roots")).iter().map(text).collect();
            let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
            let options = FilterOptions {
                nocase: Some(matches!(member(input, "nocase"), Value::Bool(true))),
            };
            match create_file_pattern_filter(units(member(input, "pattern")), &roots, options) {
                Ok(filter) => {
                    let paths: Vec<String> =
                        list(member(input, "paths")).iter().map(text).collect();
                    Outcome::Ok(Value::Array(
                        paths
                            .iter()
                            .chain(paths.first())
                            .map(|p| Value::Bool(filter.matches(p)))
                            .collect(),
                    ))
                }
                Err(error) => Outcome::error("Error", error.to_string()),
            }
        }
        other => panic!("unknown op {other}"),
    }
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-retrieval/W4-RET1")
        .join(name)
}

/// Recorded on Unix, where `\\` in a path is a character of a name. On Windows it separates, and
/// the original answers otherwise: left out there.
const UNIX_ANSWERS: [&str; 13] = [
    "filter-9",
    "filter-10",
    "filter-41",
    "filter-57",
    "filter-235",
    "filter-312",
    "filter-351",
    "filter-364",
    "filter-383",
    "filter-403",
    "filter-441",
    "filter-542",
    "filter-602",
];

#[test]
fn replays_the_recorded_cases() {
    let path = fixture("pure.json");
    let mut cases = sb_replay::load_here(&path).unwrap();
    if cfg!(windows) {
        cases.retain(|case| !UNIX_ANSWERS.contains(&case.name.as_str()));
    }
    assert!(!cases.is_empty());
    let report = sb_replay::replay(&cases, run);
    assert!(report.failed == 0, "{}: {report}", path.display());
}
