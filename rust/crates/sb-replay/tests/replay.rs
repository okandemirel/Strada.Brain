//! The harness replays cases recorded from the TypeScript, and reports the first difference.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, load, parse_fixture, replay, to_number};

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-replay/truncate.json")
}

/// A stand-in for `truncateText` with only a marker: enough to drive the harness.
fn truncate(case: &Case) -> Outcome {
    let args = case.input.as_array().unwrap_or_default();
    let text = args
        .first()
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default();
    let max = args.get(1).map_or(0.0, to_number) as i64;
    if text.len() as i64 <= max {
        return Outcome::ok(text);
    }
    let mut out = text.substring(0, Some(max));
    out.push(
        args.get(2)
            .and_then(Value::as_str)
            .unwrap_or(&JsString::new()),
    );
    Outcome::ok(out)
}

#[test]
fn replays_cases_recorded_from_the_typescript() {
    let report = assert_replay(&fixture(), truncate);
    assert_eq!(report.total, 9);
}

#[test]
fn prints_the_first_difference() {
    let cases = load(&fixture()).unwrap();
    let report = replay(&cases, |case| match truncate(case) {
        // Drops the marker: what a wrong port would do.
        Outcome::Ok(Value::String(s)) if s.len() > 5 => Outcome::ok(s.slice(0, Some(-3))),
        other => other,
    });
    assert!(report.failed > 0);
    let first = report.first.unwrap();
    assert!(
        first.starts_with(r#"case 2 "truncate "exactly ten" to 11""#),
        "{first}"
    );
    assert!(
        first.contains("at $.ok: the original gave \"exactly ten\""),
        "{first}"
    );
}

#[test]
fn a_thrown_error_and_a_panic_are_outcomes() {
    let cases = parse_fixture(
        r#"{"cases":[
          {"name":"throws","op":"f","in":1,"err":{"name":"RangeError","message":"no"}},
          {"name":"panics","op":"g","in":2,"ok":{"b":1,"a":2}},
          {"name":"order","op":"h","in":3,"ok":{"b":1,"a":2}}
        ]}"#,
    )
    .unwrap();
    let report = replay(&cases, |case| match case.op.as_str() {
        "f" => Outcome::error("RangeError", "no"),
        "g" => panic!("boom"),
        _ => Outcome::ok(sb_js::json::parse(r#"{"a":2,"b":1}"#).unwrap()),
    });
    assert_eq!((report.total, report.failed), (3, 2));
    assert!(report.first.unwrap().contains("the Rust side panicked"));
}

#[test]
fn a_fixture_without_an_outcome_is_refused() {
    let error = parse_fixture(r#"{"cases":[{"name":"x","op":"y"}]}"#).unwrap_err();
    assert_eq!(
        error.to_string(),
        "not a fixture: case 0: wants one of \"ok\" and \"err\""
    );
}
