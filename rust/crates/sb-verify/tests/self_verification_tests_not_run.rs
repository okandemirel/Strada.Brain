//! `src/agents/autonomy/tests-not-run.test.ts`.

mod self_verification_common;

use sb_contracts::agents::providers::provider_core_interface::ToolResult;
use sb_js::json::Object;
use sb_verify::agents::autonomy::self_verification::{SelfVerification, looks_like_test_file};
use self_verification_common::*;

const SUITE: &str = "Assets/Modules/KilnModule/Tests/Runtime/KilnScheduleTests.cs";

/// A result with no call id and no error flag.
fn bare(content: &str, is_error: Option<bool>) -> ToolResult {
    ToolResult {
        tool_call_id: String::new().into(),
        content: content.into(),
        is_error,
        metadata: None,
    }
}

fn write(sv: &mut SelfVerification, path: &str) {
    let mut input = string_input("path", path);
    input.insert("content", "x");
    track(sv, "file_write", &input, &bare("File written", None));
}

fn verified_with(sv: &mut SelfVerification, tool: &str, ok: bool, input: &Object) {
    // A shell result carries the tool's own footer.
    let body = if ok { "passed" } else { "failed" };
    let content = if tool == "shell_exec" {
        let command = input
            .get("command")
            .and_then(|c| c.as_str())
            .map_or_else(String::new, |c| c.to_string_lossy());
        format!(
            "$ {command}\nExit code: {} | Duration: 1ms\n\n--- stdout ---\n{body}",
            u8::from(!ok)
        )
    } else {
        body.to_owned()
    };
    track(sv, tool, input, &bare(&content, Some(!ok)));
}

fn verified(sv: &mut SelfVerification, tool: &str) {
    verified_with(sv, tool, true, &Object::new());
}

fn green_thrice() -> SelfVerification {
    let mut sv = SelfVerification::new();
    write(&mut sv, SUITE);
    for _ in 0..3 {
        verified(&mut sv, "unity_playmode_verify");
    }
    sv
}

#[test]
fn still_wants_verification_after_a_clean_compile_of_changed_test_files() {
    let mut sv = SelfVerification::new();
    write(&mut sv, SUITE);
    verified(&mut sv, "unity_verify_change");

    // The compile cleared the compilable-changes flag; the tests are still unrun.
    assert!(sv.needs_verification());
    assert!(prompt(&mut sv).contains("TESTS NOT RUN"));
    assert!(prompt(&mut sv).contains("KilnScheduleTests.cs"));
}

#[test]
fn is_satisfied_once_a_tool_actually_runs_them() {
    let mut sv = SelfVerification::new();
    write(&mut sv, SUITE);
    verified(&mut sv, "unity_verify_change");
    verified(&mut sv, "unity_playmode_verify");

    assert!(!sv.needs_verification());
}

#[test]
fn does_not_gate_a_run_that_never_touched_a_test_file() {
    let mut sv = SelfVerification::new();
    write(&mut sv, "Assets/Modules/KilnModule/Scripts/KilnSchedule.cs");
    verified(&mut sv, "unity_verify_change");

    assert!(!sv.needs_verification());
}

#[test]
fn stops_asking_after_the_run_has_genuinely_tried_and_failed() {
    let mut sv = SelfVerification::new();
    write(&mut sv, SUITE);
    for _ in 0..3 {
        verified_with(&mut sv, "unity_playmode_verify", false, &Object::new());
    }

    // The build gate legitimately stays up; what must stop is this gate.
    assert!(!prompt(&mut sv).contains("TESTS NOT RUN"));
}

#[test]
fn does_not_claim_unverified_compilable_files_once_the_compile_has_passed() {
    let mut sv = SelfVerification::new();
    write(&mut sv, "Assets/Modules/KilnModule/Scripts/KilnSchedule.cs");
    write(&mut sv, SUITE);
    verified(&mut sv, "unity_verify_change");

    let text = prompt(&mut sv);
    assert!(text.contains("TESTS NOT RUN"));
    assert!(!text.contains("[VERIFICATION REQUIRED]"));
    assert!(!text.contains("without verifying"));
}

#[test]
fn does_not_claim_unverified_compilable_files_on_the_failing_tests_path_either() {
    let mut sv = SelfVerification::new();
    write(&mut sv, "Assets/Modules/KilnModule/Scripts/KilnSchedule.cs");
    verified(&mut sv, "unity_verify_change");
    track(
        &mut sv,
        "unity_playmode_verify",
        &Object::new(),
        &bare(
            "PlayMode verification FAILED: 3 of 41 tests failed",
            Some(false),
        ),
    );

    let text = prompt(&mut sv);
    assert!(text.contains("TESTS FAILING"));
    assert!(!text.contains("[VERIFICATION REQUIRED]"));
}

#[test]
fn counts_a_shell_test_runner_as_a_test_run() {
    let mut sv = SelfVerification::new();
    write(&mut sv, "src/agents/thing.test.ts");
    let input = string_input("command", "npx vitest run src/agents");
    verified_with(&mut sv, "shell_exec", true, &input);

    assert!(!sv.needs_verification());
}

#[test]
fn recognises_the_shapes_this_project_uses() {
    for (path, expected) in [
        ("Assets/Modules/X/Tests/Runtime/YTests.cs", true),
        // A stub or fixture living beside the tests: only the directory says so.
        ("Assets/Modules/X/Tests/Runtime/KilnScheduleStub.cs", true),
        ("Assets/Modules/X/Scripts/YTests.cs", true),
        ("src/thing.test.ts", true),
        ("Assets/Modules/X/Scripts/Services/YService.cs", false),
        // "Latest.cs" ends in "test" but is not a test file.
        ("Assets/Modules/X/Scripts/Latest.cs", false),
    ] {
        assert_eq!(looks_like_test_file(path).unwrap(), expected, "{path}");
    }
}

#[test]
fn still_gates_a_suite_that_turns_red_after_three_green_runs() {
    let mut sv = green_thrice();
    // A shell run's red is not an open error result: only the failing suite holds it.
    write(&mut sv, "Assets/Modules/KilnModule/Scripts/KilnSchedule.cs");
    verified(&mut sv, "unity_verify_change");
    let input = string_input("command", "dotnet test");
    verified_with(&mut sv, "shell_exec", false, &input);
    verified(&mut sv, "unity_verify_change");

    assert!(sv.needs_verification());
    assert!(prompt(&mut sv).contains("TESTS FAILING"));
}

#[test]
fn still_demands_a_test_written_after_three_green_runs() {
    let mut sv = green_thrice();
    write(
        &mut sv,
        "Assets/Modules/KilnModule/Tests/Runtime/KilnLoadTests.cs",
    );
    verified(&mut sv, "unity_verify_change");

    assert!(sv.needs_verification());
    assert!(prompt(&mut sv).contains("TESTS NOT RUN"));
}

#[test]
fn lets_a_run_go_after_three_red_runs_since_the_last_green_one() {
    let mut sv = green_thrice();
    write(&mut sv, SUITE);
    for _ in 0..3 {
        verified_with(&mut sv, "unity_playmode_verify", false, &Object::new());
    }

    assert!(!prompt(&mut sv).contains("TESTS NOT RUN"));
    assert!(!prompt(&mut sv).contains("TESTS FAILING"));
}
