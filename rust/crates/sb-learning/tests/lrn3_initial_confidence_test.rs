//! `src/learning/initial-confidence.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::types::{Instinct, InstinctStatus, ScopeType};
use sb_learning::learning::hooks::error_learning_hooks::*;
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, EVIDENCE_WEIGHTS};

const TEACHING: &str = "when the build fails with CS0246 add the missing using directive";

fn seed_like(confidence: f64) -> Instinct {
    instinct(&format!(
        r#""id":"seed_initial_{confidence}","name":"seed rule","type":"seed","confidence":{confidence},
        "triggerPattern":"always register systems through the module config",
        "action":"register the system in ModuleConfig","tags":["seed"]"#
    ))
}

mod initial_confidence_survives_the_first_evidence {
    use super::*;

    #[test]
    fn positive_evidence_never_lowers_a_seeded_confidence() {
        let scorer = ConfidenceScorer::default();
        for confidence in [0.65, 0.7, 0.9] {
            let rule = seed_like(confidence);
            assert!(
                scorer
                    .apply_evidence(&rule, EVIDENCE_WEIGHTS::REACTION_UP)
                    .confidence
                    > confidence
            );
            assert!(
                scorer
                    .apply_evidence(&rule, EVIDENCE_WEIGHTS::OUTCOME_SUCCESS)
                    .confidence
                    > confidence
            );
            assert!(scorer.update_confidence(&rule, true, Some(0.9)).confidence >= confidence);
        }
    }

    #[test]
    fn a_flat_0_5_rule_starts_from_exactly_the_old_beta_1_1_prior() {
        let updated =
            ConfidenceScorer::default().update_confidence(&seed_like(0.5), true, Some(0.9));
        assert!((updated.bayesian_alpha.unwrap() - 1.9).abs() < 1e-12);
        assert!((updated.bayesian_beta.unwrap() - 1.1).abs() < 1e-12);
    }

    #[test]
    fn a_teaching_stays_active_and_gains_confidence_from_a_task_it_informed_pipeline_path() {
        with_world(|w| async move {
            let pipeline = pipeline(&w.storage);
            let id = pipeline
                .teach_explicit(&TEACHING.into(), ScopeType::User, Some("alice"))
                .unwrap();
            let taught = get(&w.storage, &id);
            assert_eq!(taught.status, InstinctStatus::Active);
            assert_eq!(taught.confidence, 0.7);

            pipeline
                .record_instinct_outcome_evidence(&id, true)
                .unwrap();

            let after = get(&w.storage, &id);
            assert!(after.confidence > 0.7);
            assert_eq!(after.status, InstinctStatus::Active);
        });
    }

    #[test]
    fn a_teaching_stays_active_and_gains_confidence_from_a_successful_application_recovery_path() {
        with_world(|w| async move {
            let (pipeline, hooks) = enabled_hooks(&w.storage);
            let id = pipeline
                .teach_explicit(&TEACHING.into(), ScopeType::User, Some("alice"))
                .unwrap();
            let moved = hooks
                .reinforce_instinct(
                    &id,
                    &Reinforcement {
                        error_context: context(
                            "dotnet_build",
                            "CS0246: The type or namespace name 'Foo' could not be found",
                            "session-initial-confidence",
                        ),
                        success: true,
                        verdict_score: Some(0.9),
                    },
                )
                .unwrap()
                .unwrap();
            assert_eq!(moved.confidence_before, 0.7);
            assert!(moved.confidence_after > 0.7);
            let after = get(&w.storage, &id);
            assert!(after.confidence > 0.7);
            assert_eq!(after.status, InstinctStatus::Active);
        });
    }
}
