//! The Rust rules for Rust tests and pins against what the original said of the same change to a
//! TypeScript test (rust/fixtures/xtask/W12-GATE1/record.ts).

#![allow(clippy::unwrap_used)]

mod common;

use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use xtask::rust_reader::rewritten_assertions;
use xtask::test_integrity::{
    Direction, FileChange, Pin, Shape, find_weakening, pin_loosening, read_pin,
};

const PATH: &str = "rust/crates/sb-x/tests/f_test.rs";

fn field<'a>(input: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Object(object) = input else {
        return None;
    };
    object
        .iter()
        .find(|(k, _)| k.to_string_lossy() == key)
        .map(|(_, v)| v)
}

fn text(input: &Value, key: &str) -> Option<String> {
    match field(input, key) {
        Some(Value::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}

fn strings(found: Vec<String>) -> Value {
    Value::Array(
        found
            .into_iter()
            .map(|s| Value::String(s.replace(PATH, "F").as_str().into()))
            .collect(),
    )
}

fn run(case: &Case) -> Outcome {
    let input = &case.input;
    let (before, after) = (text(input, "before"), text(input, "after"));
    let found = match case.op.as_str() {
        "weakening" => {
            let removed_assertions = match (&before, &after) {
                (Some(before), Some(after)) => rewritten_assertions(PATH, before, after),
                _ => 0,
            };
            let changed = matches!(field(input, "sourceChanged"), Some(Value::Bool(true)));
            find_weakening(
                &[FileChange {
                    path: PATH.to_owned(),
                    before,
                    after,
                    removed_assertions,
                }],
                changed,
            )
        }
        "pin" => {
            let pin = Pin {
                file: "F",
                name: if text(input, "name").as_deref() == Some("BASELINE") {
                    "BASELINE"
                } else {
                    "PINNED_NONE"
                },
                shape: Shape::Rust,
                direction: if text(input, "direction").as_deref() == Some("up") {
                    Direction::Up
                } else {
                    Direction::Down
                },
            };
            let before = read_pin(before.as_deref(), &pin);
            let after = read_pin(after.as_deref(), &pin);
            pin_loosening(&pin, before.as_ref(), after.as_ref())
        }
        other => panic!("unknown op {other}"),
    };
    Outcome::Ok(strings(found))
}

#[test]
fn rust_changes_are_judged_in_the_originals_words() {
    let fixture = common::repository().join("rust/fixtures/xtask/W12-GATE1/cases.json");
    assert_replay(&fixture, run);
}
