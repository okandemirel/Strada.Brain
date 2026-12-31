//! `src/core/real-tree-verifier.test.ts`, run against the compile rung the daemon stage
//! installs: the original pins the same rule with a copy of it.

#![allow(clippy::unwrap_used)]

mod w10_boot3_support;

use sb_app::core::bootstrap_stages::stage_runtime::guardian_wiring::make_guardian_verify;
use sb_daemon::daemon::real_tree_guardian::VerifierAnswer;
use w10_boot3_support::{Fake, run, shared};

fn classify(content: &str, is_error: bool) -> (bool, Option<bool>) {
    let (_, tools) = shared(Fake::says(&["unity_verify_change"], content, is_error));
    let verify = make_guardian_verify(tools);
    let answer: VerifierAnswer = run(async move { verify("/p".to_owned()).await }).unwrap();
    (answer.ok, answer.ran)
}

const UNMEASURED: (bool, Option<bool>) = (true, Some(false));
const RED: (bool, Option<bool>) = (false, Some(true));
const GREEN: (bool, Option<bool>) = (true, Some(true));

#[test]
fn treats_a_connection_loss_as_unmeasured_not_as_a_broken_tree() {
    let content =
        "Error in unity_verify_change (elapsed=1500ms): Connection lost. Input received: {}";
    assert_eq!(classify(content, true), UNMEASURED);
}

#[test]
fn treats_a_real_compile_failure_as_red() {
    let summary = "Headless compile failed with 2 error(s) (9 compile entries including warnings).";
    assert_eq!(classify(summary, true), RED);
    let line = "Assets/Modules/A.cs(3,5): error CS1061: no such member";
    assert_eq!(classify(line, true), RED);
}

#[test]
fn treats_a_failure_that_names_zero_errors_as_unmeasured() {
    let content = r#"{"status":"failed","mode":"offline","reason":"Headless compile failed with 0 error(s).","summary":{"compileErrors":0}}"#;
    assert_eq!(classify(content, true), UNMEASURED);
}

#[test]
fn treats_a_clean_run_as_green() {
    assert_eq!(
        classify("Headless compile succeeded (0 errors).", false),
        GREEN
    );
}
