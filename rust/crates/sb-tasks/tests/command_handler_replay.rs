//! The chat command handler against the scenarios recorded from the original
//! (`fixtures/sb-tasks/W8-TSK3/record-world.ts`): per step the replies, every call on every
//! service, the log lines and the result.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod command_world;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sb_contracts::tasks::types::TaskCommand;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::Hooks;

/// A file of the unit's recordings, or of the folder `SB_FIXTURE_DIR` names.
fn fixture(name: &str) -> PathBuf {
    if let Some(held_out) = std::env::var_os("SB_FIXTURE_DIR") {
        return Path::new(&held_out).join(name);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-tasks/W8-TSK3")
        .join(name)
}

fn replay(name: &str, log: &str) {
    assert_replay(&fixture(name), |case: &Case| {
        let input = case.input.clone();
        let trace = command_world::Trace::new(log);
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
        let out = sb_rt::run_with(hooks, command_world::play(input, trace)).unwrap();
        Outcome::Ok(out)
    });
}

/// One test for both recordings: the logger is the process's. `held-scenarios.json` holds odd
/// arguments, a service that throws at each call, and the turns of the queue each command takes
/// beside others that run at the same time.
#[test]
fn the_command_handler_does_what_the_original_does() {
    let log_dir = sb_replay::TempDir::new().unwrap();
    let log = log_dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    replay("world.json", &log);
    replay("held.json", &log);
}

/// No command is without a recorded case, from an owner and from a guest.
#[test]
fn every_command_has_a_recorded_case() {
    let text = sb_replay::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/sb-tasks/W8-TSK3/scenarios.json"),
    )
    .unwrap();
    let scenarios = sb_js::json::parse(&text).unwrap();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for scenario in scenarios.as_array().unwrap() {
        for step in scenario.get("steps").and_then(Value::as_array).unwrap() {
            let text = |key: &str| {
                step.get(key)
                    .and_then(Value::as_str)
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default()
            };
            if step.get("op").is_none() {
                seen.insert((text("command"), text("user")));
            }
        }
    }
    for command in TaskCommand::ALL {
        let command = command.as_str();
        for who in ["owner", "guest"] {
            assert!(
                seen.contains(&(command.to_owned(), who.to_owned())),
                "no recorded case of /{command} from the {who}"
            );
        }
    }
}
