//! The crash injector's proof on a stand-in program: it stops where it is told, and a writer
//! that keeps another order is reported, both in what it leaves and in what is recovered.
//! `sb-records/tests/crash.rs` does the same to the port's own checkpoint store. Needs `node`
//! and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use common::{bench, stand_in};
use sb_replay::shadow::{Crash, Effects, Entry, Input, ShadowError};

fn told(what: &str) -> Input {
    Input {
        args: vec![what.to_owned()],
        ..Input::default()
    }
}

fn left(effects: &Effects) -> Vec<&str> {
    effects
        .tree
        .keys()
        .filter_map(|name| name.strip_prefix("home/"))
        .collect()
}

fn rows(effects: &Effects) -> Option<usize> {
    let Some(Entry::Database { dump, .. }) = effects.tree.get("home/store.db") else {
        return None;
    };
    let rows = dump.get("tables")?.get("t")?.get("rows")?;
    rows.as_array().map(<[_]>::len)
}

#[test]
fn stops_at_the_point_it_is_given() {
    let bench = bench();
    let writer = stand_in("journal.mjs");
    let at = |point: &str, nth: u32| {
        let crashed = bench
            .crash(&writer, &told("write"), &Crash::at(point, nth))
            .unwrap();
        assert_eq!(crashed.exit.signal, Some(9), "{point}");
        crashed
    };
    assert_eq!(
        left(&at("before fs write state.tmp", 1)),
        Vec::<&str>::new()
    );
    assert_eq!(left(&at("after fs write state.tmp", 1)), ["state.tmp"]);
    assert_eq!(left(&at("before fs rename state", 1)), ["state.tmp"]);
    assert_eq!(left(&at("after fs rename state", 1)), ["state"]);
    assert_eq!(rows(&at("before sql INSERT INTO t", 2)), Some(1));
    assert_eq!(rows(&at("after sql INSERT INTO t", 2)), Some(2));
    // What the next run finds there, and what it makes of it.
    at("after sql INSERT INTO t", 1);
    let recovered = bench.resume(&writer, &told("recover")).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&recovered.stdout),
        "state true, done false\nrows 1\n"
    );
}

#[test]
fn a_point_that_is_never_reached_is_an_error() {
    let bench = bench();
    let missed = Crash::at("after sql INSERT INTO t", 3);
    let error = bench
        .crash(&stand_in("journal.mjs"), &told("write"), &missed)
        .unwrap_err();
    assert!(matches!(error, ShadowError::NotReached { .. }), "{error}");
}

#[test]
fn two_writers_alike_leave_and_recover_the_same() {
    let writer = stand_in("journal.mjs");
    let crash = Crash::at("before fs rename state", 1);
    let matrix = bench()
        .matrix(&writer, &writer, &told("write"), &crash, &told("recover"))
        .unwrap();
    assert_eq!(matrix.at_crash, []);
    assert_eq!(matrix.recovered, []);
    // Not an empty agreement.
    assert_eq!(left(&matrix.crashed), ["state.tmp"]);
    assert_eq!(
        String::from_utf8_lossy(&matrix.recovery.stdout),
        "state false, done false\n"
    );
}

#[test]
fn a_writer_that_claims_too_early_is_reported() {
    let writer = stand_in("journal.mjs");
    let early = stand_in("journal.mjs").env("PLANT", "early");
    let crash = Crash::at("before fs rename state", 1);
    let matrix = bench()
        .matrix(&writer, &early, &told("write"), &crash, &told("recover"))
        .unwrap();
    let paths = |found: &[sb_replay::Difference]| -> Vec<String> {
        found.iter().map(|d| d.path.clone()).collect()
    };
    // Each crash of the port, whoever recovers; no crash of the original.
    assert_eq!(
        paths(&matrix.at_crash),
        [
            "crash of the port: home/done",
            "crash of the port: home/done"
        ]
    );
    assert_eq!(
        paths(&matrix.recovered),
        [
            "the original after a crash of the port: stdout",
            "the original after a crash of the port: home/done",
            "the port after a crash of the port: stdout",
            "the port after a crash of the port: home/done",
        ]
    );
}
