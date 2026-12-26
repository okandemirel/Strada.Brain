//! `src/learning/exposure-coverage.test.ts`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod lrn3_hooks_support;

use lrn3_hooks_support::*;
use sb_learning::learning::hooks::error_learning_hooks::*;
use sb_learning::learning::ledger::*;
use sb_learning::learning::pipeline::learning_pipeline::*;
use sb_learning::learning::storage::learning_storage::{
    ExposureEntry, ExposureJudgement, JudgedAs, LearningStorage,
};
use sb_rt::{date_now, sleep, use_virtual_time};

const RULE: &str = "cs0006-build-dependency";
const OTHER: &str = "cs0006-restore-packages";
const SESSION: &str = "session-coverage";
const CS0006: &str = "error CS0006: Metadata file 'Strada.Modules.dll' could not be found";

fn rule(storage: &LearningStorage, id: &str, trigger: &str, action: &str) {
    store(
        storage,
        &instinct(&format!(
            r#""id":"{id}","name":"{id}","triggerPattern":"{trigger}","action":"{action}",
            "stats":{{"timesSuggested":6,"timesApplied":6,"timesFailed":0,"successRate":1,"averageExecutionMs":0}},
            "bayesianAlpha":4,"bayesianBeta":1"#
        )),
    );
}

fn taught(storage: &LearningStorage, id: &str) {
    rule(storage, id, "error CS0006", &format!("action of {id}"));
}

fn hook_rule(storage: &LearningStorage, id: &str) {
    rule(
        storage,
        id,
        CS0006,
        "Build the dependency project first, then re-run",
    );
}

fn shown(pipeline: &LearningPipeline, run: &str, ids: &[&str], at: f64) {
    pipeline.note_guidance_shown(&GuidanceShown {
        session_id: SESSION.into(),
        task_run_id: Some(run.into()),
        instinct_ids: ids.iter().map(|s| (*s).into()).collect(),
        shown_at: Some(at),
        exposure_run_id: None,
    });
}

fn coverage(storage: &LearningStorage) -> ExposureCoverage {
    exposure_coverage(storage, CoverageOptions::default()).unwrap()
}

fn windowed(
    storage: &LearningStorage,
    since_ms: Option<f64>,
    now: Option<f64>,
    retention_days: Option<f64>,
) -> ExposureCoverage {
    exposure_coverage(
        storage,
        CoverageOptions {
            since_ms,
            now,
            retention_days,
        },
    )
    .unwrap()
}

fn row(coverage: &ExposureCoverage, id: &str) -> ExposureCoverageRow {
    coverage
        .per_instinct
        .iter()
        .find(|r| r.instinct_id == id)
        .unwrap()
        .clone()
}

fn text(coverage: &ExposureCoverage) -> String {
    render_exposure_coverage(coverage).unwrap()
}

fn not_applied(pipeline: &LearningPipeline, id: &str, run: &str, at: f64) -> GuidanceJudgement {
    pipeline
        .note_guidance_not_applied(&GuidanceNotApplied {
            session_id: SESSION.into(),
            task_run_id: Some(run.into()),
            instinct_id: id.into(),
            exposed_at: Some(at),
            beta_delta: NON_APPLICATION_BETA,
            exposure_run_id: None,
        })
        .unwrap()
}

fn errored(output: &str) -> sb_contracts::learning::hooks::error_learning_hooks::ErrorContext {
    context("dotnet_build", output, SESSION)
}

mod an_exposure_nothing_judged {
    use super::*;

    #[test]
    fn is_a_row_on_disk_that_outlives_the_process_that_recorded_it() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            shown(
                &pipeline(&w.storage),
                "run-1",
                &[RULE],
                date_now() - 5_000.0,
            );
            // The daemon restarts: a counter in memory is gone, a row is not.
            w.storage.close().unwrap();
            let storage = w.open_at(&w.path);

            let found = coverage(&storage);
            assert!(found.measured);
            assert_eq!((found.shown, found.judged, found.unjudged), (1.0, 0.0, 1.0));
            assert_eq!(
                (row(&found, RULE).shown, row(&found, RULE).judged),
                (1.0, 0.0)
            );
            storage.close().unwrap();
        });
    }

    #[test]
    fn counts_one_exposure_per_run_however_often_the_same_run_is_told() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let pipeline = pipeline(&w.storage);
            let shown_at = date_now() - 5_000.0;
            for i in 0..4 {
                shown(&pipeline, "run-1", &[RULE], shown_at + f64::from(i));
            }
            shown(&pipeline, "run-2", &[RULE], shown_at + 1_000.0);

            let found = coverage(&w.storage);
            assert_eq!(found.shown, 2.0);
            assert_eq!(row(&found, RULE).first_shown_at, shown_at);
        });
    }

    #[test]
    fn is_judged_once_a_second_judgement_is_reported_not_applied() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            shown(
                &pipeline(&w.storage),
                "run-1",
                &[RULE],
                date_now() - 5_000.0,
            );
            let mark = |run: &str, judged_as| {
                w.storage
                    .mark_instinct_exposure_judged(&ExposureJudgement {
                        instinct_id: RULE.into(),
                        session_id: SESSION.into(),
                        task_run_id: Some(run.into()),
                        judged_as,
                        judged_at: None,
                    })
                    .unwrap()
            };

            assert!(mark("run-1", JudgedAs::NotApplied));
            assert!(!mark("run-1", JudgedAs::Credited));
            // An exposure nobody recorded is not invented by judging it.
            assert!(!mark("run-never-shown", JudgedAs::Credited));
            assert_eq!(coverage(&w.storage).shown, 1.0);
        });
    }
}

mod an_exposure_the_system_did_judge {
    use super::*;

    #[test]
    fn is_marked_judged_when_the_runs_credit_settles() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let pipeline = pipeline(&w.storage);
            let shown_at = date_now() - 5_000.0;
            shown(&pipeline, "run-1", &[RULE], shown_at);
            let mut used = event(SESSION, Some("run-1"), "dotnet_build", &[RULE]);
            used.timestamp = shown_at + 10.0;
            pipeline.note_applied_instinct_credit(&used).unwrap();
            settle(&pipeline, SESSION, true, Some(1.0), Some("run-1"));

            let found = coverage(&w.storage);
            assert_eq!((found.shown, found.judged, found.unjudged), (1.0, 1.0, 0.0));
        });
    }

    #[test]
    fn is_marked_judged_when_it_is_recorded_as_a_non_application() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let pipeline = pipeline(&w.storage);
            let shown_at = date_now() - 5_000.0;
            shown(&pipeline, "run-1", &[RULE], shown_at);
            assert_eq!(
                not_applied(&pipeline, RULE, "run-1", shown_at).as_str(),
                "recorded"
            );

            let found = coverage(&w.storage);
            assert_eq!((found.judged, found.unjudged), (1.0, 0.0));
        });
    }

    #[test]
    fn reports_the_mix_per_rule_so_one_rules_blind_spot_is_visible() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            taught(&w.storage, OTHER);
            let pipeline = pipeline(&w.storage);
            let shown_at = date_now() - 5_000.0;
            for run in ["run-1", "run-2", "run-3"] {
                shown(&pipeline, run, &[RULE, OTHER], shown_at);
            }
            not_applied(&pipeline, OTHER, "run-1", shown_at);

            let found = coverage(&w.storage);
            assert_eq!((found.shown, found.judged), (6.0, 1.0));
            assert_eq!(
                (row(&found, RULE).shown, row(&found, RULE).judged),
                (3.0, 0.0)
            );
            assert_eq!(
                (row(&found, OTHER).shown, row(&found, OTHER).judged),
                (3.0, 1.0)
            );
        });
    }
}

mod the_exposure_and_its_judgement_are_keyed_the_same_way {
    use super::*;

    #[test]
    fn judges_the_exposure_the_recovery_hook_recorded() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            hook_rule(&w.storage, RULE);
            let context = errored(CS0006);
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            assert!(offered(&offer).contains(&RULE.to_owned()));

            resolve(
                &hooks,
                reported(&context, &offer, "Removed the stale reference", Some(&[])),
            )
            .await;

            let found = coverage(&w.storage);
            assert_eq!((found.shown, found.judged), (1.0, 1.0));
        });
    }

    #[test]
    fn keeps_successive_recovery_episodes_apart_instead_of_collapsing_them() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            hook_rule(&w.storage, RULE);
            let started = date_now();
            for i in 0..3 {
                let context = errored(&format!("{CS0006} (attempt {i})"));
                let offer = hooks.on_before_error_analysis(&context).unwrap();
                assert!(!offer.suggestions.is_empty());
                resolve(
                    &hooks,
                    reported(&context, &offer, "Repaired another way", Some(&[])),
                )
                .await;
            }

            assert_eq!(row(&coverage(&w.storage), RULE).shown, 3.0);
            let recent = windowed(&w.storage, Some(started - 1_000.0), None, None);
            assert!(recent.measured);
            assert_eq!(row(&recent, RULE).shown, 3.0);
        });
    }
}

mod an_application_somebody_reported {
    use super::*;

    #[test]
    fn is_judged_not_left_as_an_unmeasured_exposure() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            hook_rule(&w.storage, RULE);
            let before = get(&w.storage, RULE).confidence;
            let context = errored(CS0006);
            let offer = hooks.on_before_error_analysis(&context).unwrap();

            let action = "Built the dependency project first";
            resolve(&hooks, reported(&context, &offer, action, Some(&[RULE]))).await;

            let found = coverage(&w.storage);
            assert_eq!((found.shown, found.judged, found.unjudged), (1.0, 1.0, 0.0));
            assert!(get(&w.storage, RULE).confidence > before);
        });
    }

    #[test]
    fn moves_the_confidence_once_not_twice() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            hook_rule(&w.storage, RULE);
            let context = errored(CS0006);
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            let action = "Built the dependency project first";
            resolve(&hooks, reported(&context, &offer, action, Some(&[RULE]))).await;
            let after_one = get(&w.storage, RULE).confidence;

            let rows = credits(&w.storage, RULE);
            assert_eq!(rows.len(), 1);
            assert!(rows[0].applied);
            assert!((rows[0].confidence_after - after_one).abs() < 1e-10);
        });
    }
}

mod an_application_report_that_is_not_usable {
    use super::*;

    #[test]
    fn treats_a_blank_id_as_incomplete_not_as_nothing_was_applied() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            hook_rule(&w.storage, RULE);
            let before = get(&w.storage, RULE).confidence;
            let context = errored(CS0006);
            let offer = hooks.on_before_error_analysis(&context).unwrap();

            resolve(
                &hooks,
                reported(&context, &offer, "Something happened", Some(&[" "])),
            )
            .await;

            assert_eq!(penalties(&w.storage, RULE), 0);
            assert!(get(&w.storage, RULE).confidence >= before);
            assert_eq!(coverage(&w.storage).unjudged, 1.0);
        });
    }

    #[test]
    fn still_honours_a_genuinely_empty_report() {
        with_world(|w| async move {
            let (_, hooks) = enabled_hooks(&w.storage);
            hook_rule(&w.storage, RULE);
            let context = errored(CS0006);
            let offer = hooks.on_before_error_analysis(&context).unwrap();
            resolve(
                &hooks,
                reported(&context, &offer, "Repaired another way", Some(&[])),
            )
            .await;
            assert_eq!(penalties(&w.storage, RULE), 1);
        });
    }
}

mod exposure_retention {
    use super::*;

    const DAY: f64 = 86_400_000.0;

    #[test]
    fn is_swept_by_the_pipelines_own_retention_pass() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let pipeline = pipeline(&w.storage);
            let now = date_now();
            shown(&pipeline, "old", &[RULE], now - 200.0 * DAY);
            shown(&pipeline, "new", &[RULE], now - 3_600_000.0);
            assert_eq!(coverage(&w.storage).shown, 2.0);

            let swept = pipeline.prune_exposures();
            assert_eq!(swept.deleted, 1.0);
            assert!(swept.retention_days > 0.0);
            assert_eq!(coverage(&w.storage).shown, 1.0);
        });
    }

    #[test]
    fn is_swept_by_the_periodic_pass_the_daemon_actually_runs_not_only_on_demand() {
        with_world(|w| async move {
            use_virtual_time();
            let mut config = test_config();
            config.detection_interval_ms = 50.0;
            config.evolution_interval_ms = 3_600_000.0;
            config.exposure_retention_days = 30.0;
            let swept = pipeline_with(&w.storage, config, None);
            let now = date_now();
            shown(&swept, "ancient", &[RULE], now - 400.0 * DAY);
            shown(&swept, "fresh", &[RULE], now - 60_000.0);
            taught(&w.storage, RULE);
            assert_eq!(coverage(&w.storage).shown, 2.0);

            swept.start(None);
            sleep(60.0).await;
            assert_eq!(coverage(&w.storage).shown, 1.0);
            swept.stop();
        });
    }

    #[test]
    fn states_the_retained_window_so_since_n_days_cannot_mislead() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let now = date_now();
            shown(&pipeline(&w.storage), "r", &[RULE], now - 3_600_000.0);

            let wide = windowed(&w.storage, Some(now - 365.0 * DAY), Some(now), Some(90.0));
            assert_eq!(wide.retention_days, Some(90.0));
            assert!(wide.window_exceeds_retention);
            assert!(text(&wide).contains("kept for 90 day"));
            assert!(text(&wide).contains("LESS than the window"));

            let inside = windowed(&w.storage, Some(now - 7.0 * DAY), Some(now), Some(90.0));
            assert!(!inside.window_exceeds_retention);
            assert!(text(&inside).contains("kept for 90 day(s), which covers this window"));
        });
    }
}

mod a_learning_db_written_before_the_exposure_log_existed {
    use super::*;

    #[test]
    fn opens_gains_the_table_and_records_exposures_from_then_on() {
        with_world(|w| async move {
            let path = w.dir.join("legacy-learning.db");
            w.raw(
                &path,
                &[(
                    "CREATE TABLE instinct_credit_log (
      id INTEGER PRIMARY KEY AUTOINCREMENT, instinct_id TEXT NOT NULL, session_id TEXT NOT NULL,
      task_run_id TEXT, success INTEGER NOT NULL, verdict_score REAL NOT NULL, source TEXT NOT NULL,
      confidence_before REAL NOT NULL, confidence_after REAL NOT NULL, status_at TEXT NOT NULL,
      timestamp INTEGER NOT NULL)",
                    Vec::new(),
                )],
            );
            let legacy = w.open_at(&path);
            assert!(!coverage(&legacy).measured);
            legacy
                .record_instinct_exposure(&ExposureEntry {
                    instinct_id: RULE.into(),
                    session_id: SESSION.into(),
                    task_run_id: Some("run-1".into()),
                    shown_at: date_now(),
                })
                .unwrap();
            let found = coverage(&legacy);
            assert!(found.measured);
            assert_eq!(found.unjudged, 1.0);
            legacy.close().unwrap();
        });
    }
}

mod the_report_names_what_it_measured {
    use super::*;

    const DAY: f64 = 86_400_000.0;

    #[test]
    fn says_not_measured_when_no_exposure_was_ever_recorded_never_none_unjudged() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let found = coverage(&w.storage);
            assert!(!found.measured);
            assert_eq!(found.shown, 0.0);
            let text = text(&found);
            assert!(text.contains("NOT MEASURED"));
            assert!(!text.contains(" 0 unjudged"));
            assert!(text.to_lowercase().contains("no exposure"));
        });
    }

    #[test]
    fn states_the_period_it_covers_and_excludes_what_falls_outside_it() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let pipeline = pipeline(&w.storage);
            let now = date_now();
            shown(&pipeline, "old", &[RULE], now - 90.0 * DAY);
            shown(&pipeline, "new", &[RULE], now - 3_600_000.0);

            let week = windowed(&w.storage, Some(now - 7.0 * DAY), Some(now), None);
            assert_eq!(week.shown, 1.0);
            let lower = text(&week).to_lowercase();
            assert!(["7d", "last 7", "since"].iter().any(|p| lower.contains(p)));
            assert!(text(&week).contains("1 exposure"));

            assert_eq!(windowed(&w.storage, None, Some(now), None).shown, 2.0);
        });
    }

    #[test]
    fn says_plainly_how_much_of_the_measurement_is_missing() {
        with_world(|w| async move {
            taught(&w.storage, RULE);
            let pipeline = pipeline(&w.storage);
            let shown_at = date_now() - 5_000.0;
            shown(&pipeline, "run-1", &[RULE], shown_at);
            shown(&pipeline, "run-2", &[RULE], shown_at);
            not_applied(&pipeline, RULE, "run-1", shown_at);

            let text = text(&coverage(&w.storage));
            assert!(text.contains("2 exposure"));
            assert!(text.contains('1'));
            let lower = text.to_lowercase();
            assert!(lower.contains("unjudged") || lower.contains("not judged"));
        });
    }
}
