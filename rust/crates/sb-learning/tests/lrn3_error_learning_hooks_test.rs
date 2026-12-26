//! `src/learning/hooks/error-learning-hooks.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionDerivation};
use sb_contracts::learning::types::InstinctStatus;
use sb_contracts::traits::ErrorLessons;
use sb_learning::learning::hooks::error_learning_hooks::*;
use sb_learning::learning::ledger::{CoverageOptions, exposure_coverage};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_rt::{sleep, use_virtual_time};

const CS0246: &str = "error CS0246: type not found";

fn disabled(storage: &LearningStorage) -> ErrorLearningHooks {
    hooks_over(storage, &pipeline(storage))
}

fn typed_error() -> ErrorContext {
    let mut made = context(
        "dotnet_build",
        "Assets/Test.cs(10,20): CS0246 — The type or namespace name 'MyClass' could not be found",
        "session-1",
    );
    made.file_path = Some("Assets/Test.cs".into());
    made
}

fn missing_type() -> ErrorContext {
    context("dotnet_build", "CS0246: Type not found", "session-1")
}

mod error_learning_hooks {
    use super::*;

    mod enable_disable {
        use super::*;

        fn tracked_after_an_error(hooks: &ErrorLearningHooks) -> usize {
            hooks.on_before_error_analysis(&typed_error()).unwrap();
            hooks.active_error_count()
        }

        // `isEnabled` is left out of the port: what these cases check is that disabled hooks
        // track nothing.
        #[test]
        fn should_start_disabled() {
            with_world(|w| async move {
                assert_eq!(tracked_after_an_error(&disabled(&w.storage)), 0);
            });
        }

        #[test]
        fn should_enable_learning_hooks() {
            with_world(|w| async move {
                let hooks = disabled(&w.storage);
                hooks.enable();
                assert_eq!(tracked_after_an_error(&hooks), 1);
            });
        }

        #[test]
        fn should_disable_learning_hooks() {
            with_world(|w| async move {
                let hooks = disabled(&w.storage);
                hooks.enable();
                ErrorLessons::disable(&hooks).unwrap();
                assert_eq!(tracked_after_an_error(&hooks), 0);
            });
        }
    }

    mod on_before_error_analysis {
        use super::*;

        #[test]
        fn should_return_empty_result_when_disabled() {
            with_world(|w| async move {
                let result = disabled(&w.storage)
                    .on_before_error_analysis(&typed_error())
                    .unwrap();
                assert!(result.suggestions.is_empty());
                assert_eq!(result.recovery_injection.to_string_lossy(), "");
            });
        }

        #[test]
        fn should_return_suggestions_when_enabled() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                // May or may not have suggestions depending on stored instincts.
                assert!(hooks.on_before_error_analysis(&typed_error()).is_ok());
            });
        }

        #[test]
        fn should_track_active_errors() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                hooks.on_before_error_analysis(&typed_error()).unwrap();
                assert!(hooks.active_error_count() > 0);
            });
        }
    }

    mod on_after_error_resolution {
        use super::*;

        #[test]
        fn should_do_nothing_when_disabled() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                hooks.on_before_error_analysis(&missing_type()).unwrap();
                ErrorLessons::disable(&hooks).unwrap();
                resolve(
                    &hooks,
                    resolution(&missing_type(), "Add using MyNamespace;", true),
                )
                .await;
            });
        }

        #[test]
        fn should_handle_successful_resolution() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                resolve(
                    &hooks,
                    resolution(&missing_type(), "Add using MyNamespace;", true),
                )
                .await;
            });
        }

        #[test]
        fn should_handle_failed_resolution() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                resolve(
                    &hooks,
                    resolution(&missing_type(), "Add using MyNamespace;", false),
                )
                .await;
            });
        }
    }

    fn tried(storage: &LearningStorage, id: &str) {
        store(
            storage,
            &instinct(&format!(
                r#""id":"{id}","confidence":0.7,"triggerPattern":"test","action":"fix",
                "stats":{{"timesSuggested":5,"timesApplied":4,"timesFailed":1,"successRate":0.8,"averageExecutionMs":0}}"#
            )),
        );
    }

    fn test_error() -> ErrorContext {
        context("test", "error", "session-1")
    }

    fn reinforce(hooks: &ErrorLearningHooks, id: &str, error_context: ErrorContext) {
        hooks
            .reinforce_instinct(
                id,
                &Reinforcement {
                    error_context,
                    success: true,
                    verdict_score: Some(0.9),
                },
            )
            .unwrap();
    }

    fn penalize(hooks: &ErrorLearningHooks, id: &str, error_context: ErrorContext, reason: &str) {
        hooks
            .penalize_instinct(
                id,
                &FailedApplication {
                    error_context,
                    reason: reason.into(),
                },
            )
            .unwrap();
    }

    mod reinforce_instinct {
        use super::*;

        #[test]
        fn should_do_nothing_when_disabled() {
            with_world(|w| async move {
                tried(&w.storage, "test-instinct");
                reinforce(&disabled(&w.storage), "test-instinct", test_error());
            });
        }

        #[test]
        fn should_reinforce_when_enabled() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                tried(&w.storage, "test-instinct-2");
                reinforce(&hooks, "test-instinct-2", test_error());
                assert_eq!(get(&w.storage, "test-instinct-2").stats.times_applied, 5.0);
            });
        }
    }

    mod penalize_instinct {
        use super::*;

        #[test]
        fn should_do_nothing_when_disabled() {
            with_world(|w| async move {
                tried(&w.storage, "test-instinct-3");
                penalize(
                    &disabled(&w.storage),
                    "test-instinct-3",
                    test_error(),
                    "Failed to resolve",
                );
            });
        }

        #[test]
        fn should_penalize_when_enabled() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                tried(&w.storage, "test-instinct-4");
                penalize(&hooks, "test-instinct-4", test_error(), "Failed to resolve");
                assert_eq!(get(&w.storage, "test-instinct-4").stats.times_failed, 2.0);
            });
        }
    }

    mod get_stats {
        use super::*;

        // `getStats` is left out of the port; the tracked count is what it reads live.
        #[test]
        fn should_return_tracking_statistics() {
            with_world(|w| async move {
                assert_eq!(disabled(&w.storage).active_error_count(), 0);
            });
        }
    }

    mod a_frozen_lifecycle_state_is_not_rewritten_from_confidence {
        use super::*;

        fn frozen(storage: &LearningStorage, id: &str, status: &str) {
            store(
                storage,
                &instinct(&format!(
                    r#""id":"{id}","name":"Frozen","type":"user_teaching","status":"{status}",
                    "confidence":0.97,"triggerPattern":"any","action":"do the thing",
                    "stats":{{"timesSuggested":60,"timesApplied":58,"timesFailed":2,"successRate":0.96,"averageExecutionMs":0}}"#
                )),
            );
        }

        #[test]
        fn a_quarantined_instinct_is_not_returned_to_service_by_a_reinforcement() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                let id = "instinct_quarantined_hold";
                frozen(&w.storage, id, "quarantined");
                reinforce(&hooks, id, context("shell_exec", CS0246, "s1"));
                assert_eq!(get(&w.storage, id).status, InstinctStatus::Quarantined);
            });
        }

        #[test]
        fn a_permanent_instinct_is_not_demoted_by_a_penalty_either() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                let id = "instinct_permanent_hold";
                frozen(&w.storage, id, "permanent");
                penalize(
                    &hooks,
                    id,
                    context("shell_exec", CS0246, "s1"),
                    "did not apply",
                );
                assert_eq!(get(&w.storage, id).status, InstinctStatus::Permanent);
            });
        }
    }

    mod recovery_guidance_respects_who_owns_a_rule {
        use super::*;

        const PROJECT: &str = "/projects/greenhouse-controller";
        const ALICE: &str = "instinct_alice_private";
        const SHARED: &str = "instinct_project_shared";

        fn rule(
            storage: &LearningStorage,
            id: &str,
            action: &str,
            scope: &str,
            owner: Option<&str>,
        ) {
            store(
                storage,
                &instinct(&format!(
                    r#""id":"{id}","name":"{id}","type":"user_teaching","confidence":0.9,
                    "triggerPattern":"CS0246 type or namespace could not be found","action":"{action}""#
                )),
            );
            storage
                .add_instinct_scope_v2(id, PROJECT, Some(scope), owner)
                .unwrap();
        }

        fn hooks(storage: &LearningStorage) -> ErrorLearningHooks {
            let (_, hooks) = enabled_hooks(storage);
            rule(
                storage,
                ALICE,
                "add alice's private package feed",
                "user",
                Some("alice"),
            );
            rule(
                storage,
                SHARED,
                "add the missing using directive",
                "project",
                None,
            );
            hooks
        }

        fn offer(hooks: &ErrorLearningHooks, user: Option<&str>) -> RecoveryOffer {
            let mut made = context(
                "dotnet_build",
                "Assets/Irrigation/Valve.cs(3,7): error CS0246: The type or namespace name 'Sprinkler' could not be found",
                &format!("session-{}", user.unwrap_or("anon")),
            );
            made.user_id = user.map(str::to_owned);
            hooks.on_before_error_analysis(&made).unwrap()
        }

        fn ids(hooks: &ErrorLearningHooks, user: Option<&str>) -> Vec<String> {
            offered(&offer(hooks, user))
        }

        #[test]
        fn never_shows_a_users_private_rule_to_another_user() {
            with_world(|w| async move {
                let hooks = hooks(&w.storage);
                assert!(!ids(&hooks, Some("bob")).contains(&ALICE.to_owned()));
                let injected = offer(&hooks, Some("bob"))
                    .recovery_injection
                    .to_string_lossy();
                assert!(!injected.contains("private package feed"));
            });
        }

        #[test]
        fn never_shows_a_users_private_rule_to_an_unidentified_caller() {
            with_world(|w| async move {
                let hooks = hooks(&w.storage);
                assert!(!ids(&hooks, None).contains(&ALICE.to_owned()));
            });
        }

        #[test]
        fn still_shows_the_owner_their_own_rule_and_everyone_the_shared_one() {
            with_world(|w| async move {
                let hooks = hooks(&w.storage);
                assert!(ids(&hooks, Some("alice")).contains(&ALICE.to_owned()));
                assert!(ids(&hooks, Some("alice")).contains(&SHARED.to_owned()));
                assert!(ids(&hooks, Some("bob")).contains(&SHARED.to_owned()));
            });
        }
    }

    mod recovery_evidence_goes_through_the_pipelines_lifecycle {
        use super::*;

        fn rule(storage: &LearningStorage, id: &str, status: &str, alpha: u32, beta: u32) {
            let confidence = f64::from(alpha) / f64::from(alpha + beta);
            store(
                storage,
                &instinct(&format!(
                    r#""id":"{id}","name":"{id}","status":"{status}","confidence":{confidence},
                    "triggerPattern":"{CS0246}","action":"add the missing using directive",
                    "stats":{{"timesSuggested":10,"timesApplied":10,"timesFailed":0,"successRate":1,"averageExecutionMs":0}},
                    "bayesianAlpha":{alpha},"bayesianBeta":{beta}"#
                )),
            );
        }

        fn error() -> ErrorContext {
            context("dotnet_build", CS0246, "s1")
        }

        #[test]
        fn a_rule_reinforced_past_0_9_stays_active_and_retrievable() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                rule(&w.storage, "rule_strong", "active", 10, 1);
                reinforce(&hooks, "rule_strong", error());

                let after = get(&w.storage, "rule_strong");
                assert!(after.confidence > 0.9);
                assert_eq!(after.status, InstinctStatus::Active);
                assert!(
                    all(&w.storage)
                        .iter()
                        .any(|i| i.id == "rule_strong" && i.status == InstinctStatus::Active)
                );
            });
        }

        #[test]
        fn one_failed_application_does_not_demote_an_active_rule() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                rule(&w.storage, "rule_one_failure", "active", 3, 1);
                penalize(
                    &hooks,
                    "rule_one_failure",
                    error(),
                    "the build still failed",
                );

                let after = get(&w.storage, "rule_one_failure");
                assert!(after.confidence < 0.7);
                assert_eq!(after.status, InstinctStatus::Active);
            });
        }

        #[test]
        fn reinforcing_a_retired_rule_leaves_it_retired() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                rule(&w.storage, "rule_retired", "deprecated", 3, 1);
                reinforce(&hooks, "rule_retired", error());

                let after = get(&w.storage, "rule_retired");
                assert!(after.confidence > 0.7);
                assert_eq!(after.status, InstinctStatus::Deprecated);
            });
        }
    }

    mod tracked_errors_are_bounded {
        use super::*;

        fn failure(i: usize) -> ErrorContext {
            let output = format!(
                "error CS0246: type 'Missing{i}' not found {}",
                "x".repeat(2_000)
            );
            context("dotnet_build", &output, "s1")
        }

        #[test]
        fn ten_thousand_unresolved_errors_keep_the_tracked_set_at_the_cap() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                for i in 0..10_000 {
                    hooks.on_before_error_analysis(&failure(i)).unwrap();
                }
                assert_eq!(hooks.active_error_count(), MAX_TRACKED_ERRORS);
            });
        }

        #[test]
        fn the_newest_errors_stay_correlatable_and_an_expired_one_is_forgotten() {
            with_world(|w| async move {
                use_virtual_time();
                let (_, hooks) = enabled_hooks(&w.storage);
                let first = hooks.on_before_error_analysis(&failure(1)).unwrap();
                sleep(TRACKED_ERROR_TTL_MS + 1.0).await;
                let second = hooks.on_before_error_analysis(&failure(2)).unwrap();

                assert_eq!(hooks.active_error_count(), 1);
                let mut observed = resolution(&failure(2), "", true);
                observed.correlation_id = Some(second.correlation_id.clone());
                observed.derivation = Some(ResolutionDerivation::ObservedSuccess);
                resolve(&hooks, observed).await;
                assert_eq!(hooks.active_error_count(), 0);
                assert_ne!(first.correlation_id, second.correlation_id);
            });
        }

        #[test]
        fn a_discarded_exposure_is_forgotten_and_its_shown_guidance_counted_as_unjudged() {
            with_world(|w| async move {
                let (_, hooks) = enabled_hooks(&w.storage);
                let mut rule = instinct(
                    r#""id":"cs0246-add-using","name":"cs0246-add-using",
                    "action":"Add the missing using directive for the type",
                    "stats":{"timesSuggested":4,"timesApplied":4,"timesFailed":0,"successRate":1,"averageExecutionMs":0}"#,
                );
                rule.trigger_pattern = failure(1).error_output;
                store(&w.storage, &rule);

                let shown = hooks.on_before_error_analysis(&failure(1)).unwrap();
                assert!(
                    shown
                        .recovery_injection
                        .to_string_lossy()
                        .contains("cs0246-add-using")
                );
                assert_eq!(hooks.active_error_count(), 1);

                hooks.discard_exposure(&shown.correlation_id);

                assert_eq!(hooks.active_error_count(), 0);
                let found = exposure_coverage(&w.storage, CoverageOptions::default()).unwrap();
                assert_eq!(found.unjudged, 1.0);
            });
        }
    }
}
