//! The programs `fixtures/sb-rt/record.ts` ran on Node, run on the kernel: the traces have to
//! be equal line for line.

#![allow(clippy::unwrap_used)]

mod interpret;

use std::path::Path;

use sb_replay::{Case, Outcome, assert_replay, load};

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-rt/order.json")
}

fn lines(trace: Vec<String>) -> Outcome {
    Outcome::ok(sb_js::json::Value::Array(
        trace.iter().map(|line| line.as_str().into()).collect(),
    ))
}

fn run(case: &Case) -> Outcome {
    match case.op.as_str() {
        "reason" => interpret::reason(&case.input),
        "cancel" => lines(interpret::cancel(&case.input)),
        "async" => lines(interpret::program(&case.input, false)),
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

/// Awaiting an async function's future directly is a tick shorter than Node: the porting rule is
/// `start(f()).await`, which the other test holds against the recording.
#[test]
fn an_inlined_await_does_not_keep_nodes_order() {
    let cases = load(&fixture()).unwrap();
    let case = cases
        .iter()
        .find(|c| c.name == "an inlined await skips the tick")
        .unwrap();
    assert_eq!(lines(interpret::program(&case.input, false)), case.expect);
    assert_ne!(lines(interpret::program(&case.input, true)), case.expect);
}
