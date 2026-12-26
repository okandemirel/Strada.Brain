//! acceptance-author, acceptance-checkout and acceptance-gate against the cases recorded from the
//! original: results, error texts, log lines, and every collaborator call with the microtask it
//! was made in. `cases-author.json` and `heldout-author.json` under
//! `fixtures/sb-acceptance/W6-ACC3/`, recorded by `record-author.ts`.

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

#[path = "author/cases.rs"]
mod cases;
#[path = "author/values.rs"]
mod values;

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use sb_replay::{Case, TempDir};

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
    let report = sb_replay::replay(&cases, cases::run);
    assert_eq!(report.failed, 0, "{report}");
}

/// The texts of a file-system refusal are the system's own.
fn system_text(c: &Case) -> bool {
    c.op == "measure"
        && c.input
            .get("recordDisk")
            .and_then(sb_js::json::Value::as_str)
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
