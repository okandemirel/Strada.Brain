//! The task front against the scenarios recorded from the original
//! (`fixtures/sb-tasks/W8-TSK1/record-world.ts`): per operation the events, the calls on the
//! executor, the channel and the command handler, the return values and the log lines, and at the
//! end the database rows.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod world;

use common::fixture;
use sb_js::json::Value;
use sb_replay::{Case, Outcome, assert_replay};
use sb_rt::Hooks;

#[test]
fn the_task_front_does_what_the_original_does() {
    let log_dir = sb_replay::TempDir::new().unwrap();
    let log = log_dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    assert_replay(&fixture("world.json"), |case: &Case| {
        let input = case.input.clone();
        let log = log.clone();
        let trace = world::Trace::default();
        let unhandled = trace.clone();
        let hooks = Hooks {
            rejection: Box::new(move |_, thrown| {
                let entry: Vec<Value> = vec!["unhandled".into(), thrown.0.as_str().into()];
                unhandled.borrow_mut().push(entry.into());
            }),
            ..Hooks::default()
        };
        let out = sb_rt::run_with(hooks, world::play(input, log, trace)).unwrap();
        Outcome::Ok(out)
    });
}
