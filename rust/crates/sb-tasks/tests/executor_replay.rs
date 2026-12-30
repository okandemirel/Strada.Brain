//! The background executor against the scenarios recorded from the original
//! (`fixtures/sb-tasks/W8-TSK2/record-world.ts`): per operation the task events, the calls on the
//! runner, the admission, the leases, the wallet and the monitor, bus events and log lines, and at
//! the end the database rows.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod executor;

use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::Hooks;

#[test]
fn the_executor_does_what_the_original_does() {
    let log_dir = sb_replay::TempDir::new().unwrap();
    let log = log_dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    let folder = std::env::var_os("SB_FIXTURE_DIR").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-tasks/W8-TSK2"),
        std::path::PathBuf::from,
    );
    assert_replay(&folder.join("world.json"), |case: &Case| {
        let input = case.input.clone();
        let log = log.clone();
        let trace = executor::Trace::default();
        let unhandled = trace.clone();
        let uncaught = trace.clone();
        let hooks = Hooks {
            rejection: Box::new(move |_, thrown| {
                let entry: Vec<Value> = vec!["unhandled".into(), thrown.0.as_str().into()];
                unhandled.borrow_mut().push(entry.into());
            }),
            uncaught: Box::new(move |thrown| {
                let entry: Vec<Value> = vec!["uncaught".into(), thrown.0.as_str().into()];
                uncaught.borrow_mut().push(entry.into());
            }),
        };
        let out = sb_rt::run_with(hooks, executor::play(input, log, trace)).unwrap();
        Outcome::Ok(out)
    });
}
