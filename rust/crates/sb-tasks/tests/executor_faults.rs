//! Cancel, reap and shutdown injected at every await of a task run: exactly one terminal state
//! per task (the recordings hold the same stops against the original). The run is met after each number of microtasks, before and between its timed waits
//! (the worker or supervisor run, then the lease write-back).

#![allow(clippy::unwrap_used)]

mod common;
// Not every operation of the player is used here.
#[allow(dead_code)]
mod executor;

use sb_js::json::{self, Value};

/// Microtasks after each wait; a run has fewer awaits than this between two of its timers.
const TICKS: usize = 40;

fn run(scenario: &str, log: &str) -> Value {
    let input = json::parse(scenario).unwrap();
    let log = log.to_owned();
    let trace = executor::Trace::default();
    sb_rt::run_with(sb_rt::Hooks::default(), executor::play(input, log, trace)).unwrap()
}

/// The task events of all operations that end a run.
fn endings(out: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for step in out.get("steps").and_then(Value::as_array).unwrap() {
        for entry in step.get("trace").and_then(Value::as_array).unwrap() {
            let entry = entry.as_array().unwrap();
            let word = |i: usize| {
                entry
                    .get(i)
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_default()
            };
            if word(0) == "event"
                && ["completed", "failed", "cancelled", "blocked", "paused"].contains(&&*word(1))
            {
                found.push(word(1));
            }
        }
    }
    found
}

#[test]
fn every_injected_stop_leaves_each_task_with_one_terminal_state() {
    let dir = sb_replay::TempDir::new().unwrap();
    let log = dir.join("log");
    sb_log::logger::create_logger_with_console("debug", &log, Box::new(std::io::sink())).unwrap();
    let paths = [
        (
            "direct",
            r#"{"runs":{"[x]":[{"wait":10}]},"leases":{"commits":[{"wait":10}]},"wallet":{}}"#,
        ),
        (
            "supervisor",
            r#"{"admission":{"[x]":[{"supervisor":{"success":true,"succeeded":1,"output":"o","wait":10}}]},"leases":{"commits":[{"wait":10}]},"wallet":{}}"#,
        ),
    ];
    let stops = [
        ("cancel", r#"{"op":"cancel","t":0,"still":true}"#),
        ("reap", r#"{"op":"vanish","still":true}"#),
        ("shutdown", r#"{"op":"shutdown","ms":20000}"#),
    ];
    let mut wrong = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (path, setup) in paths {
        for (stop, op) in stops {
            for at in [0, 10, 20] {
                for ticks in 0..TICKS {
                    let scenario = format!(
                        r#"{{"setup":{setup},"ops":[{{"op":"submit","prompt":"[x] work","options":{{"forceSharedPlanning":true}},"still":true}},{{"op":"sleep","ms":{at},"still":true}},{{"op":"yield","n":{ticks},"still":true}},{op},{{"op":"advance","ms":30000}}]}}"#
                    );
                    let out = run(&scenario, &log);
                    let ended = endings(&out);
                    seen.insert(format!("{path} {stop}: {}", ended.join("+")));
                    let status = out.get("tasks").and_then(Value::as_array).unwrap()[0]
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap()
                        .to_string();
                    // One ending, and the stored row holds it. A reaper fails the row and the
                    // run it aborted then parks it, as the original does (`world.json`,
                    // "reap meets a … run at 0"), so that pair counts as the one ending.
                    let one = match ended.as_slice() {
                        [only] => *only == status,
                        [first, second] => {
                            stop == "reap"
                                && first == "failed"
                                && second == "blocked"
                                && status == *second
                        }
                        _ => false,
                    };
                    if !one {
                        wrong.push(format!(
                            "{path} {stop} at {at} +{ticks}: {ended:?} {status}"
                        ));
                    }
                }
            }
        }
    }
    for line in &seen {
        println!("{line}");
    }
    assert!(
        wrong.is_empty(),
        "{} runs: {:#?}",
        wrong.len(),
        &wrong[..wrong.len().min(20)]
    );
}
