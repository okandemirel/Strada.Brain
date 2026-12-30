//! `fixtures/sb-agent/W8-AG2/turn.ts`: whole turns through `handle_message`.

#![allow(clippy::unwrap_used, clippy::unimplemented)]

mod common;
mod memory;
mod turns;

use std::path::Path;

use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::{Outcome, TempDir};
use turns::turns;

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

/// The provider's copy of a message has no harness marks; the port's messages never carry them.
fn without_marks(mut expected: Value) -> Value {
    let Some(trace) = expected.get("trace").and_then(Value::as_array) else {
        return expected;
    };
    let trace = trace
        .iter()
        .map(|entry| {
            // A hashed entry has four parts and was stripped as it was recorded.
            let Some([kind, messages, tools, prompt]) = entry.as_array() else {
                return entry.clone();
            };
            if !matches!(
                kind.as_str().map(JsString::to_string_lossy).as_deref(),
                Some("chat" | "stream")
            ) {
                return entry.clone();
            }
            let messages = messages.as_array().unwrap().iter().map(|message| {
                let mut message = message.as_object().unwrap().clone();
                message.remove("taskTurn");
                message.remove("systemTurn");
                Value::Object(message)
            });
            array(vec![
                kind.clone(),
                array(messages.collect()),
                tools.clone(),
                prompt.clone(),
            ])
        })
        .collect();
    if let Value::Object(object) = &mut expected {
        object.insert("trace", array(trace));
    }
    expected
}

#[test]
fn the_recorded_turns_replay_equal() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/turn.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG2/turn.json");
    let mut cases = sb_replay::load(&fixture).unwrap();
    for case in &mut cases {
        if let Outcome::Ok(expected) = &case.expect {
            case.expect = Outcome::Ok(without_marks(expected.clone()));
        }
    }
    let report = sb_replay::replay(&cases, |case| {
        let input = case.input.clone();
        Outcome::Ok(
            sb_rt::run(async move {
                sb_rt::use_virtual_time();
                turns(input).await
            })
            .unwrap(),
        )
    });
    assert!(report.failed == 0, "{report}");
}
