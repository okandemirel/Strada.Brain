//! The cases of `src/campaign/producer-failure.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_acceptance::campaign::producer_failure::{ProducerFailure, receipt_of_failure};
use sb_js::json::{self, Value};

/// The receipt of a thrown value written as JSON.
fn of(thrown: &str) -> Option<String> {
    let thrown = json::parse(thrown).unwrap();
    receipt_of_failure(thrown.get("receipt")).map(|r| r.to_string_lossy())
}

#[test]
fn returns_the_receipt_a_failure_carried_and_the_failure_is_still_a_failure() {
    let failure = ProducerFailure::new(
        "the player was killed at its deadline",
        Some(r#"{"schemaVersion":1}"#.into()),
    );
    let as_error: &dyn std::error::Error = &failure;
    assert_eq!(
        as_error.to_string(),
        "the player was killed at its deadline"
    );
    assert_eq!(
        receipt_of_failure(failure.receipt_property().as_ref()),
        Some(r#"{"schemaVersion":1}"#.into())
    );
}

#[test]
fn reads_a_failure_that_crossed_a_boundary_which_lost_its_prototype() {
    assert_eq!(
        of(r#"{"message":"killed","receipt":"{\"schemaVersion\":1}"}"#).as_deref(),
        Some(r#"{"schemaVersion":1}"#)
    );
}

#[test]
fn invents_nothing_no_receipt_a_blank_one_or_a_receipt_that_is_not_text() {
    let none = ProducerFailure::new("no evidence", None);
    assert_eq!(receipt_of_failure(none.receipt_property().as_ref()), None);
    assert_eq!(of(r#"{"message":"an ordinary failure"}"#), None);
    assert_eq!(of(r#"{"receipt":"   "}"#), None);
    assert_eq!(of(r#"{"receipt":{"schemaVersion":1}}"#), None);
    assert_eq!(of(r#""a string, not a failure""#), None);
    assert_eq!(of("null"), None);
    assert_eq!(receipt_of_failure(Some(&Value::Undefined)), None);
}
