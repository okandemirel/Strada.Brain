//! Cases recorded from the original by `rust/fixtures/sb-providers/W3-PRV3/checker.ts`:
//! overlapping calls of one chain with the microtask of each step, odd health files, the
//! registry, the model selector, the call log and bare providers.
#![allow(clippy::unwrap_used)]

#[path = "common/checker/mod.rs"]
mod checker;
mod common;

use std::path::Path;

use checker::values::plain;
use checker::{calls, file, overlap, registry, selector};
use common::chain::logger;
use sb_contracts::AppError;
use sb_js::json::Value;
use sb_replay::{Outcome, load, replay};
use sb_rt::date_now;

async fn answer(op: &str, input: &Value) -> Result<Value, AppError> {
    Ok(match op {
        "overlap" => overlap::overlap(input).await,
        "file" => file::file(input).await,
        "create" => registry::create(input).await?,
        "build" => registry::build(input),
        "selector" => selector::selector(input).await,
        "log" => calls::call_line(input),
        "outcome" => calls::outcomes(input).await,
        "served" => calls::served(input),
        other => panic!("no op {other}"),
    })
}

fn run(op: String, input: Value) -> Outcome {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let begun = date_now();
        match answer(&op, &input).await {
            Ok(value) => Outcome::Ok(plain(&value, begun)),
            Err(error) => Outcome::error(error.name, error.message),
        }
    })
    .unwrap()
}

#[test]
fn what_the_original_did_beside_the_recorded_cases() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-providers/W3-PRV3/checker.json");
    let logger = logger();
    let mut n = 0;
    // One thread: the pace of the turns goes on from case to case. The log of failures
    // belongs to the thread, and a case that counts it has its own.
    let report = replay(&load(&path).unwrap(), |case| {
        n += 1;
        logger.info(format!("-- test case {n}"), None).unwrap();
        let (op, input) = (case.op.clone(), case.input.clone());
        if op == "file" {
            std::thread::spawn(move || run(op, input)).join().unwrap()
        } else {
            run(op, input)
        }
    });
    assert!(report.failed == 0, "{report}");
}
