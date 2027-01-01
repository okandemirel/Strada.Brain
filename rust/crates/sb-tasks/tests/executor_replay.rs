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

/// The `git` of this scenario (`silent-head/bin`) answers the head before the merges with nothing,
/// and the original goes on with it: only a head that was never read ends the step. It runs in a
/// process of its own for that `PATH`; the words of the failure that follows are the installed git's.
// The stand-in is a `#!/bin/sh` script named `git`, and Windows starts only `git.exe`.
#[cfg(unix)]
#[test]
fn a_head_that_git_answers_with_nothing_still_goes_on_to_the_index() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-tasks/W8-TSK2/silent-head");
    let mut path = folder.join("bin").into_os_string();
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    let played = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_executor_does_what_the_original_does"])
        .env("SB_FIXTURE_DIR", &folder)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        played.status.success(),
        "{}",
        String::from_utf8_lossy(&played.stdout)
    );
}
