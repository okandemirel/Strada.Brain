//! Counterparts of `src/tasks/test-verdict-scope.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_contracts::tasks::test_verdict::TaskTestVerdict;
use sb_records::tasks::test_verdict::{TestEvidence, derive_test_verdict};

fn verdict(contents: &[&str]) -> TaskTestVerdict {
    let evidence: Vec<TestEvidence> = contents
        .iter()
        .map(|content| TestEvidence {
            content: (*content).into(),
            is_error: None,
            tool_name: Some("unity_test_run".to_owned()),
        })
        .collect();
    derive_test_verdict(&evidence).unwrap()
}

#[test]
fn reads_unfiltered_off_the_winning_line() {
    let v = verdict(&[
        "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole PlayMode suite)",
    ]);
    assert_eq!(v.tests_green, Some(true));
    assert_eq!(v.unfiltered, Some(true));
}

#[test]
fn marks_a_filtered_green_as_filtered() {
    let v =
        verdict(&["PlayMode verification passed: 2 of 2 tests passed (filter: QuarryRoundTests)"]);
    assert_eq!(v.tests_green, Some(true));
    assert_eq!(v.unfiltered, Some(false));
}

#[test]
fn leaves_the_scope_undefined_when_the_line_says_neither() {
    assert_eq!(verdict(&["All 42 tests passed"]).unfiltered, None);
}

#[test]
fn names_the_failing_tests_from_the_red_line_itself() {
    let v = verdict(&[concat!(
        "PlayMode verification FAILED: 2 of 83 tests failed (unfiltered — the whole PlayMode suite). ",
        "Kestrel.Quarry.PlayModeTests.QuarryRoundTests.LastCartLost_EndsTheRound",
    )]);
    assert_eq!(v.tests_green, Some(false));
    assert_eq!(
        v.failed_tests,
        Some(vec![
            "Kestrel.Quarry.PlayModeTests.QuarryRoundTests.LastCartLost_EndsTheRound".to_owned()
        ])
    );
}

#[test]
fn never_names_a_test_from_a_line_that_is_not_the_red_one() {
    let body = [
        "PlayMode verification FAILED: 1 of 3 tests failed (unfiltered — the whole PlayMode suite). Game.Tests.BoardTests.Clears",
        "Game.Tests.BoardTests.Spawns ... PASSED",
        "Game.Tests.BoardTests.Scores ... PASSED",
    ]
    .join("\n");
    let v = verdict(&[&body]);
    assert_eq!(
        v.failed_tests,
        Some(vec!["Game.Tests.BoardTests.Clears".to_owned()])
    );
}

#[test]
fn bounds_the_list_and_counts_the_rest() {
    let names: Vec<String> = (0..8)
        .map(|i| format!("Game.Tests.Fixture.Test{i}"))
        .collect();
    let v = verdict(&[&format!(
        "PlayMode verification FAILED: 8 of 9 tests failed. {}",
        names.join(" ")
    )]);
    assert_eq!(v.failed_tests.map(|f| f.len()), Some(5));
    assert_eq!(v.failed_tests_omitted, Some(3.0));
}

#[test]
fn names_nothing_on_a_green_run() {
    let v = verdict(&["All 42 tests passed. Game.Tests.BoardTests.Clears"]);
    assert_eq!(v.failed_tests, None);
}

#[test]
fn takes_the_scope_from_the_last_observation_not_the_body() {
    let v = verdict(&[
        "PlayMode verification passed: 2 of 2 tests passed (filter: WinLoss)",
        "PlayMode verification passed: 83 of 83 tests passed (unfiltered — the whole PlayMode suite)",
    ]);
    assert_eq!(v.unfiltered, Some(true));
}
