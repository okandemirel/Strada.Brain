//! Replays what `record.ts` and `check.ts` in `rust/fixtures/sb-learning/W5-LRN2/` recorded from
//! the original.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_methods,
    clippy::panic,
    clippy::string_slice
)]

#[path = "common/records.rs"]
mod records;

#[path = "lrn2_replay_support/mod.rs"]
mod support;

use std::path::{Path, PathBuf};

use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-learning/W5-LRN2")
        .join(name)
}

/// Members sorted: the order of an object's members is compared where it is stored, as text.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut members: Vec<_> = object
                .iter()
                .filter(|(_, v)| !matches!(v, Value::Undefined))
                .map(|(k, v)| (k.clone(), sorted(v)))
                .collect();
            members.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(members.into_iter().collect::<Object>())
        }
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

fn check(name: &str) {
    let cases = sb_replay::load(&fixture(name)).unwrap();
    let cases: Vec<Case> = cases
        .into_iter()
        .map(|mut case| {
            if let Outcome::Ok(value) = &case.expect {
                case.expect = Outcome::Ok(sorted(value));
            }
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
fn check_cases_replay_equal() {
    check("check.json");
}
