//! Replays what `record.ts` in `rust/fixtures/sb-prompt/W6-PRM/` recorded from the original.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::panic,
    clippy::unimplemented,
    clippy::string_slice
)]

#[path = "replay_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome};

/// The log is the process's: one replay at a time reads it.
static LOG: Mutex<()> = Mutex::new(());

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-prompt/W6-PRM")
        .join(name)
}

/// Members sorted, absent ones dropped: a fixture's object went through JSON. The log lines keep
/// their member order, which the log file shows.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut members: Vec<_> = object
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Undefined))
                .map(|(k, v)| {
                    let v = if *k == "logs" { v.clone() } else { sorted(v) };
                    (k.clone(), v)
                })
                .collect();
            members.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(members.into_iter().collect::<Object>())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

/// The values JSON cannot hold, back from their `$js` form.
fn decoded(value: &Value) -> Value {
    match value {
        Value::Object(object) => match object.get("$js").and_then(Value::as_str) {
            Some(kind) => match kind.to_string_lossy().as_str() {
                "undefined" => Value::Undefined,
                "NaN" => Value::Number(f64::NAN),
                "Infinity" => Value::Number(f64::INFINITY),
                "-Infinity" => Value::Number(f64::NEG_INFINITY),
                _ => Value::Number(-0.0),
            },
            None => Value::Object(
                object
                    .iter()
                    .map(|(k, v)| (k.clone(), decoded(v)))
                    .collect::<Object>(),
            ),
        },
        Value::Array(items) => Value::Array(items.iter().map(decoded).collect()),
        other => other.clone(),
    }
}

fn check(name: &str) {
    let _one = LOG
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    support::start_logger();
    let cases = sb_replay::load(&fixture(name)).unwrap();
    let cases: Vec<Case> = cases
        .into_iter()
        .map(|mut case| {
            if let Outcome::Ok(value) = &case.expect {
                case.expect = Outcome::Ok(sorted(value));
            }
            case.input = decoded(&case.input);
            case
        })
        .collect();
    let report = sb_replay::replay(&cases, |case| match support::run(&case.op, &case.input) {
        Outcome::Ok(value) => Outcome::Ok(sorted(&value)),
        thrown => thrown,
    });
    assert!(report.failed == 0, "{name}: {report}");
}

#[test]
fn recorded_cases_replay_equal() {
    check("scenarios.json");
}

#[test]
fn held_out_cases_replay_equal() {
    check("heldout.json");
}

#[test]
fn checker_cases_replay_equal() {
    check("checker.json");
}
