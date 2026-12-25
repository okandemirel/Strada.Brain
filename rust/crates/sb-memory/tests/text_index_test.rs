//! `memory/text-index.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::json::{self, Object, Value};
use sb_memory::memory::text_index::{
    TextIndex, TextIndexData, compute_tf, cosine_similarity, extract_terms,
};

fn terms(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| (*w).to_owned()).collect()
}

fn at(record: &Object, key: &str) -> f64 {
    record.get(key).and_then(Value::as_number).unwrap()
}

fn record(pairs: &[(&str, f64)]) -> Object {
    let mut out = Object::new();
    for (key, value) in pairs {
        out.insert(*key, Value::Number(*value));
    }
    out
}

/// The document count, which only the serialized form gives.
fn count(index: &TextIndex) -> f64 {
    index.serialize().doc_count
}

#[test]
fn splits_on_non_alphanumeric_and_lowercases() {
    let out = extract_terms("Hello World! Test_123");
    for term in ["hello", "world", "test", "123"] {
        assert!(out.contains(&term.to_owned()), "{term}");
    }
}

#[test]
fn filters_stop_words() {
    let out = extract_terms("the class is a public void method");
    for term in ["the", "is", "class", "public", "void"] {
        assert!(!out.contains(&term.to_owned()), "{term}");
    }
    assert!(out.contains(&"method".to_owned()));
}

#[test]
fn filters_single_character_terms() {
    let out = extract_terms("a b c de fg");
    for term in ["a", "b", "c"] {
        assert!(!out.contains(&term.to_owned()), "{term}");
    }
    assert!(out.contains(&"de".to_owned()) && out.contains(&"fg".to_owned()));
}

#[test]
fn handles_c_code_snippets() {
    let out = extract_terms("PlayerSystem : SystemBase { float3 position; }");
    for term in ["playersystem", "systembase", "float3", "position"] {
        assert!(out.contains(&term.to_owned()), "{term}");
    }
}

#[test]
fn returns_empty_array_for_empty_input() {
    assert!(extract_terms("").is_empty());
}

#[test]
fn normalizes_term_frequencies_by_max_frequency() {
    let tf = compute_tf(&terms(&["apple", "banana", "apple", "apple"]));
    assert_eq!(at(&tf, "apple"), 1.0);
    assert!((at(&tf, "banana") - 1.0 / 3.0).abs() < 0.005);
}

#[test]
fn handles_single_term() {
    assert_eq!(at(&compute_tf(&terms(&["only"])), "only"), 1.0);
}

#[test]
fn handles_empty_array() {
    assert_eq!(compute_tf(&[]).len(), 0);
}

#[test]
fn returns_1_for_identical_vectors() {
    let v = record(&[("a", 1.0), ("b", 2.0)]);
    assert!((cosine_similarity(&v, &v) - 1.0).abs() < 0.005);
}

#[test]
fn returns_0_for_orthogonal_vectors() {
    assert_eq!(
        cosine_similarity(&record(&[("a", 1.0)]), &record(&[("b", 1.0)])),
        0.0
    );
}

#[test]
fn returns_value_between_0_and_1_for_partial_overlap() {
    let sim = cosine_similarity(
        &record(&[("a", 1.0), ("b", 1.0)]),
        &record(&[("a", 1.0), ("c", 1.0)]),
    );
    assert!(sim > 0.0 && sim < 1.0);
}

#[test]
fn handles_empty_vectors() {
    assert_eq!(cosine_similarity(&record(&[]), &record(&[])), 0.0);
    assert_eq!(cosine_similarity(&record(&[("a", 1.0)]), &record(&[])), 0.0);
}

#[test]
fn tracks_document_frequency() {
    let mut index = TextIndex::new();
    index.add_document(&terms(&["combat", "system", "health"]));
    index.add_document(&terms(&["combat", "damage"]));
    assert_eq!(count(&index), 2.0);
}

#[test]
fn computes_tf_idf_with_higher_weight_for_rare_terms() {
    let mut index = TextIndex::new();
    index.add_document(&terms(&["combat", "system"]));
    index.add_document(&terms(&["combat", "health"]));
    index.add_document(&terms(&["combat", "damage"]));
    let tfidf = index.compute_tfidf(&terms(&["system", "combat"]));
    assert!(at(&tfidf, "system") > at(&tfidf, "combat"));
}

#[test]
fn remove_document_decrements_frequency() {
    let mut index = TextIndex::new();
    index.add_document(&terms(&["alpha", "beta"]));
    index.add_document(&terms(&["alpha", "gamma"]));
    assert_eq!(count(&index), 2.0);
    index.remove_document(&terms(&["alpha", "beta"]));
    assert_eq!(count(&index), 1.0);
}

#[test]
fn rebuild_recreates_index_from_documents() {
    let mut index = TextIndex::new();
    for document in [&["one", "two"][..], &["two", "three"], &["three"]] {
        index.add_document(&terms(document));
    }
    assert_eq!(count(&index), 3.0);
}

#[test]
fn serializes_and_deserializes() {
    let mut index = TextIndex::new();
    index.add_document(&terms(&["foo", "bar"]));
    index.add_document(&terms(&["bar", "baz"]));
    let restored = TextIndex::deserialize(&index.serialize());
    assert_eq!(count(&restored), 2.0);
    let query = terms(&["foo"]);
    let difference =
        at(&restored.compute_tfidf(&query), "foo") - at(&index.compute_tfidf(&query), "foo");
    assert!(difference.abs() < 0.005);
}

#[test]
fn handles_empty_corpus() {
    let tfidf = TextIndex::new().compute_tfidf(&terms(&["anything"]));
    assert!(at(&tfidf, "anything") > 0.0);
}

#[test]
fn compute_tf_gives_a_finite_frequency_for_constructor() {
    let tf = compute_tf(&terms(&["player", "constructor"]));
    assert_eq!(at(&tf, "player"), 1.0);
    assert_eq!(at(&tf, "constructor"), 1.0);
}

#[test]
fn cosine_similarity_ignores_inherited_keys_on_plain_records() {
    let score = cosine_similarity(
        &record(&[("constructor", 1.0), ("player", 1.0)]),
        &record(&[("player", 1.0), ("health", 1.0), ("speed", 1.0)]),
    );
    assert!(score.is_finite() && score > 0.0);
}

fn constructor_document() -> (TextIndex, Vec<String>) {
    let mut index = TextIndex::new();
    let doc = extract_terms("the player constructor sets health");
    index.add_document(&doc);
    (index, doc)
}

#[test]
fn scores_a_document_containing_constructor_against_a_query_that_shares_terms() {
    let (mut index, doc) = constructor_document();
    index.add_document(&extract_terms("enemy spawner wave timer"));
    let score = cosine_similarity(
        &index.compute_tfidf(&extract_terms("player health")),
        &index.compute_tfidf(&doc),
    );
    assert!(score.is_finite() && score > 0.0);
}

#[test]
fn a_query_of_only_constructor_matches_the_document_that_contains_it() {
    let (index, doc) = constructor_document();
    let score = cosine_similarity(
        &index.compute_tfidf(&terms(&["constructor"])),
        &index.compute_tfidf(&doc),
    );
    assert!(score.is_finite() && score > 0.0);
}

#[test]
fn document_frequency_for_constructor_survives_serialize_deserialize_as_a_number() {
    let mut index = TextIndex::new();
    index.add_document(&terms(&["constructor", "player"]));
    index.add_document(&terms(&["constructor"]));
    let data = index.serialize();
    let text = json::stringify(&Value::Object(data.df.clone())).unwrap();
    let df = json::parse(&text).unwrap().as_object().cloned().unwrap();
    let restored = TextIndex::deserialize(&TextIndexData {
        df,
        doc_count: data.doc_count,
    });
    assert_eq!(at(&restored.serialize().df, "constructor"), 2.0);
    let tfidf = restored.compute_tfidf(&terms(&["constructor", "player"]));
    assert!(at(&tfidf, "constructor").is_finite() && at(&tfidf, "player").is_finite());
}

/// The weights the original gives, to the last bit: other logarithms round these two otherwise.
#[test]
fn weighs_a_term_to_the_last_bit() {
    let mut index = TextIndex::new();
    for i in 0..13 {
        index.add_document(&terms(&[if i < 10 { "common" } else { "other" }]));
    }
    for (term, bits) in [
        ("absent", 0x400d_1cca_16d7_bba7_u64),
        ("common", 0x3ff3_dbcc_beb1_08b7),
    ] {
        for weights in [
            index.compute_tfidf(&terms(&[term])),
            index.compute_tfidf_by_length(&terms(&[term])),
        ] {
            assert_eq!(at(&weights, term).to_bits(), bits, "{term}");
        }
    }
}
