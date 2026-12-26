//! Replays the cases recorded from the TypeScript original by
//! `record.ts` and `edges.ts` in `rust/fixtures/sb-kernel/W5-KRN2`; the providers, ports, managers and storages here
//! are the script's. One test, since the logger's ring buffer is the process's.
#![allow(clippy::unwrap_used, clippy::string_slice)]

#[path = "krn2/json.rs"]
mod json;
#[path = "krn2/manager.rs"]
mod manager;
#[path = "krn2/model.rs"]
mod model;
#[path = "krn2/routing.rs"]
mod routing;

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use sb_replay::{Case, Outcome, assert_replay};

fn run_op(case: &Case, logged: &Rc<Cell<usize>>) -> Outcome {
    let input = case.input.clone();
    if case.op == "signals" {
        return match routing::signals(&input) {
            Ok(value) => Outcome::ok(value),
            // Every error of the mock storage is a plain `Error`.
            Err(error) => Outcome::error("Error", error.to_string()),
        };
    }
    Outcome::ok(match case.op.as_str() {
        "classify" => routing::classify(&input),
        "tool" => routing::tool(&input),
        "phaseVerdict" => routing::phase_verdict(&input),
        "preset" => routing::preset(&input),
        "estimate" => routing::estimate(&input),
        "shouldConsult" => model::should_consult(&input),
        "gateway" => json::run_case(model::gateway(input)),
        "router" => routing::router(&input, logged),
        "manager" => json::run_case(async move { manager::manager(&input) }),
        "consensus" => json::run_case(model::consensus(input, logged.clone())),
        other => panic!("unknown op {other}"),
    })
}

#[test]
fn the_recorded_cases_replay_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/krn2.log", logs.path())).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-kernel/W5-KRN2");
    for name in ["cases.json", "heldout.json", "edges.json"] {
        let path = fixtures.join(name);
        // Each file was recorded in a process of its own.
        std::thread::spawn(move || {
            let logged = Rc::new(Cell::new(sb_log::get_log_ring_buffer().len()));
            assert_replay(&path, |case| run_op(case, &logged));
        })
        .join()
        .unwrap();
    }
}
