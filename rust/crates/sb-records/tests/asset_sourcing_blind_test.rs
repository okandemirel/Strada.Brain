//! Counterparts of `src/tasks/asset-sourcing-blind.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use sb_records::tasks::test_verdict::{
    TestEvidence, derive_test_verdict, detect_asset_sourcing_blind,
};

const DEAD: &str = "Error: The Unity account link expired or was revoked — re-run the Unity Link step. Detail: token refresh returned HTTP 412";
const MISSING: &str = "Unity account is not linked. Run the Unity Link step once (it opens the standard Unity sign-in dialog) so the headless path can refresh tokens.";

fn ran(content: &str, is_error: Option<bool>) -> TestEvidence {
    TestEvidence {
        content: content.into(),
        is_error,
        tool_name: Some("unity_test_run".to_owned()),
    }
}

fn blind(evidence: &[TestEvidence]) -> Option<String> {
    detect_asset_sourcing_blind(evidence)
        .unwrap()
        .map(|s| s.to_string_lossy())
}

#[test]
fn reads_the_tools_own_sentence_off_the_result() {
    let dead = blind(&[ran(DEAD, Some(true))]).unwrap();
    assert!(dead.contains("link expired or was revoked"));
    let missing = blind(&[ran(MISSING, Some(true))]).unwrap();
    assert!(missing.contains("is not linked"));
}

#[test]
fn is_undefined_when_no_tool_said_so() {
    let passed = ran("PlayMode verification passed: 3 of 3 tests passed", None);
    assert_eq!(blind(&[passed]), None);
    assert_eq!(blind(&[]), None);
}

#[test]
fn rides_the_verdict_even_when_no_test_ran() {
    let v = derive_test_verdict(&[ran(DEAD, Some(true))]).unwrap();
    assert_eq!(v.tests_green, None);
    let blind = v.asset_sourcing_blind.unwrap().to_string_lossy();
    assert!(blind.contains("re-run the Unity Link step"));
}

#[test]
fn does_not_disturb_a_real_test_verdict() {
    let v = derive_test_verdict(&[
        ran(DEAD, Some(true)),
        ran(
            "PlayMode verification passed: 3 of 3 tests passed (unfiltered — the whole PlayMode suite)",
            None,
        ),
    ])
    .unwrap();
    assert_eq!(v.tests_green, Some(true));
    assert_eq!(v.unfiltered, Some(true));
    assert!(v.asset_sourcing_blind.is_some());
}
