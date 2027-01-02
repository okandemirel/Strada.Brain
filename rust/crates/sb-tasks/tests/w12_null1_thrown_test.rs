//! The recorded scenarios in which a service throws, thrown as a value that is no `Error`
//! (`fixtures/sb-agent/W12-NULL1/thrown`, recorded with `W8-TSK3/record-world.ts`).

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use std::path::PathBuf;

use sb_js::json::Value;
use sb_replay::Outcome;
use sb_rt::Hooks;

/// The texts the scenario's services are scripted to throw.
fn scripted(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => {
            let text = text.to_string_lossy();
            into.extend(text.strip_prefix("plain:").map(str::to_owned));
        }
        Value::Array(items) => items.iter().for_each(|item| scripted(item, into)),
        Value::Object(object) => object.iter().for_each(|(_, item)| scripted(item, into)),
        _ => {}
    }
}

#[test]
fn a_thrown_value_that_is_no_error_is_worded_as_itself() {
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-agent/W12-NULL1/thrown/thrown.json");
    let cases = sb_replay::load(&fixture).unwrap();
    assert_eq!(cases.len(), 82);
    for case in &cases {
        let trace = command_world::Trace::new(&log);
        let input = case.input.clone();
        let unhandled = trace.clone();
        let uncaught = trace.clone();
        let hooks = Hooks {
            rejection: Box::new(move |_, thrown| {
                unhandled.push(vec!["unhandled".into(), thrown.0.as_str().into()]);
            }),
            uncaught: Box::new(move |thrown| {
                uncaught.push(vec!["uncaught".into(), thrown.0.as_str().into()]);
            }),
        };
        let got = sb_rt::run_with(hooks, command_world::play(input, trace)).unwrap();
        let Outcome::Ok(wanted) = &case.expect else {
            panic!("{}: the original threw", case.name);
        };
        let text = |v: &Value| sb_js::json::stringify(v).unwrap().replace(']', "]\n");
        // `String(value)` of a thrown text is the text; of the `Error` every failure of the port
        // is, it starts with `Error: `. No service of the port can throw anything else, so that
        // prefix before a scripted text is the one thing set aside.
        let mut thrown = Vec::new();
        scripted(&case.input, &mut thrown);
        assert!(!thrown.is_empty(), "{}", case.name);
        let (mut got, wanted) = (text(&got), text(wanted));
        for message in thrown {
            got = got.replace(&format!("Error: {message}"), &message);
        }
        for (g, w) in got.lines().zip(wanted.lines()) {
            assert_eq!(g, w, "{}", case.name);
        }
        assert_eq!(got, wanted, "{}", case.name);
    }
}
