//! `src/agents/autonomy/error-recovery-correlation.test.ts`, the engine's side: which exposure a
//! resolution closes and which the hooks are told to let go. The learning hooks and their storage
//! are a later wave's, so the shared fake stands in behind `ErrorLessons`; credit rows, stored
//! instincts, coverage and the hooks' own counts are theirs.

#![allow(clippy::unwrap_used)]

mod w4ver4_common;

use std::rc::Rc;

use sb_js::json::Value;
use sb_verify::agents::autonomy::error_recovery::*;
use w4ver4_common::{FakeLessons, Log, in_kernel, members, result_of, s};

const CS0006: &str =
    "Assets/App.cs(1,1): CS0006 — Metadata file 'Strada.Modules.dll' could not be found";
const RULE: &str = "cs0006-build-dependency";

fn engine(log: &Log) -> ErrorRecoveryEngine {
    let plan = members([("shown", Some(s(format!("[{RULE}]"))))]);
    let engine = ErrorRecoveryEngine::new();
    engine
        .enable_learning(
            Rc::new(FakeLessons::new(&plan, log.clone(), 0.0)),
            Some(ErrorRecoveryConfig {
                enable_learning: Some(true),
                session_id: Some("session-recovery".to_owned()),
                ..ErrorRecoveryConfig::default()
            }),
        )
        .unwrap();
    engine
}

fn fail(engine: &ErrorRecoveryEngine, content: &str) -> Option<ErrorAnalysis> {
    engine
        .analyze("dotnet_build", &result_of(content, true))
        .unwrap()
}

fn succeed(engine: &ErrorRecoveryEngine) {
    engine
        .analyze("dotnet_build", &result_of("Build succeeded", false))
        .unwrap();
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
        .unwrap_or_default()
}

/// What the engine told the hooks: `before`, `discard <id>` and `after <id> <derivation>`.
fn told(log: &Log) -> Vec<String> {
    log.entries()
        .iter()
        .filter_map(|entry| {
            let parts = entry.as_array()?;
            let tag = parts.first()?.as_str()?.to_string_lossy();
            match tag.as_str() {
                "before" => Some(tag),
                "discard" => Some(format!("discard {}", parts[1].as_str()?.to_string_lossy())),
                "after" => Some(format!(
                    "after {} {}",
                    text(&parts[2], "correlationId"),
                    text(&parts[2], "derivation")
                )),
                _ => None,
            }
        })
        .collect()
}

#[test]
fn correlates_with_the_exposure_the_same_engine_created() {
    in_kernel(async {
        let log = Log::default();
        let engine = engine(&log);
        let analysis = fail(&engine, CS0006).unwrap();
        assert!(analysis.recovery_injection.to_string_lossy().contains(RULE));

        // A millisecond later the engine carries its own correlation id.
        sb_rt::sleep(2.0).await;
        engine
            .record_resolution(ResolutionReport {
                tool_name: "dotnet_build".to_owned(),
                error_output: CS0006.into(),
                analysis,
                action: "Removed the stale reference from the csproj".into(),
                success: true,
                resolution_time_ms: None,
                attempts: None,
                applied_instinct_ids: Some(vec!["cs0006-remove-stale-reference".to_owned()]),
                task_run_id: None,
                correlation_id: None,
                derivation: None,
            })
            .await
            .unwrap();
        assert_eq!(told(&log), ["before", "after id-1 "]);
        // The exposure is closed: a later success reports nothing more.
        succeed(&engine);
        engine.flush_learning().await;
        assert_eq!(told(&log).len(), 2);
    });
}

#[test]
fn does_not_erase_a_newer_errors_correlation_when_an_older_resolution_drains() {
    in_kernel(async {
        let log = Log::default();
        let engine = engine(&log);
        fail(&engine, CS0006);
        succeed(&engine);
        // Failure B on the same tool, analysed while A's report is still in flight.
        fail(
            &engine,
            "Assets/Other.cs(9,4): CS0006 — Metadata file 'Strada.Other.dll' could not be found",
        );
        engine.flush_learning().await;
        succeed(&engine);
        engine.flush_learning().await;

        let told = told(&log);
        let reports: Vec<&String> = told.iter().filter(|t| t.starts_with("after")).collect();
        assert_eq!(
            reports,
            ["after id-1 observed-success", "after id-2 observed-success"]
        );
        assert!(!told.iter().any(|t| t.starts_with("discard")), "{told:?}");
    });
}

#[test]
fn is_reported_by_the_runtime_when_the_same_tool_succeeds_afterwards() {
    in_kernel(async {
        let log = Log::default();
        let engine = engine(&log);
        fail(&engine, CS0006);
        succeed(&engine);
        engine.flush_learning().await;
        assert_eq!(told(&log), ["before", "after id-1 observed-success"]);
        let entries = log.entries();
        let report = entries
            .iter()
            .filter_map(Value::as_array)
            .find(|e| e[0] == s("after"))
            .unwrap();
        // Nobody said which guidance was used, and no text was observed.
        assert!(report[2].get("appliedInstinctIds").is_none());
        assert_eq!(text(&report[2], "action"), "");
    });
}

fn variant(i: u32) -> String {
    format!("Assets/App{i}.cs(1,1): CS0006 — Metadata file 'Strada.Modules.dll' could not be found")
}

#[test]
fn failing_the_same_tool_three_times_then_succeeding_leaves_nothing_tracked() {
    in_kernel(async {
        let log = Log::default();
        let engine = engine(&log);
        for i in 0..3 {
            fail(&engine, &variant(i));
        }
        succeed(&engine);
        engine.flush_learning().await;
        // All three were shown and none was judged: two let go, the third reported.
        assert_eq!(
            told(&log),
            [
                "before",
                "before",
                "discard id-1",
                "before",
                "discard id-2",
                "after id-3 observed-success"
            ]
        );
    });
}

#[test]
fn a_repair_outside_the_link_window_releases_the_exposure() {
    in_kernel(async {
        let log = Log::default();
        let engine = engine(&log);
        fail(&engine, CS0006);
        sb_rt::sleep(121_000.0).await;
        succeed(&engine);
        engine.flush_learning().await;
        assert_eq!(told(&log), ["before", "discard id-1"]);
    });
}

#[test]
fn a_failure_with_no_analysis_is_never_recorded_as_shown_guidance() {
    let log = Log::default();
    let engine = engine(&log);
    // The output matches the rule but none of the runtime error shapes.
    let analysis = engine
        .analyze("shell_exec", &result_of(CS0006, true))
        .unwrap();
    assert_eq!(analysis, None);
    assert!(told(&log).is_empty());
}
