//! The recorded refusals with no logger made (`getLoggerSafe` then hands out one that drops
//! every line): the command answers as recorded, and only the log lines are missing. A file of its
//! own, because the logger is the process's.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use std::path::PathBuf;

use sb_js::json::{self, Value};
use sb_replay::Outcome;
use sb_rt::Hooks;

fn without_log_lines(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|item| {
                    let first = item.as_array().and_then(|i| i.first());
                    first.and_then(Value::as_str).is_none_or(|k| *k != "log")
                })
                .map(without_log_lines)
                .collect(),
        ),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, item)| (key.clone(), without_log_lines(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[test]
fn a_refusal_is_answered_the_same_without_a_logger() {
    let dir = sb_replay::TempDir::new().unwrap();
    // Nothing writes it.
    let log = dir.join("log");
    std::fs::write(&log, "").unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-tasks/W8-TSK3/world.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let mut played = 0;
    for case in &cases {
        let Outcome::Ok(wanted) = &case.expect else {
            continue;
        };
        let text = |v: &Value| json::stringify(v).unwrap();
        if !text(wanted).contains("instance access refused") {
            continue;
        }
        played += 1;
        let trace = command_world::Trace::new(&log);
        let hooks = Hooks {
            rejection: Box::new(|_, _| {}),
            uncaught: Box::new(|_| {}),
            ..Hooks::default()
        };
        let got = sb_rt::run_with(hooks, command_world::play(case.input.clone(), trace)).unwrap();
        let wanted = without_log_lines(wanted);
        assert_eq!(text(&got), text(&wanted), "{}", case.name);
    }
    assert!(played > 0, "no recorded refusal");
}
