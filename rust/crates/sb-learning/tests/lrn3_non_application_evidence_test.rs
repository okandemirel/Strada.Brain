//! `src/learning/non-application-evidence.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_contracts::learning::hooks::error_learning_hooks::ErrorContext;
use sb_contracts::learning::types::Instinct;
use sb_contracts::traits::ErrorLessons;
use sb_js::json::Value;
use sb_learning::learning::hooks::error_learning_hooks::*;
use sb_learning::learning::ledger::{SuspectOptions, find_suspect_guidance};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_rt::date_now;

const CS0006: &str = "error CS0006: Metadata file 'Strada.Modules.dll' could not be found";
/// The same code, a cause the taught repair cannot fix: the project is gone.
const OTHER_CAUSE: &str = "error CS0006: Metadata file 'Legacy.Removed.dll' could not be found — the reference points at a project deleted from the solution";
const OTHER_REPAIR: &str = "Remove the stale reference from the csproj";
const BUILD: &str = "cs0006-build-dependency";
const ACTION: &str = "Build the dependency project first, then re-run";

fn taught_rule(storage: &LearningStorage, confidence: f64) -> Instinct {
    let (alpha, beta) = (confidence * 5.0, (1.0 - confidence) * 5.0);
    store(
        storage,
        &instinct(&format!(
            r#""id":"{BUILD}","name":"{BUILD}","confidence":{confidence},
            "triggerPattern":"{CS0006}","action":"{ACTION}",
            "stats":{{"timesSuggested":6,"timesApplied":6,"timesFailed":0,"successRate":1,"averageExecutionMs":0}},
            "bayesianAlpha":{alpha},"bayesianBeta":{beta}"#
        )),
    )
}

fn errored(output: &str) -> ErrorContext {
    context("dotnet_build", output, "session-misfire")
}

/// Shows the guidance for one error, then resolves it another way and says so. Gives the ids
/// that were offered.
async fn misfire(hooks: &ErrorLearningHooks) -> Vec<String> {
    let context = errored(OTHER_CAUSE);
    let offer = hooks.on_before_error_analysis(&context).unwrap();
    let mut said = resolution(&context, OTHER_REPAIR, true);
    said.applied_instinct_ids = Some(Vec::new());
    resolve(hooks, said).await;
    offered(&offer)
}

mod guidance_shown_to_a_run_that_did_not_use_it {
    use super::*;

    #[test]
    fn leaves_dated_evidence_against_the_rule_instead_of_nothing_at_all() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            let rule = taught_rule(&w.storage, 0.8);
            let context = errored(OTHER_CAUSE);
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(!offer.recovery_injection.to_string_lossy().is_empty());
            assert!(offered(&offer).contains(&rule.id));
            let mut said = resolution(&context, OTHER_REPAIR, true);
            said.applied_instinct_ids = Some(Vec::new());
            resolve(&hooks, said).await;

            let rows = credits(&w.storage, BUILD);
            assert_eq!(rows.len(), 1);
            assert!(!rows[0].applied);
            assert!(!rows[0].success);
            assert!(rows[0].exposed_at.is_some());
            let after = get(&w.storage, BUILD);
            assert!(after.confidence < rule.confidence);
            assert_eq!(after.stats.times_failed, rule.stats.times_failed);
        });
    }

    #[test]
    fn makes_the_misfiring_rule_findable_and_says_the_action_was_never_tried() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            taught_rule(&w.storage, 0.8);
            assert!(misfire(&hooks).await.contains(&BUILD.to_owned()));

            let suspects = find_suspect_guidance(&w.storage, SuspectOptions::default()).unwrap();
            let row = suspects.iter().find(|s| s.id == BUILD).unwrap();
            assert_eq!(row.shown_not_applied, 1.0);
            assert_eq!(row.failed_runs, 0.0);
            assert!(row.why.contains("did not use it"));
            assert!(row.ms_wrong_and_still_in_effect.unwrap() >= 0.0);
        });
    }

    #[test]
    fn does_not_punish_the_rule_the_run_actually_applied_guard() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            let rule = taught_rule(&w.storage, 0.8);
            let context = errored(CS0006);
            hooks.on_before_error_analysis(&context).unwrap();
            resolve(&hooks, resolution(&context, ACTION, true)).await;

            assert_eq!(penalties(&w.storage, BUILD), 0);
            assert!(get(&w.storage, BUILD).confidence >= rule.confidence);
        });
    }

    #[test]
    fn one_misfire_cannot_silence_a_rule_repeated_ones_take_it_under_the_gate() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            taught_rule(&w.storage, 0.6);
            assert!(misfire(&hooks).await.contains(&BUILD.to_owned()));
            let after_one = get(&w.storage, BUILD).confidence;
            assert!(after_one > 0.5);

            let mut misfires = 1;
            let mut still_shown = true;
            for _ in 0..30 {
                if !still_shown {
                    break;
                }
                still_shown = misfire(&hooks).await.contains(&BUILD.to_owned());
                if still_shown {
                    misfires += 1;
                }
            }
            assert!(!still_shown);
            assert!(misfires > 1);
            assert!(misfires < 12);
            assert!(get(&w.storage, BUILD).confidence < after_one);
            assert!(credits(&w.storage, BUILD).iter().all(|c| !c.applied));
        });
    }

    #[test]
    fn records_nothing_when_nothing_was_shown_and_nothing_when_the_hooks_are_off() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            taught_rule(&w.storage, 0.8);
            resolve(
                &hooks,
                resolution(&errored(CS0006), "Some unrelated repair", true),
            )
            .await;
            assert_eq!(penalties(&w.storage, BUILD), 0);

            let unrelated = errored("git_commit failed: cannot lock ref 'refs/heads/main'");
            let nothing = hooks.on_before_error_analysis(&unrelated).unwrap();
            assert!(nothing.suggestions.is_empty());
            resolve(
                &hooks,
                resolution(&unrelated, "Remove the stale index.lock", true),
            )
            .await;
            assert!(credits(&w.storage, BUILD).is_empty());

            let context = errored(CS0006);
            hooks.on_before_error_analysis(&context).unwrap();
            ErrorLessons::disable(&hooks).unwrap();
            resolve(&hooks, resolution(&context, "Some unrelated repair", true)).await;
            assert_eq!(penalties(&w.storage, BUILD), 0);
        });
    }

    #[test]
    fn weighs_a_misfire_below_a_real_failure() {
        const { assert!(NON_APPLICATION_BETA < 0.8 / 2.0) };
        const { assert!(NON_APPLICATION_BETA > 0.0) };
    }
}

mod a_credit_ledger_written_before_the_column_existed {
    use super::*;

    #[test]
    fn migrates_and_every_old_row_still_reads_as_an_application() {
        with_world(|w| async move {
            let path = w.dir.join("legacy-learning.db");
            w.raw(
                &path,
                &[
                    (
                        "CREATE TABLE instinct_credit_log (
      id INTEGER PRIMARY KEY AUTOINCREMENT, instinct_id TEXT NOT NULL, session_id TEXT NOT NULL,
      task_run_id TEXT, success INTEGER NOT NULL, verdict_score REAL NOT NULL, source TEXT NOT NULL,
      confidence_before REAL NOT NULL, confidence_after REAL NOT NULL, status_at TEXT NOT NULL,
      timestamp INTEGER NOT NULL)",
                        Vec::new(),
                    ),
                    (
                        "INSERT INTO instinct_credit_log (instinct_id, session_id, success, verdict_score, source,
        confidence_before, confidence_after, status_at, timestamp)
       VALUES ('old-rule', 'old-session', 1, 0.9, 'terminal', 0.7, 0.75, 'active', ?)",
                        vec![Value::Number(date_now())],
                    ),
                ],
            );
            let legacy = w.open_at(&path);
            let rows = credits(&legacy, "old-rule");
            assert_eq!(rows.len(), 1);
            assert!(rows[0].applied);
            assert!(rows[0].success);
            legacy.close().unwrap();
        });
    }
}
