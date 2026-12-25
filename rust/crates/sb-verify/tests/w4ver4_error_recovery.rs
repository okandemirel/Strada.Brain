//! `src/agents/autonomy/error-recovery.test.ts`. The learning hooks are a later wave's: the
//! shared fake stands in behind `ErrorLessons`. `disableLearning` is not ported, and the pattern
//! memory's lookup always answers "".

#![allow(clippy::unwrap_used)]

mod w4ver4_common;

use std::rc::Rc;

use sb_verify::agents::autonomy::error_recovery::*;
use w4ver4_common::{FakeLessons, Log, in_kernel, members, result_of, s};

const CS0246: &str = "\n### Errors\n  Assets/Test.cs(10,20): CS0246 — The type or namespace name 'MyClass' could not be found\n";

fn analyze(tool: &str, content: &str, is_error: bool) -> Option<ErrorAnalysis> {
    ErrorRecoveryEngine::new()
        .analyze(tool, &result_of(content, is_error))
        .unwrap()
}

fn summary(analysis: &ErrorAnalysis) -> String {
    analysis.summary.to_string_lossy()
}

fn lessons(log: &Log) -> Rc<FakeLessons> {
    let plan = members([("shown", Some(s("")))]);
    Rc::new(FakeLessons::new(&plan, log.clone(), 0.0))
}

fn learning(log: &Log) -> ErrorRecoveryEngine {
    let engine = ErrorRecoveryEngine::new();
    engine
        .enable_learning(
            lessons(log),
            Some(ErrorRecoveryConfig {
                session_id: Some("test-session".to_owned()),
                ..ErrorRecoveryConfig::default()
            }),
        )
        .unwrap();
    engine
}

#[test]
fn should_return_null_for_successful_tool_result() {
    assert_eq!(analyze("dotnet_build", "Build succeeded", false), None);
}

#[test]
fn should_analyze_build_errors() {
    let content = "\n### Errors\n  Assets/Test.cs(10,20): CS0246 — The type or namespace name 'MyClass' could not be found\n  Assets/Test2.cs(15,10): CS0103 — The name 'variable' does not exist in the current context\n";
    let analysis = analyze("dotnet_build", content, true).unwrap();
    assert!(analysis.has_errors);
    assert_eq!(analysis.error_count, 2.0);
    assert!(summary(&analysis).contains("missing type"));
    assert!(summary(&analysis).contains("undefined symbol"));
}

#[test]
fn should_analyze_test_failures() {
    let content = "\nTest Run Summary\n  Total tests: 10\n  Failed: 2\n\nFAILED\n  ✗ TestMethod1\n  ✗ TestMethod2\n";
    let analysis = analyze("dotnet_test", content, true).unwrap();
    assert_eq!(analysis.error_count, 2.0);
    assert!(summary(&analysis).contains("test failure"));
}

#[test]
fn should_detect_runtime_errors() {
    let content = "Unhandled Exception: System.NullReferenceException: Object reference not set";
    let analysis = analyze("shell_exec", content, true).unwrap();
    assert!(summary(&analysis).contains("runtime"));
}

#[test]
fn should_handle_generic_tool_errors() {
    let analysis = analyze("custom_tool", "Something went wrong", true).unwrap();
    assert_eq!(analysis.error_count, 1.0);
}

#[test]
fn should_categorize_code_as_expected() {
    for (code, expected) in [
        ("CS0246", "missing_type"),
        ("CS0103", "undefined_symbol"),
        ("CS1061", "missing_member"),
        ("CS0029", "type_mismatch"),
        ("CS1002", "syntax"),
        ("CS0012", "missing_reference"),
        ("CS0101", "duplicate"),
        ("CS0122", "access"),
        ("CS0115", "override"),
        ("CS8600", "null_safety"),
    ] {
        let content = format!("Assets/Test.cs(10,20): {code} — Error message");
        let analysis = analyze("dotnet_build", &content, true).unwrap();
        let shown = expected.replace('_', " ");
        assert!(summary(&analysis).contains(&shown), "{code}: {analysis:?}");
    }
}

#[test]
fn should_include_recovery_steps_in_analysis() {
    let injection = analyze("dotnet_build", CS0246, true)
        .unwrap()
        .recovery_injection
        .to_string_lossy();
    for part in [
        "[ERROR RECOVERY ANALYSIS]",
        "[RECOVERY STEPS]",
        "Add the correct 'using' directive",
    ] {
        assert!(injection.contains(part), "{part}\n{injection}");
    }
}

#[test]
fn should_start_with_learning_disabled() {
    assert!(!ErrorRecoveryEngine::new().is_learning_enabled());
}

#[test]
fn should_enable_learning() {
    let log = Log::default();
    assert!(learning(&log).is_learning_enabled());
    assert_eq!(log.entries(), [s("enable")]);
}

/// `disableLearning` is not ported: what it leaves, learning off, is reached by the
/// configuration.
#[test]
fn should_disable_learning() {
    let log = Log::default();
    let engine = learning(&log);
    engine
        .enable_learning(
            lessons(&log),
            Some(ErrorRecoveryConfig {
                enable_learning: Some(false),
                ..ErrorRecoveryConfig::default()
            }),
        )
        .unwrap();
    assert!(!engine.is_learning_enabled());
}

#[test]
fn should_record_resolution_when_learning_is_enabled() {
    in_kernel(async {
        let log = Log::default();
        let engine = learning(&log);
        engine
            .record_resolution(ResolutionReport {
                tool_name: "dotnet_build".to_owned(),
                error_output: "CS0246: Type not found".into(),
                analysis: ErrorAnalysis {
                    has_errors: true,
                    error_count: 1.0,
                    summary: "1 missing_type".into(),
                    recovery_injection: "test".into(),
                    learned_solutions: None,
                    signature: None,
                },
                action: "Add using MyNamespace;".into(),
                success: true,
                resolution_time_ms: Some(1000.0),
                attempts: Some(1.0),
                applied_instinct_ids: None,
                task_run_id: None,
                correlation_id: None,
                derivation: None,
            })
            .await
            .unwrap();
        let reported = log
            .entries()
            .iter()
            .filter(|e| e.as_array().is_some_and(|a| a[0] == s("after")))
            .count();
        assert_eq!(reported, 1);
    });
}

#[test]
fn should_include_learned_solutions_when_learning_is_enabled() {
    let engine = learning(&Log::default());
    let analysis = engine
        .analyze("dotnet_build", &result_of(CS0246, true))
        .unwrap()
        .unwrap();
    // It may be empty, but it is set.
    assert!(analysis.learned_solutions.is_some());
}
