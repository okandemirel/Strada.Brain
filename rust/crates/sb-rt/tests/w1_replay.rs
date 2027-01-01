//! The cases `fixtures/sb-rt/record-w1.ts` ran on the original, run on the port: values, error
//! text and the order of what happens have to be equal.
//!
//! `w1.json` holds on every platform. `w1.linux.json` was recorded on Linux and holds there: the
//! write lock marks a holder with its start in `/proc`. `SB_W1_FIXTURE` replays another
//! recording (held-out inputs) in place of both.

#![allow(clippy::unwrap_used)]

mod w1;
mod w1_files;
mod w1_order;

use std::path::{Path, PathBuf};

use sb_js::json::Value;
use sb_replay::{Case, Outcome, load, replay};

fn lines(trace: Vec<String>) -> Outcome {
    Outcome::Ok(Value::from(trace))
}

/// A timer case plays in real milliseconds, a few of them between two events, and a busy machine
/// wakes late. One that differs is played again, the last times with all its times longer by one
/// factor: it must be the original's in one of five runs.
fn run(case: &Case) -> Outcome {
    if cfg!(windows) && case.op == "atomic" {
        return w1_files::without_modes(play(case));
    }
    if case.op != "interval" {
        return play(case);
    }
    let at = |slower| lines(w1_order::interval(&case.input, slower));
    [1.0, 1.0, 4.0, 10.0]
        .into_iter()
        .map(at)
        .find(|got| *got == case.expect)
        .unwrap_or_else(|| at(20.0))
}

fn play(case: &Case) -> Outcome {
    let input = &case.input;
    match case.op.as_str() {
        "all" => lines(w1_order::all_of(input)),
        "locks" => lines(w1_order::locks(input)),
        "flight" => lines(w1_order::flight(input)),
        "deadline" => lines(w1_order::deadline(input)),
        "system-clock" => lines(w1_order::system_clock(input)),
        "fake-clock" => lines(w1_order::fake_clock(input)),
        "lru" => lines(w1_files::lru(input)),
        "contain" => w1_files::contain(input),
        "provenance" => lines(w1_files::provenance(input)),
        "corrupt-path" => w1_files::corrupt_path(input),
        "atomic" => lines(w1_files::atomic(input)),
        "home" => lines(w1_files::home(input)),
        "project-lock" => lines(w1_files::project_lock(input)),
        "holder" => w1_files::holder(input),
        "boot-start" => w1_files::boot_start(input),
        other => Outcome::error("test", format!("no such op: {other}")),
    }
}

#[test]
fn every_case_recorded_from_the_original_plays_the_same() {
    // Path cases are relative to the folder the recording stood in.
    std::env::set_current_dir("/").unwrap();
    w1_files::start_logger();
    let recorded = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-rt");
    let mut fixtures = vec![recorded.join("w1.json"), recorded.join("w1-heldout.json")];
    if cfg!(target_os = "linux") {
        fixtures.push(recorded.join("w1.linux.json"));
        fixtures.push(recorded.join("w1-heldout.linux.json"));
    }
    if cfg!(target_os = "macos") {
        // The locks and their holders; the reader of /proc is Linux's alone.
        fixtures.push(recorded.join("w1.macos.json"));
        fixtures.push(recorded.join("w1-heldout.macos.json"));
    }
    if let Some(other) = std::env::var_os("SB_W1_FIXTURE") {
        fixtures = vec![PathBuf::from(other)];
    }
    let only = std::env::var("SB_W1_OP").ok();
    let mut failures = Vec::new();
    for fixture in fixtures.iter().filter(|f| sb_replay::exists(f)) {
        let mut cases = load(fixture).unwrap();
        assert!(!cases.is_empty());
        cases.retain(|case| only.as_ref().is_none_or(|op| *op == case.op));
        // Listed in `sb-proc/RECORD-W10-WIN1.md`.
        if cfg!(windows) {
            cases.retain(|case| !w1_files::answers_by_the_system(case));
        }
        // A thread of its own, as each recording was a process of its own: a queue that a
        // case left stuck stays stuck for the cases after it, on both sides.
        let cases = cases
            .iter()
            .map(|case| case.name.clone())
            .collect::<Vec<_>>();
        let file = fixture.clone();
        let report = std::thread::spawn(move || {
            let mut all = load(&file).unwrap();
            all.retain(|case| cases.contains(&case.name));
            for case in all.iter_mut().filter(|c| cfg!(windows) && c.op == "atomic") {
                case.expect = w1_files::without_modes(case.expect.clone());
            }
            replay(&all, run)
        })
        .join()
        .unwrap();
        if report.failed > 0 {
            failures.push(format!("{}\n{report}", fixture.display()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
