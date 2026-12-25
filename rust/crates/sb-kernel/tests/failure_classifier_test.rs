//! `agents/failure-classifier.test.ts`. The classification's `errorCode` is left out.

use sb_contracts::agents::agent_state::StepResult;
use sb_kernel::agents::failure_classifier::*;

fn step(summary: &str) -> StepResult {
    StepResult {
        tool_name: "test-tool".to_owned(),
        success: false,
        summary: summary.into(),
        timestamp: 0.0,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

fn kind(summary: &str) -> FailureType {
    classify_failure(&step(summary)).r#type
}

fn replan(summaries: &[&str]) -> bool {
    let steps: Vec<StepResult> = summaries.iter().map(|s| step(s)).collect();
    should_force_replan(&steps)
}

#[test]
fn classifies_cs_errors_as_compilation() {
    assert_eq!(kind("error CS1002: ; expected"), FailureType::Compilation);
}

#[test]
fn classifies_msb_errors_as_compilation() {
    assert_eq!(
        kind("MSB4018: The build task failed"),
        FailureType::Compilation
    );
}

#[test]
fn classifies_test_failures_as_test() {
    assert_eq!(
        kind("FAIL: SomeTest - Expected 5 but Actual was 3"),
        FailureType::Test
    );
}

#[test]
fn classifies_assert_failures_as_test() {
    assert_eq!(kind("Assert.AreEqual failed"), FailureType::Test);
}

#[test]
fn classifies_enoent_as_environment() {
    assert_eq!(
        kind("ENOENT: no such file or directory"),
        FailureType::Environment
    );
}

#[test]
fn classifies_eacces_as_environment() {
    assert_eq!(kind("EACCES: permission denied"), FailureType::Environment);
}

#[test]
fn classifies_null_reference_exception_as_runtime() {
    assert_eq!(
        kind("NullReferenceException: Object reference not set"),
        FailureType::Runtime
    );
}

#[test]
fn classifies_stack_overflow_as_runtime() {
    assert_eq!(
        kind("StackOverflow detected in method Foo"),
        FailureType::Runtime
    );
}

#[test]
fn classifies_unknown_errors_as_unknown() {
    assert_eq!(kind("something went wrong somehow"), FailureType::Unknown);
}

#[test]
fn replans_after_3_consecutive_same_type_failures() {
    assert!(replan(&[
        "error CS1002: ; expected",
        "error CS0246: type not found",
        "error CS0103: name does not exist",
    ]));
}

#[test]
fn does_not_replan_for_mixed_failure_types() {
    assert!(!replan(&[
        "error CS1002: ; expected",
        "ENOENT: no such file",
        "error CS0246: type not found",
    ]));
}

#[test]
fn does_not_replan_for_fewer_than_3_failures() {
    assert!(!replan(&[
        "error CS1002: ; expected",
        "error CS0246: type not found",
    ]));
}

#[test]
fn only_considers_the_last_3_steps() {
    assert!(replan(&[
        "ENOENT: no such file",
        "error CS1002: ; expected",
        "error CS0246: type not found",
        "error CS0103: name does not exist",
    ]));
}
