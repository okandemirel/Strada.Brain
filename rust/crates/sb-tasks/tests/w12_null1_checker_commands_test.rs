//! W12-NULL1, checker: random chat commands whose words hold lone surrogates, odd spaces and letters
//! that change length with their case, against the original
//! (`fixtures/sb-agent/W12-NULL1/checker/commands`, recorded with `W8-TSK3/record-world.ts`; and
//! `detect.ts` for what is a command at all). A service that only looks a word up is asked in
//! UTF-8 here, where no name matches either way.

#![allow(clippy::unwrap_used)]

mod command_world;

use std::path::PathBuf;

use sb_contracts::tasks::types::ClassificationResult;
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::Outcome;

const LOOKUPS: [&str; 5] = [
    "tm.getStatus",
    "pm.isAvailable",
    "vaults.get",
    "vaults.createAndRegister",
    "soul.deleteProfile",
];

/// `value` with the arguments of the lookups as UTF-8 holds them.
fn looked_up(value: &Value) -> Value {
    match value {
        Value::Array(items) => {
            let lookup = matches!(
                items.as_slice(),
                [kind, name, ..] if kind.as_str().is_some_and(|k| *k == "call")
                    && name.as_str().is_some_and(|n| LOOKUPS.contains(&&*n.to_string_lossy()))
            );
            Value::Array(
                items
                    .iter()
                    .map(|item| match item.as_str() {
                        Some(text) if lookup => Value::from(text.to_string_lossy().as_str()),
                        _ => looked_up(item),
                    })
                    .collect(),
            )
        }
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, item)| (key.clone(), looked_up(item)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn cases(name: &str) -> Vec<sb_replay::Case> {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W12-NULL1/checker");
    sb_replay::load_here(&fixtures.join(name)).unwrap()
}

#[test]
fn random_words_are_answered_as_the_original_answers_them() {
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    let cases = cases("commands/commands.json");
    assert_eq!(cases.len(), 70);
    let mut differ = Vec::new();
    for case in &cases {
        let trace = command_world::Trace::new(&log);
        let got = sb_rt::run(command_world::play(case.input.clone(), trace)).unwrap();
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        if let Some(at) = sb_replay::first_difference(&looked_up(wanted), &looked_up(&got)) {
            differ.push(format!("{}: {at}", case.name));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}

#[test]
fn random_texts_are_told_from_commands_as_the_original_tells_them() {
    let cases = cases("detect.json");
    assert_eq!(cases.len(), 3000);
    let mut differ = Vec::new();
    for case in &cases {
        let args =
            |words: &[JsString]| Value::Array(words.iter().cloned().map(Value::String).collect());
        let members: Vec<(&str, Value)> = match detect_command(case.input.as_str().unwrap()) {
            Detection::Classified(ClassificationResult::Command(found)) => vec![
                ("type", "command".into()),
                ("command", found.command.as_str().into()),
                ("args", args(&found.args)),
            ],
            Detection::Classified(ClassificationResult::TaskRequest(asked)) => vec![
                ("type", "task_request".into()),
                ("prompt", Value::String(asked.prompt)),
            ],
            Detection::ObjectMember { args: words, .. } => {
                vec![("type", "member".into()), ("args", args(&words))]
            }
        };
        let got = Value::Object(members.into_iter().collect());
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        if let Some(at) = sb_replay::first_difference(wanted, &got) {
            differ.push(format!("{}: {at}", case.name));
        }
    }
    assert!(differ.is_empty(), "{}", differ.join("\n"));
}
