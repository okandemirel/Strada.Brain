//! `src/learning/matching/pattern-matcher.test.ts`.
//!
//! The mocked storage is a real one holding the same rows. `isApplicable`, `getBestMatch`,
//! `findSimilarInstinctsSemantic`, `extractKeywords` and `jaccardSimilarity` are not ported.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn2_a;

use std::cell::RefCell;
use std::rc::Rc;

use lrn2_a::*;
use sb_contracts::AppError;
use sb_contracts::learning::types::{
    InstinctStatus, MatchType, PatternMatch, PatternMatchInput, ScopeFilterMode,
};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_js::JsString;
use sb_learning::learning::matching::pattern_matcher::*;
use sb_learning::learning::storage::learning_storage::LearningStorage;

const PROJECT: &str = "/projects/greenhouse-controller";

/// The storage of `createMockStorage`.
fn seed_mock_rows(storage: &LearningStorage) {
    let mut first = instinct(
        "instinct-1",
        "CS0246: The type or namespace name 'MyType' could not be found",
        "Add using MyNamespace;",
        0.85,
    );
    first.context_conditions = vec![error_code_condition("CS0246")];
    let mut second = instinct(
        "instinct-2",
        "CS0103: The name 'variable' does not exist in the current context",
        "Declare the variable or check spelling",
        0.75,
    );
    second.context_conditions = vec![error_code_condition("CS0103")];
    storage.create_instinct(&first, None).unwrap();
    storage.create_instinct(&second, None).unwrap();
}

fn matcher(storage: &LearningStorage) -> PatternMatcher {
    PatternMatcher::new(storage.clone(), PatternMatcherOptions::default())
}

fn input(code: Option<&str>, message: Option<&str>) -> PatternMatchInput {
    PatternMatchInput {
        error_code: code.map(str::to_owned),
        error_message: message.map(JsString::from),
        ..Default::default()
    }
}

async fn similar(
    matcher: &PatternMatcher,
    pattern: &str,
    options: SimilarOptions,
) -> Vec<PatternMatch> {
    sb_rt::start({
        let found = matcher.find_similar_instincts(pattern.into(), options);
        async move { Rc::new(found.await.unwrap()) }
    })
    .await
    .to_vec()
}

fn with_mock<F, Fut>(test: F)
where
    F: FnOnce(PatternMatcher) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    with_storage(move |storage| {
        seed_mock_rows(&storage);
        test(matcher(&storage))
    });
}

mod find_instincts_for_error {
    use super::*;

    #[test]
    fn should_find_matching_instincts_by_error_code() {
        with_mock(|m| async move {
            let matches = m
                .find_instincts_for_error(
                    &input(
                        Some("CS0246"),
                        Some("The type or namespace name 'Test' could not be found"),
                    ),
                    Default::default(),
                )
                .unwrap();
            assert!(!matches.is_empty());
            assert_eq!(matches[0].id, "instinct-1");
        });
    }

    #[test]
    fn should_find_matching_instincts_by_message_similarity() {
        with_mock(|m| async move {
            let matches = m
                .find_instincts_for_error(
                    &input(
                        None,
                        Some("The type or namespace name 'SomeClass' could not be found"),
                    ),
                    Default::default(),
                )
                .unwrap();
            assert!(!matches.is_empty());
        });
    }

    #[test]
    fn should_return_empty_array_for_no_matches() {
        with_mock(|m| async move {
            let matches = m
                .find_instincts_for_error(
                    &input(
                        None,
                        Some("Completely unrelated error message that matches nothing"),
                    ),
                    ErrorMatchOptions {
                        min_confidence: Some(0.9),
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(matches.len(), 0);
        });
    }

    #[test]
    fn should_respect_max_results_option() {
        with_mock(|m| async move {
            let matches = m
                .find_instincts_for_error(
                    &input(Some("CS0246"), None),
                    ErrorMatchOptions {
                        max_results: Some(1.0),
                        ..Default::default()
                    },
                )
                .unwrap();
            assert!(matches.len() <= 1);
        });
    }
}

mod find_similar_instincts {
    use super::*;

    #[test]
    fn should_find_similar_instincts_by_pattern() {
        with_mock(|m| async move {
            let matches = similar(
                &m,
                "The type or namespace name could not be found",
                Default::default(),
            )
            .await;
            assert!(!matches.is_empty());
        });
    }

    #[test]
    fn should_return_exact_match_for_identical_patterns() {
        with_mock(|m| async move {
            let matches = similar(
                &m,
                "CS0246: The type or namespace name 'MyType' could not be found",
                Default::default(),
            )
            .await;
            assert!(
                matches
                    .iter()
                    .any(|m| m.r#type == MatchType::Exact || m.confidence > 0.9)
            );
        });
    }

    #[test]
    fn should_filter_by_type_when_specified() {
        with_mock(|m| async move {
            let all = similar(&m, "error pattern", Default::default()).await;
            let filtered = similar(
                &m,
                "error pattern",
                SimilarOptions {
                    type_filter: Some("correction".to_owned()),
                    ..Default::default()
                },
            )
            .await;
            assert!(filtered.len() <= all.len());
        });
    }
}

struct Batch {
    asked: Rc<RefCell<Vec<Vec<JsString>>>>,
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Batch {
    fn name(&self) -> String {
        "batch".to_owned()
    }

    fn dimensions(&self) -> f64 {
        3.0
    }

    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.asked.borrow_mut().push(texts.clone());
        Ok(EmbeddingBatch {
            embeddings: texts.iter().map(|_| vec![0.9, 0.1, 0.0]).collect(),
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

mod find_similar_instincts_semantic {
    use super::*;

    // Re-pointed from `findSimilarInstinctsSemantic` to the semantic pass of
    // `findSimilarInstincts`.
    #[test]
    fn finds_semantic_matches_through_a_batch_provider_via_embedder_from_provider_audited_2026_09_02()
     {
        with_storage(|storage| async move {
            for (id, trigger, vector) in [
                ("instinct-emb-1", "missing type error", [1.0, 0.0, 0.0]),
                ("instinct-emb-2", "undefined symbol error", [0.0, 1.0, 0.0]),
            ] {
                let mut rule = instinct(id, trigger, "No action", 0.85);
                rule.embedding = Some(vector.to_vec());
                storage.create_instinct(&rule, None).unwrap();
            }
            let asked = shared();
            let semantic = PatternMatcher::new(
                storage.clone(),
                PatternMatcherOptions {
                    embedder: Some(embedder_from_provider(Rc::new(Batch {
                        asked: asked.clone(),
                    }))),
                    event_bus: None,
                },
            );

            let results = similar(&semantic, "some query", Default::default()).await;

            assert_eq!(*asked.borrow(), vec![vec![JsString::from("some query")]]);
            assert!(!results.is_empty());
            assert_eq!(results[0].id, "instinct-emb-1");
            assert_eq!(results[0].r#type, MatchType::Semantic);
        });
    }
}

mod vector_cosine_similarity_cases {
    use super::*;

    fn close(a: &[f64], b: &[f64], expected: f64) {
        let got = vector_cosine_similarity(a, b);
        assert!((got - expected).abs() < 0.005, "{got} != {expected}");
    }

    #[test]
    fn should_return_1_for_identical_vectors() {
        close(&[1.0, 0.0, 0.0], &[1.0, 0.0, 0.0], 1.0);
    }

    #[test]
    fn should_return_0_for_orthogonal_vectors() {
        close(&[1.0, 0.0, 0.0], &[0.0, 1.0, 0.0], 0.0);
    }

    #[test]
    fn should_return_1_for_opposite_vectors() {
        close(&[1.0, 0.0], &[-1.0, 0.0], -1.0);
    }

    #[test]
    fn should_handle_non_unit_vectors_correctly() {
        close(&[3.0, 4.0], &[6.0, 8.0], 1.0);
    }

    #[test]
    fn should_return_0_for_zero_length_vectors() {
        assert_eq!(
            vector_cosine_similarity(&[0.0, 0.0, 0.0], &[1.0, 2.0, 3.0]),
            0.0
        );
        assert_eq!(
            vector_cosine_similarity(&[1.0, 2.0, 3.0], &[0.0, 0.0, 0.0]),
            0.0
        );
    }

    #[test]
    fn should_compute_correct_similarity_for_arbitrary_vectors() {
        let expected = 32.0 / (14.0_f64 * 77.0).sqrt();
        close(&[1.0, 2.0, 3.0], &[4.0, 5.0, 6.0], expected);
    }
}

mod dedup_merges_only_true_duplicates {
    use super::*;

    const TRIGGER: &str = "CS0246: The type or namespace name 'ValveScheduler' could not be found";

    fn harness<F, Fut>(loser_action: &'static str, test: F)
    where
        F: FnOnce(LearningStorage, PatternMatcher) -> Fut + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        with_storage(move |storage| {
            for (id, confidence, action) in [
                ("instinct-winner", 0.9, "Add using Larkmoor.Irrigation;"),
                ("instinct-loser", 0.6, loser_action),
            ] {
                let mut rule = instinct(id, TRIGGER, action, confidence);
                rule.stats.times_suggested = 4.0;
                rule.stats.times_applied = 3.0;
                rule.stats.times_failed = 1.0;
                rule.stats.success_rate = 0.75;
                storage.create_instinct(&rule, Some(PROJECT)).unwrap();
            }
            let matcher = matcher(&storage);
            test(storage, matcher)
        });
    }

    fn scoped() -> SimilarOptions {
        SimilarOptions {
            scope: Some(ScopeContext {
                project_path: PROJECT.to_owned(),
                scope_filter: ScopeFilterMode::ProjectOnly,
                user_id: None,
                max_age_days: None,
                recency_boost: 1.0,
                scope_boost: 1.1,
                current_boot_count: None,
                current_session_id: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_similar_trigger_with_a_different_solution_does_not_erase_the_existing_instinct() {
        harness(
            "Delete Assets/Irrigation/Valve.cs and regenerate the whole module from the template",
            |storage, m| async move {
                similar(&m, TRIGGER, scoped()).await;

                let loser = storage.get_instinct("instinct-loser").unwrap();
                let loser = loser.expect("a different solution was hard-deleted as a duplicate");
                assert_eq!(loser.status, InstinctStatus::Active);
                assert!(storage.get_instinct("instinct-winner").unwrap().is_some());
            },
        );
    }

    #[test]
    fn a_true_duplicate_is_superseded_soft_retired_pointing_at_its_successor_never_deleted() {
        harness("Add using Larkmoor.Irrigation;", |storage, m| async move {
            similar(&m, TRIGGER, scoped()).await;

            let loser = storage.get_instinct("instinct-loser").unwrap();
            let loser = loser.expect("the superseded instinct was hard-deleted");
            assert_eq!(loser.status, InstinctStatus::Deprecated);
            assert_eq!(loser.evolved_to.as_deref(), Some("instinct-winner"));
            let winner = storage.get_instinct("instinct-winner").unwrap().unwrap();
            assert_eq!(winner.status, InstinctStatus::Active);
        });
    }

    #[test]
    fn a_superseded_instinct_is_out_of_retrieval_and_out_of_the_match_list_legitimate_dedup_kept() {
        harness("Add using Larkmoor.Irrigation;", |_storage, m| async move {
            let matches = similar(&m, TRIGGER, scoped()).await;
            assert!(!matches.iter().any(|m| m.id == "instinct-loser"));
            assert!(matches.iter().any(|m| m.id == "instinct-winner"));

            let again = similar(&m, TRIGGER, scoped()).await;
            assert!(!again.iter().any(|m| m.id == "instinct-loser"));
        });
    }

    #[test]
    fn the_superseded_instincts_scopes_reach_the_winner_legitimate_behaviour_kept() {
        harness("Add using Larkmoor.Irrigation;", |storage, m| async move {
            storage
                .add_instinct_scope("instinct-loser", "/projects/other")
                .unwrap();

            similar(&m, TRIGGER, scoped()).await;

            let paths: Vec<String> = rows(
                &storage,
                "SELECT project_path FROM instinct_scopes WHERE instinct_id = 'instinct-winner' \
                 ORDER BY project_path",
            )
            .iter()
            .filter_map(|r| text(r, "project_path"))
            .collect();
            assert!(paths.iter().any(|p| p == PROJECT));
            assert!(paths.iter().any(|p| p == "/projects/other"));
        });
    }
}

mod find_similar_instincts_reports_the_candidates_it_was_given {
    use super::*;

    fn counting(seen: &Rc<RefCell<Vec<usize>>>) -> Option<Rc<dyn Fn(usize)>> {
        let seen = seen.clone();
        Some(Rc::new(move |n| seen.borrow_mut().push(n)))
    }

    #[test]
    fn reports_the_stores_count_whether_or_not_anything_matches() {
        with_mock(|m| async move {
            let no_match = shared();
            let none = similar(
                &m,
                "an unrelated sentence about orchard irrigation",
                SimilarOptions {
                    min_similarity: Some(0.9),
                    on_candidates: counting(&no_match),
                    ..Default::default()
                },
            )
            .await;
            assert!(none.is_empty());
            assert_eq!(*no_match.borrow(), vec![2]);

            let matched = shared();
            let hit = similar(
                &m,
                "CS0246: The type or namespace name 'MyType' could not be found",
                SimilarOptions {
                    min_similarity: Some(0.5),
                    on_candidates: counting(&matched),
                    ..Default::default()
                },
            )
            .await;
            assert!(!hit.is_empty());
            assert_eq!(*matched.borrow(), vec![2]);
        });
    }

    #[test]
    fn reports_what_is_left_after_a_type_filter_which_is_what_was_scored() {
        with_mock(|m| async move {
            let seen = shared();
            similar(
                &m,
                "CS0246",
                SimilarOptions {
                    type_filter: Some("workflow_pattern".to_owned()),
                    on_candidates: counting(&seen),
                    ..Default::default()
                },
            )
            .await;
            assert_eq!(*seen.borrow(), vec![0]);
        });
    }
}
