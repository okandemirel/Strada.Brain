//! Commands whose words hold lone surrogates, against the original
//! (`fixtures/sb-agent/W12-NULL1/commands`, recorded with `W8-TSK3/record-world.ts`): what the chat
//! is told and what a service is asked to keep. A service that only looks a word up (a task id, a
//! provider, a vault) is asked in UTF-8 here, where no name matches either way.

#![allow(clippy::unwrap_used)]

mod command_world;

use std::path::PathBuf;

use sb_contracts::tasks::types::ClassificationResult;
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::Outcome;

const LOOKUPS: [&str; 4] = [
    "tm.getStatus",
    "pm.isAvailable",
    "vaults.get",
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

#[test]
fn a_lone_surrogate_stays_in_what_is_said_and_kept() {
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/commands/commands.json");
    let cases = sb_replay::load(&fixture).unwrap();
    assert_eq!(cases.len(), 9);
    for case in &cases {
        let trace = command_world::Trace::new(&log);
        let got = sb_rt::run(command_world::play(case.input.clone(), trace)).unwrap();
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        let text = |v: &Value| {
            sb_js::json::stringify(&looked_up(v))
                .unwrap()
                .replace("]", "]\n")
        };
        let (got, wanted) = (text(&got), text(wanted));
        for (g, w) in got.lines().zip(wanted.lines()) {
            assert_eq!(g, w, "{}", case.name);
        }
        assert_eq!(got, wanted, "{}", case.name);
    }
}

#[test]
fn a_typed_command_keeps_its_words_as_they_are() {
    // `/goal a<D800> b`
    let mut typed: Vec<u16> = "/goal a".encode_utf16().collect();
    typed.push(0xD800);
    typed.extend(" b".encode_utf16());
    let found = detect_command(&JsString::from_units(typed));
    let Detection::Classified(ClassificationResult::Command(parsed)) = found else {
        panic!("not a command");
    };
    let words: Vec<&[u16]> = parsed.args.iter().map(JsString::units).collect();
    assert_eq!(words, [&[u16::from(b'a'), 0xD800][..], &[u16::from(b'b')]]);
}
