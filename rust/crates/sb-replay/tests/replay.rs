//! The harness replays cases recorded from the TypeScript, and reports the first difference.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay, load, parse_fixture, replay, to_number};

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-replay/truncate.json")
}

/// `truncateText` of `src/common/text-formatting.ts`, enough of it to prove the harness on a
/// real function; the unit that ports that file owns the product code. A case is
/// `[text, maxLength, marker, reserveMarkerSpace?, [[boundary, minRatio | null], ...]?]`.
fn truncate(case: &Case) -> Outcome {
    let args = case.input.as_array().unwrap_or_default();
    let string = |i: usize| {
        args.get(i)
            .and_then(Value::as_str)
            .cloned()
            .unwrap_or_default()
    };
    let (text, marker) = (string(0), string(2));
    let max = args.get(1).map_or(0.0, to_number) as i64;
    if text.len() as i64 <= max {
        return Outcome::ok(text);
    }
    let reserve = args.get(3).and_then(Value::as_bool) == Some(true);
    let budget = if reserve {
        max - marker.len() as i64
    } else {
        max
    };
    let found = args
        .get(4)
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .find_map(|boundary| {
            let parts = boundary.as_array()?;
            let needle = parts.first()?.as_str()?;
            // `lastIndexOf` reads a negative start as 0.
            let from = usize::try_from(budget.max(0)).ok()?;
            let position = text.last_index_of(needle, Some(from))?;
            let gate = parts.get(1).and_then(Value::as_number);
            gate.is_none_or(|ratio| position as f64 >= budget as f64 * ratio)
                .then_some(position as i64)
        });
    let mut out = text.substring(0, Some(found.unwrap_or(budget)));
    out.push(&marker);
    Outcome::ok(out)
}

#[test]
fn replays_cases_recorded_from_the_typescript() {
    let report = assert_replay(&fixture(), truncate);
    assert_eq!(report.total, 18);
}

#[test]
fn prints_the_first_difference() {
    let cases = load(&fixture()).unwrap();
    let report = replay(&cases, |case| match truncate(case) {
        // Drops the marker: what a wrong port would do.
        Outcome::Ok(Value::String(ref s)) if s.len() > 5 => Outcome::ok(s.slice(0, Some(-3))),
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
    assert!(
        report
            .first
            .unwrap()
            .contains("the Rust side panicked: boom")
    );
}

#[test]
fn a_fixture_without_an_outcome_is_refused() {
    let error = parse_fixture(r#"{"cases":[{"name":"x","op":"y"}]}"#).unwrap_err();
    assert_eq!(
        error.to_string(),
        "not a fixture: case 0: wants one of \"ok\" and \"err\""
    );
}

#[test]
fn a_negative_zero_is_not_zero() {
    let cases = parse_fixture(
        r#"{"cases":[
          {"name":"zero","op":"f","in":1,"ok":0},
          {"name":"negative zero","op":"f","in":2,"ok":{"$js":"-0"}},
          {"name":"inside","op":"f","in":3,"ok":{"a":[0]}}
        ]}"#,
    )
    .unwrap();
    let port = |zero: f64| {
        replay(&cases, move |case| match case.name.as_str() {
            "inside" => Outcome::ok(sb_replay::object([("a", vec![zero].into())])),
            _ => Outcome::ok(zero),
        })
    };
    assert_eq!(port(0.0).failed, 1);
    assert_eq!(port(-0.0).failed, 2);
}

#[test]
fn a_lone_surrogate_in_a_message_is_not_a_replacement_character() {
    let fixture = r#"{"cases":[{"name":"n","op":"o","ok":null},
        {"name":"lone","op":"o","err":{"name":"TypeError","message":"\ud800 lone"}}]}"#;
    let cases = parse_fixture(fixture).unwrap();
    let report = replay(&cases, |case| match case.name.as_str() {
        "n" => Outcome::Ok(Value::Null),
        _ => Outcome::error("TypeError", "\u{FFFD} lone"),
    });
    assert_eq!(report.failed, 1, "{report}");
}
