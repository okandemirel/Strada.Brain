//! acceptance-author, acceptance-checkout and acceptance-gate against the cases recorded from the
//! original: results, error texts, log lines, and every collaborator call with the microtask it
//! was made in. `cases-author.json` and `heldout-author.json` under
//! `fixtures/sb-acceptance/W6-ACC3/`, recorded by `record-author.ts`.

#![allow(clippy::unwrap_used)]

#[path = "author/cases.rs"]
mod cases;
#[path = "slashed/mod.rs"]
mod slashed;
#[path = "author/values.rs"]
mod values;

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use sb_js::json::{Object, Value, stringify};
use sb_replay::{Case, Outcome, TempDir};

/// The logger and its ring are the process's.
static ONE: Mutex<()> = Mutex::new(());

fn replay(file: &str, keep: impl Fn(&Case) -> bool) {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let log = TempDir::new().unwrap();
    sb_log::create_logger("debug", &log.join("log.txt")).unwrap();
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-acceptance/W6-ACC3")
        .join(file);
    let mut cases = sb_replay::load(&path).unwrap();
    cases.retain(keep);
    assert!(!cases.is_empty());
    // A restore tells the code index of the files in the order the folder lists them, and NTFS
    // lists names without regard to their case: where that changes the order, the same calls are
    // asked for on Windows, in either order.
    let loose: HashSet<String> = cases
        .iter()
        .filter(|c| cfg!(windows) && listed_otherwise(c))
        .map(|c| c.name.clone())
        .collect();
    for case in &mut cases {
        if let Outcome::Ok(value) = &mut case.expect
            && loose.contains(&case.name)
        {
            *value = calls_sorted(value);
        }
    }
    let report = sb_replay::replay(&cases, |case| match cases::run(case) {
        Outcome::Ok(value) if loose.contains(&case.name) => Outcome::Ok(calls_sorted(&value)),
        other => other,
    });
    assert_eq!(report.failed, 0, "{report}");
}

/// The files a `checkout` case told the code index of sort differently without their case.
fn listed_otherwise(case: &Case) -> bool {
    let Outcome::Ok(expected) = &case.expect else {
        return false;
    };
    if case.op != "checkout" {
        return false;
    }
    let calls = expected
        .get("calls")
        .and_then(Value::as_array)
        .unwrap_or(&[]);
    let paths: Vec<String> = calls
        .iter()
        .filter_map(|call| call.as_array()?.get(1)?.as_str())
        .map(|p| p.to_string_lossy())
        .collect();
    let (mut bytes, mut folded) = (paths.clone(), paths);
    bytes.sort_by_key(|p| p.split('/').map(str::to_owned).collect::<Vec<_>>());
    folded.sort_by_key(|p| p.split('/').map(str::to_uppercase).collect::<Vec<_>>());
    bytes != folded
}

/// The outcome with its `calls` in one order.
fn calls_sorted(value: &Value) -> Value {
    let Value::Object(object) = value else {
        return value.clone();
    };
    let sorted = object.iter().map(|(key, item)| {
        let item = match item {
            Value::Array(calls) if key.to_string_lossy() == "calls" => {
                let mut calls = calls.clone();
                calls.sort_by_key(|c| stringify(c).unwrap_or_default());
                Value::Array(calls)
            }
            other => other.clone(),
        };
        (key.clone(), item)
    });
    Value::Object(sorted.collect::<Object>())
}

/// The texts of a file-system refusal are the system's own.
fn system_text(c: &Case) -> bool {
    c.op == "measure"
        && c.input
            .get("recordDisk")
            .and_then(Value::as_str)
            .is_some_and(|d| *d == "dir" || *d == "parentFile")
}

#[test]
fn the_reading_and_the_writer_choice_match_the_original() {
    replay("cases-author.json", |c| {
        matches!(
            c.op.as_str(),
            "output" | "receipt" | "reply" | "context" | "pick"
        )
    });
}

#[test]
fn every_writer_request_matches_the_original() {
    replay("cases-author.json", |c| c.op == "request");
}

#[test]
fn every_measurement_matches_the_original() {
    replay("cases-author.json", |c| {
        c.op == "measure" && !system_text(c)
    });
}

#[cfg(target_os = "linux")]
#[test]
fn a_run_record_that_cannot_be_removed_matches_the_original() {
    replay("cases-author.json", system_text);
    replay("heldout-author.json", system_text);
}

#[test]
fn every_checkout_restore_matches_the_original() {
    replay("cases-author.json", |c| c.op == "checkout");
}

#[test]
fn held_out_inputs_match_the_original() {
    replay("heldout-author.json", |c| !system_text(c));
}
