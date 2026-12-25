//! `src/learning/matching/pattern-matcher-embedding.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::rc::Rc;

use lrn2_a::*;
use sb_contracts::learning::types::{PatternMatchInput, ScopeFilterMode};
use sb_js::JsString;
use sb_learning::learning::matching::pattern_matcher::*;
use sb_learning::learning::storage::learning_storage::{
    InstinctFilter, LearningStorage, ScopeQuery,
};
use sb_rt::{Task, start};

const TRIGGER: &str = "CS0246: The type or namespace name 'PlayerController' could not be found";
const VECTOR: [f64; 3] = [0.6, 0.8, 0.0];

fn store_rule(storage: &LearningStorage, id: &str, trigger: &str) {
    let mut rule = instinct(
        id,
        trigger,
        "Add the using directive for the controller namespace",
        0.8,
    );
    rule.stats.times_suggested = 3.0;
    rule.stats.times_applied = 3.0;
    rule.stats.success_rate = 1.0;
    rule.embedding = Some(VECTOR.to_vec());
    storage.create_instinct(&rule, Some("/work/game")).unwrap();
}

struct Fixed;

impl EmbedderLike for Fixed {
    fn embed(&self, _: JsString) -> Task<Result<EmbeddingVector, sb_contracts::AppError>> {
        start(async {
            Ok(EmbeddingVector {
                vector: VECTOR.to_vec(),
                dimensions: 3.0,
            })
        })
    }
}

fn with_rule<F, Fut>(test: F)
where
    F: FnOnce(LearningStorage) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    with_storage(|storage| {
        store_rule(&storage, "rule-a", TRIGGER);
        test(storage)
    });
}

fn without_vector() -> InstinctFilter {
    InstinctFilter {
        with_embedding: Some(false),
        ..Default::default()
    }
}

#[test]
fn storage_reads_without_the_vector_keep_every_other_field() {
    with_rule(|storage| async move {
        let full = storage
            .get_instincts(&Default::default())
            .unwrap()
            .remove(0);
        let lean = storage.get_instincts(&without_vector()).unwrap().remove(0);
        assert_eq!(full.embedding, Some(VECTOR.to_vec()));
        assert_eq!(lean.embedding, None);
        let mut restored = lean;
        restored.embedding = Some(VECTOR.to_vec());
        assert_eq!(restored, full);

        let mut query = ScopeQuery::new("/work/game", ScopeFilterMode::ProjectOnly);
        query.with_embedding = Some(false);
        let scoped = storage.get_instincts_for_scope(&query).unwrap();
        let ids: Vec<&str> = scoped.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["rule-a"]);
        assert_eq!(scoped[0].embedding, None);
    });
}

#[test]
fn writing_back_an_instinct_read_without_its_vector_keeps_the_stored_vector() {
    with_rule(|storage| async move {
        let mut lean = storage.get_instincts(&without_vector()).unwrap().remove(0);
        lean.confidence = 0.85;
        storage.update_instinct(&lean).unwrap();
        let stored = storage.get_instinct("rule-a").unwrap().unwrap();
        assert_eq!(stored.embedding, Some(VECTOR.to_vec()));
    });
}

#[test]
fn error_matching_does_not_read_vectors() {
    with_rule(|storage| async move {
        let matches = PatternMatcher::new(storage.clone(), Default::default())
            .find_instincts_for_error(
                &PatternMatchInput {
                    error_message: Some(TRIGGER.into()),
                    ..Default::default()
                },
                Default::default(),
            )
            .unwrap();
        let ids: Vec<&str> = matches.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["rule-a"]);
        assert_eq!(matches[0].instinct.as_ref().unwrap().embedding, None);
    });
}

#[test]
fn task_matching_reads_vectors_only_when_it_has_an_embedder_to_compare_them_with() {
    with_rule(|storage| async move {
        let lexical = PatternMatcher::new(storage.clone(), Default::default())
            .find_similar_instincts(TRIGGER.into(), Default::default())
            .await
            .unwrap();
        assert_eq!(lexical[0].instinct.as_ref().unwrap().embedding, None);

        // A rule no lexical score reaches is found through its vector.
        store_rule(&storage, "rule-semantic", "zzzz qqqq");
        let semantic = PatternMatcher::new(
            storage.clone(),
            PatternMatcherOptions {
                embedder: Some(Rc::new(Fixed)),
                event_bus: None,
            },
        )
        .find_similar_instincts(
            "unrelated words here".into(),
            SimilarOptions {
                scope: Some(ScopeContext {
                    project_path: "/work/game".to_owned(),
                    scope_filter: ScopeFilterMode::ProjectOnly,
                    user_id: None,
                    max_age_days: None,
                    recency_boost: 1.0,
                    scope_boost: 1.0,
                    current_boot_count: None,
                    current_session_id: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(semantic.iter().any(|m| m.id == "rule-semantic"));
    });
}
