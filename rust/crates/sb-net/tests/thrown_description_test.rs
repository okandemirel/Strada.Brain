//! `src/common/thrown-description.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::json;
use sb_js::len16;
use sb_net::common::fetch_with_retry::describe_thrown;
use sb_net::net::{ErrorInfo, Thrown};

fn value(text: &str) -> Thrown {
    Thrown::Value(json::parse(text).unwrap())
}

fn described(thrown: &Thrown) -> String {
    describe_thrown(thrown).to_string_lossy()
}

#[test]
fn unwraps_the_cause_fetch_hides_the_real_reason_in() {
    let cause = Thrown::coded(
        "Error",
        "connect ECONNREFUSED 127.0.0.1:443",
        "ECONNREFUSED",
    );
    let error = Thrown::from(ErrorInfo {
        name: "TypeError".to_owned(),
        message: "fetch failed".into(),
        cause: Some(cause),
        ..ErrorInfo::default()
    });
    let said = described(&error);
    assert!(said.contains("fetch failed"));
    assert!(said.contains("ECONNREFUSED"));
}

#[test]
fn never_renders_an_object_as_object_object() {
    let thrown = value(r#"{"errno":-61,"code":"ECONNREFUSED","syscall":"connect"}"#);
    assert!(!described(&thrown).contains("[object Object]"));
    assert!(described(&thrown).contains("ECONNREFUSED"));
}

#[test]
fn keeps_a_plain_error_s_message() {
    assert!(described(&Thrown::error("socket hang up")).contains("socket hang up"));
}

#[test]
fn says_something_for_the_shapes_with_nothing_to_say() {
    let odd = [
        Thrown::Undefined,
        value("null"),
        value(r#""""#),
        value("{}"),
        value("42"),
    ];
    for thrown in odd {
        assert!(
            !described(&thrown).is_empty(),
            "nothing said for {thrown:?}"
        );
    }
}

#[test]
fn does_not_let_a_huge_object_flood_the_log() {
    let huge = value(&format!(r#"{{"blob":"{}"}}"#, "x".repeat(10_000)));
    assert!(len16(&described(&huge)) < 400);
}
