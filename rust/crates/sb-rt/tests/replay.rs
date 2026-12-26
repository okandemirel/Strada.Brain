//! The programs `fixtures/sb-rt/record.ts` ran on Node, run on the kernel: the traces have to
//! be equal line for line.

#![allow(clippy::unwrap_used)]

mod interpret;

use std::path::Path;

use interpret::Clock;
use sb_replay::{Case, Outcome, assert_replay, load};

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-rt/order.json")
}

fn lines(trace: Vec<String>) -> Outcome {
    Outcome::ok(sb_js::json::Value::Array(
        trace.iter().map(|line| line.as_str().into()).collect(),
    ))
}

/// The clock that a loaded machine cannot disturb, except where another thread takes part: virtual
/// time does not wait for it.
fn clock_of(case: &Case) -> Clock {
    let steps = case.input.get("main").and_then(|main| main.as_array());
    let outside = steps.unwrap_or_default().iter().any(|step| {
        let op = step.as_array().and_then(|step| step.first());
        op.is_some_and(|op| *op == "outside".into())
    });
    if outside {
        Clock::Machine
    } else {
        Clock::Virtual
    }
}

fn run(case: &Case) -> Outcome {
    match case.op.as_str() {
        "reason" => interpret::reason(&case.input),
        "cancel" => lines(interpret::cancel(&case.input)),
        "async" => lines(interpret::program(&case.input, false, clock_of(case))),
        "emitter" => lines(interpret::emitter(&case.input)),
        "bus" => lines(interpret::bus(&case.input)),
        "window" => lines(interpret::window(&case.input)),
        other => Outcome::error("test", format!("no such op: {other}")),
    }
}

#[test]
fn every_recorded_order_is_kept() {
    let report = assert_replay(&fixture(), run);
    assert_eq!(report.total, 933);
}

/// The same programs on the machine's clock, where a loaded machine may hold one up past a deadline:
/// each has to give the recorded order within a few runs. The test above allows none.
#[test]
fn every_recorded_order_is_kept_on_the_machines_clock() {
    let cases = load(&fixture()).unwrap();
    let programs: Vec<_> = cases.iter().filter(|c| c.op == "async").collect();
    assert!(!programs.is_empty());
    for case in programs {
        let kept = (0..8)
            .any(|_| lines(interpret::program(&case.input, false, Clock::Machine)) == case.expect);
        assert!(kept, "{}", case.name);
    }
}

/// Awaiting an async function's future directly is a tick shorter than Node: the porting rule is
/// `start(f()).await`, which the other test holds against the recording.
#[test]
fn an_inlined_await_does_not_keep_nodes_order() {
    let cases = load(&fixture()).unwrap();
    let case = cases
        .iter()
        .find(|c| c.name == "an inlined await skips the tick")
        .unwrap();
    assert_eq!(
        lines(interpret::program(&case.input, false, Clock::Virtual)),
        case.expect
    );
    assert_ne!(
        lines(interpret::program(&case.input, true, Clock::Virtual)),
        case.expect
    );
}
