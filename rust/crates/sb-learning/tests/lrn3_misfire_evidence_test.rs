//! `src/learning/misfire-evidence.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
use sb_contracts::learning::types::Instinct;
use sb_learning::learning::hooks::error_learning_hooks::*;
use sb_learning::learning::ledger::{CoverageOptions, exposure_coverage};
use sb_learning::learning::storage::learning_storage::LearningStorage;

const CS0006: &str = "error CS0006: Metadata file 'Strada.Modules.dll' could not be found";
/// The taught remedy, in the words the rule happens to use.
const TAUGHT_ACTION: &str = "Build the dependency project first, then re-run";
/// The same remedy, in the words a run happens to report.
const SAME_REMEDY_OTHER_WORDS: &str = "Compile the referenced dependency before rebuilding";
const BUILD: &str = "cs0006-build-dependency";
const STALE: &str = "cs0006-remove-stale-reference";

fn taught_rule(
    storage: &LearningStorage,
    id: &str,
    action: &str,
    confidence: f64,
    status: &str,
) -> Instinct {
    let (alpha, beta) = (confidence * 5.0, (1.0 - confidence) * 5.0);
    store(
        storage,
        &instinct(&format!(
            r#""id":"{id}","name":"{id}","status":"{status}","confidence":{confidence},
            "triggerPattern":"{CS0006}","action":"{action}",
            "stats":{{"timesSuggested":6,"timesApplied":6,"timesFailed":0,"successRate":1,"averageExecutionMs":0}},
            "bayesianAlpha":{alpha},"bayesianBeta":{beta}"#
        )),
    )
}

fn active(storage: &LearningStorage, id: &str, action: &str) -> Instinct {
    taught_rule(storage, id, action, 0.8, "active")
}

fn errored(session: &str) -> ErrorContext {
    context("dotnet_build", CS0006, session)
}

fn plain() -> ErrorContext {
    errored("session-misfire")
}

fn said(context: &ErrorContext, action: &str) -> ResolutionContext {
    resolution(context, action, true)
}

fn saying_applied(context: &ErrorContext, action: &str, ids: &[&str]) -> ResolutionContext {
    let mut made = said(context, action);
    made.applied_instinct_ids = Some(ids.iter().map(|s| (*s).to_owned()).collect());
    made
}

fn nothing_judged(storage: &LearningStorage) {
    let found = exposure_coverage(storage, CoverageOptions::default()).unwrap();
    assert!(found.measured);
    assert_eq!(found.judged, 0.0);
    assert!(found.unjudged >= 1.0);
}

mod a_rule_that_was_right_is_not_penalised_for_wording {
    use super::*;

    #[test]
    fn leaves_a_correctly_applied_differently_worded_resolution_unpunished() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            let rule = active(&w.storage, BUILD, TAUGHT_ACTION);
            let context = plain();
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(offered(&offer).contains(&rule.id));

            resolve(&hooks, said(&context, SAME_REMEDY_OTHER_WORDS)).await;

            assert_eq!(penalties(&w.storage, BUILD), 0);
            assert!(get(&w.storage, BUILD).confidence >= rule.confidence);
        });
    }

    #[test]
    fn keeps_recalling_that_rule_instead_of_pushing_it_under_the_gate() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            taught_rule(&w.storage, BUILD, TAUGHT_ACTION, 0.6, "active");
            for _ in 0..12 {
                let context = plain();
                let offer = hooks.on_before_error_analysis(&context).unwrap();
                assert!(offered(&offer).contains(&BUILD.to_owned()));
                resolve(&hooks, said(&context, SAME_REMEDY_OTHER_WORDS)).await;
            }
            assert!(get(&w.storage, BUILD).confidence >= 0.6);
            let last = hooks.on_before_error_analysis(&plain()).unwrap();
            assert!(offered(&last).contains(&BUILD.to_owned()));
        });
    }

    #[test]
    fn penalises_the_rule_the_run_demonstrably_did_not_use() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            let shown_rule = active(&w.storage, BUILD, TAUGHT_ACTION);
            active(&w.storage, STALE, "Remove the stale reference");
            let context = plain();
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(offered(&offer).contains(&shown_rule.id));

            resolve(
                &hooks,
                saying_applied(
                    &context,
                    "Removed the stale reference from the csproj",
                    &[STALE],
                ),
            )
            .await;

            assert_eq!(penalties(&w.storage, BUILD), 1);
            assert!(get(&w.storage, BUILD).confidence < shown_rule.confidence);
            assert_eq!(penalties(&w.storage, STALE), 0);
        });
    }

    #[test]
    fn treats_none_of_what_i_was_shown_as_evidence_too() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            active(&w.storage, BUILD, TAUGHT_ACTION);
            let context = plain();
            hooks.on_before_error_analysis(&context).unwrap();
            resolve(
                &hooks,
                saying_applied(&context, "Deleted the whole obj directory", &[]),
            )
            .await;
            assert_eq!(penalties(&w.storage, BUILD), 1);
        });
    }

    #[test]
    fn penalises_neither_rule_when_one_resolution_names_both_their_actions() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            let first = active(&w.storage, BUILD, TAUGHT_ACTION);
            let second = active(
                &w.storage,
                "cs0006-restore-packages",
                "Restore the NuGet packages first",
            );
            let context = plain();
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(offered(&offer).contains(&first.id));
            assert!(offered(&offer).contains(&second.id));

            let both = format!("{TAUGHT_ACTION}, and restore the NuGet packages first");
            resolve(&hooks, said(&context, &both)).await;

            for rule in [first, second] {
                assert_eq!(penalties(&w.storage, &rule.id), 0, "{}", rule.id);
                assert!(get(&w.storage, &rule.id).confidence >= rule.confidence);
            }
            nothing_judged(&w.storage);
        });
    }

    #[test]
    fn treats_a_report_naming_an_unknown_rule_as_incomplete_not_as_evidence() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            active(&w.storage, BUILD, TAUGHT_ACTION);
            let context = plain();
            hooks.on_before_error_analysis(&context).unwrap();
            resolve(
                &hooks,
                saying_applied(
                    &context,
                    "Did something else",
                    &["rule-that-does-not-exist"],
                ),
            )
            .await;
            assert_eq!(penalties(&w.storage, BUILD), 0);
            nothing_judged(&w.storage);
        });
    }

    #[test]
    fn counts_the_exposures_it_could_not_judge_instead_of_guessing_at_them() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            active(&w.storage, BUILD, TAUGHT_ACTION);
            let context = plain();
            hooks.on_before_error_analysis(&context).unwrap();
            resolve(&hooks, said(&context, SAME_REMEDY_OTHER_WORDS)).await;
            nothing_judged(&w.storage);
        });
    }

    #[test]
    fn offers_a_rule_that_graduated_and_can_see_it_as_the_one_that_was_applied() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            let evolved = taught_rule(&w.storage, "cs0006-evolved", TAUGHT_ACTION, 0.85, "evolved");
            let permanent = taught_rule(
                &w.storage,
                "cs0006-permanent",
                "Restore the NuGet packages first",
                0.95,
                "permanent",
            );
            let context = plain();
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(offered(&offer).contains(&evolved.id));
            assert!(offered(&offer).contains(&permanent.id));

            resolve(&hooks, said(&context, TAUGHT_ACTION)).await;
            assert_eq!(penalties(&w.storage, &evolved.id), 0);
            assert_eq!(penalties(&w.storage, &permanent.id), 0);

            let second = plain();
            hooks.on_before_error_analysis(&second).unwrap();
            resolve(
                &hooks,
                saying_applied(
                    &second,
                    "Restore the NuGet packages first",
                    &[&permanent.id],
                ),
            )
            .await;
            assert_eq!(penalties(&w.storage, &permanent.id), 0);
        });
    }
}

mod one_exposure_one_ledger_row {
    use super::*;

    fn built(session: &str, run: &str) -> sb_contracts::core::event_bus::ToolResultEvent {
        let mut made = event(session, Some(run), "dotnet_build", &[BUILD]);
        made.input = input("file_path", "/fixture/App.csproj").into();
        made.output = "Build succeeded".into();
        made
    }

    fn other_fix(context: &ErrorContext, run: &str) -> ResolutionContext {
        let mut made = saying_applied(context, "Removed the stale reference", &[STALE]);
        made.task_run_id = Some(run.to_owned());
        made
    }

    #[test]
    fn does_not_credit_and_penalise_the_same_exposure_of_the_same_rule() {
        with_world(|w| async move {
            let (pipeline, hooks) = enabled_hooks(&w.storage);
            let shown_rule = active(&w.storage, BUILD, TAUGHT_ACTION);
            active(&w.storage, STALE, "Remove the stale reference");
            let (session, run) = ("session-double", "run-double");
            let context = errored(session);
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(offered(&offer).contains(&shown_rule.id));

            handle(&pipeline, built(session, run)).await;
            resolve(&hooks, other_fix(&context, run)).await;
            settle(&pipeline, session, true, Some(1.0), Some(run));

            let rows = credits(&w.storage, BUILD);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].applied);
            assert!(!rows[0].success);
        });
    }

    #[test]
    fn weighs_a_misfire_below_a_real_failure() {
        const { assert!(NON_APPLICATION_BETA < 0.8 / 2.0) };
        const { assert!(NON_APPLICATION_BETA > 0.0) };
    }

    #[test]
    fn does_not_credit_a_settled_non_application_when_the_queued_event_arrives_late() {
        with_world(|w| async move {
            let (pipeline, hooks) = enabled_hooks(&w.storage);
            active(&w.storage, BUILD, TAUGHT_ACTION);
            active(&w.storage, STALE, "Remove the stale reference");
            let (session, run) = ("session-late", "run-late");
            let context = errored(session);
            hooks.on_before_error_analysis(&context).unwrap();

            resolve(&hooks, other_fix(&context, run)).await;
            settle(&pipeline, session, true, Some(1.0), Some(run));
            handle(&pipeline, built(session, run)).await;

            let rows = credits(&w.storage, BUILD);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].applied);
            assert!(!rows.iter().any(|r| r.success));
        });
    }

    #[test]
    fn does_not_re_open_a_settled_non_application_when_the_run_had_no_terminal_verdict() {
        with_world(|w| async move {
            let (pipeline, hooks) = enabled_hooks(&w.storage);
            active(&w.storage, BUILD, TAUGHT_ACTION);
            active(&w.storage, STALE, "Remove the stale reference");
            let (session, run) = ("session-no-verdict", "run-no-verdict");
            let context = errored(session);
            hooks.on_before_error_analysis(&context).unwrap();

            resolve(&hooks, other_fix(&context, run)).await;
            pipeline
                .clear_run_instinct_credits(session, None, Some(run))
                .unwrap();
            handle(&pipeline, built(session, run)).await;
            settle(&pipeline, session, true, Some(1.0), Some(run));

            let rows = credits(&w.storage, BUILD);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].applied);
        });
    }
}
