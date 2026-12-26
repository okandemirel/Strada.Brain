//! `src/agents/autonomy/error-recovery-correlation.test.ts`, over the real hooks and storage.
//! `getStats().activeErrors` is the hooks' `active_error_count`; `unjudgedExposures` is left out of
//! the port (W5-26), so those assertions have no counterpart.

#![allow(clippy::unwrap_used)]

mod lrn3_hooks_support;

use std::rc::Rc;

use lrn3_hooks_support::*;
use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
use sb_learning::learning::storage::learning_storage::{ExposureFilter, LearningStorage};
use sb_rt::{sleep, use_virtual_time};
use sb_verify::agents::autonomy::error_recovery::*;

const CS0006: &str =
    "Assets/App.cs(1,1): CS0006 — Metadata file 'Strada.Modules.dll' could not be found";
const RULE: &str = "cs0006-build-dependency";
const OTHER_RULE: &str = "cs0006-remove-stale-reference";

fn taught_rule(storage: &LearningStorage, id: &str, action: &str) {
    store(
        storage,
        &instinct(&format!(
            r#""id":"{id}","name":"{id}","triggerPattern":"{CS0006}","action":"{action}",
            "stats":{{"timesSuggested":6,"timesApplied":6,"timesFailed":0,"successRate":1,"averageExecutionMs":0}},
            "bayesianAlpha":4,"bayesianBeta":1"#
        )),
    );
}

fn engine_over(storage: &LearningStorage) -> (ErrorRecoveryEngine, ErrorLearningHooks) {
    let hooks = hooks_over(storage, &pipeline(storage));
    let engine = ErrorRecoveryEngine::new();
    engine
        .enable_learning(
            Rc::new(hooks.clone()),
            Some(ErrorRecoveryConfig {
                enable_learning: Some(true),
                session_id: Some("session-recovery".to_owned()),
                ..ErrorRecoveryConfig::default()
            }),
        )
        .unwrap();
    (engine, hooks)
}

fn analyze(
    engine: &ErrorRecoveryEngine,
    tool: &str,
    content: &str,
    is_error: bool,
) -> Option<ErrorAnalysis> {
    let result = sb_contracts::agents::providers::provider_core_interface::ToolResult {
        tool_call_id: "t".into(),
        content: content.into(),
        is_error: Some(is_error),
        metadata: None,
    };
    engine.analyze(tool, &result).unwrap()
}

fn build(engine: &ErrorRecoveryEngine, content: &str) -> Option<ErrorAnalysis> {
    analyze(engine, "dotnet_build", content, true)
}

fn succeed(engine: &ErrorRecoveryEngine) {
    analyze(engine, "dotnet_build", "Build succeeded", false);
}

mod a_resolution_recorded_through_the_recovery_engine {
    use super::*;

    #[test]
    fn correlates_with_the_exposure_the_same_engine_created() {
        with_world(|w| async move {
            taught_rule(
                &w.storage,
                RULE,
                "Build the dependency project first, then re-run",
            );
            taught_rule(
                &w.storage,
                OTHER_RULE,
                "Remove the stale reference from the csproj",
            );
            let (engine, hooks) = engine_over(&w.storage);

            let analysis = build(&engine, CS0006).unwrap();
            assert!(analysis.recovery_injection.to_string_lossy().contains(RULE));

            // A millisecond later, as production would: the engine carries its own id.
            sleep(2.0).await;
            engine
                .record_resolution(ResolutionReport {
                    tool_name: "dotnet_build".to_owned(),
                    error_output: CS0006.into(),
                    analysis,
                    action: "Removed the stale reference from the csproj".into(),
                    success: true,
                    resolution_time_ms: None,
                    attempts: None,
                    applied_instinct_ids: Some(vec![OTHER_RULE.to_owned()]),
                    task_run_id: None,
                    correlation_id: None,
                    derivation: None,
                })
                .await
                .unwrap();

            // A row against the rule that was shown and demonstrably not used.
            assert_eq!(penalties(&w.storage, RULE), 1);
            assert_eq!(hooks.active_error_count(), 0);
        });
    }

    #[test]
    fn does_not_erase_a_newer_errors_correlation_when_an_older_resolution_drains() {
        with_world(|w| async move {
            taught_rule(
                &w.storage,
                RULE,
                "Build the dependency project first, then re-run",
            );
            let (engine, hooks) = engine_over(&w.storage);

            // Failure A, then A's repair lands: the report is scheduled, not yet run.
            build(&engine, CS0006);
            succeed(&engine);
            // Failure B on the same tool, analysed while A's report is still in flight.
            build(
                &engine,
                "Assets/Other.cs(9,4): CS0006 — Metadata file 'Strada.Other.dll' could not be found",
            );
            assert_eq!(hooks.active_error_count(), 2);

            engine.flush_learning().await;
            succeed(&engine);
            engine.flush_learning().await;

            assert_eq!(hooks.active_error_count(), 0);
        });
    }

    #[test]
    fn is_reported_by_the_runtime_when_the_same_tool_succeeds_afterwards() {
        with_world(|w| async move {
            taught_rule(
                &w.storage,
                RULE,
                "Build the dependency project first, then re-run",
            );
            let (engine, hooks) = engine_over(&w.storage);
            build(&engine, CS0006);
            assert_eq!(hooks.active_error_count(), 1);

            succeed(&engine);
            engine.flush_learning().await;

            assert_eq!(hooks.active_error_count(), 0);
            // Nobody said which guidance was used: no penalty, and no rule minted.
            assert!(credits(&w.storage, RULE).is_empty());
            let ids: Vec<String> = all(&w.storage).into_iter().map(|i| i.id).collect();
            assert_eq!(ids, [RULE]);
        });
    }
}

mod exposures_the_engine_can_no_longer_close {
    use super::*;

    #[test]
    fn failing_the_same_tool_three_times_then_succeeding_leaves_nothing_tracked() {
        with_world(|w| async move {
            taught_rule(
                &w.storage,
                RULE,
                "Build the dependency project first, then re-run",
            );
            let (engine, hooks) = engine_over(&w.storage);
            for i in 0..3 {
                build(
                    &engine,
                    &format!(
                        "Assets/App{i}.cs(1,1): CS0006 — Metadata file 'Strada.Modules.dll' could not be found"
                    ),
                );
            }
            succeed(&engine);
            engine.flush_learning().await;

            assert_eq!(hooks.active_error_count(), 0);
        });
    }

    #[test]
    fn a_repair_outside_the_link_window_releases_the_exposure() {
        with_world(|w| async move {
            use_virtual_time();
            taught_rule(
                &w.storage,
                RULE,
                "Build the dependency project first, then re-run",
            );
            let (engine, hooks) = engine_over(&w.storage);
            build(&engine, CS0006);
            sleep(121_000.0).await;
            succeed(&engine);
            engine.flush_learning().await;

            assert_eq!(hooks.active_error_count(), 0);
        });
    }

    #[test]
    fn a_failure_with_no_analysis_is_never_recorded_as_shown_guidance() {
        with_world(|w| async move {
            taught_rule(
                &w.storage,
                RULE,
                "Build the dependency project first, then re-run",
            );
            let (engine, hooks) = engine_over(&w.storage);
            // The output matches the rule but none of the runtime error shapes.
            let analysis = analyze(&engine, "shell_exec", CS0006, true);

            assert_eq!(analysis, None);
            assert_eq!(hooks.active_error_count(), 0);
            assert!(
                w.storage
                    .get_exposure_coverage(&ExposureFilter::default())
                    .unwrap()
                    .is_empty()
            );
        });
    }
}
