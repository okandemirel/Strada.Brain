//! The crash points of the two sides, held together: one script of statements, run by the
//! original and by the port's SQLite, stops at the same names the same number of times. The
//! test binary is also the port's side. Needs `node` and the repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::BufRead;

use common::{bench, stand_in};
use sb_js::json;
use sb_replay::shadow::{Bench, Crash, Input, ShadowError, Side, differences};

/// Set in a process that is to be the port's side.
const ROLE: &str = "SB_POINTS_ROLE";

/// Comments before and after a statement, statements that fail while running and while being
/// prepared, a full-text table (whose internal statements are no points), a script of several
/// statements, a transaction, a pragma, and the white space the two languages disagree on.
const SCRIPT: &[(&str, &str)] = &[
    ("pragma", "user_version = 7"),
    ("exec", "-- schema\nCREATE TABLE t(a UNIQUE)"),
    ("exec", "CREATE VIRTUAL TABLE f USING fts5(a)"),
    ("run", "-- add\nINSERT INTO t VALUES (1)"),
    ("run", "INSERT INTO t VALUES (1); -- again"),
    ("run", "INSERT INTO t VALUES (2); -- tail"),
    ("run", "INSERT INTO f VALUES ('a\u{85}b')"),
    ("run", "INSERT INTO t VALUES ('c\u{FEFF}\u{A0}d')"),
    ("run", "INSERT INTO nowhere VALUES (0)"),
    ("exec", "BEGIN; INSERT INTO t VALUES (4); COMMIT"),
    ("exec", "INSERT INTO t VALUES (4)"),
    ("run", "BEGIN"),
    ("run", "COMMIT"),
    ("get", "SELECT count(*) AS n FROM t"),
    ("all", "SELECT a FROM t"),
];

#[test]
fn port_side() {
    if std::env::var_os(ROLE).is_none() {
        return;
    }
    sb_sqlite::on_statement(sb_replay::crash::sql_point);
    let home = std::env::var("HOME").unwrap();
    let db = sb_sqlite::open_database(&format!("{home}/db")).unwrap();
    for line in std::io::stdin().lock().lines() {
        let words = json::parse(&line.unwrap()).unwrap();
        let words = words.as_array().unwrap();
        let operation = words[0].as_str().unwrap().to_string_lossy();
        let text = words[1].as_str().unwrap().to_string_lossy();
        // A statement that fails is part of the script.
        let _ = match operation.as_str() {
            "exec" => sb_sqlite::exec(&db, &text),
            "pragma" => sb_sqlite::pragma(&db, &text).map(drop),
            "run" => sb_sqlite::run(&db, &text, &[]).map(drop),
            "get" => sb_sqlite::get(&db, &text, &[]).map(drop),
            "all" => sb_sqlite::all(&db, &text, &[]).map(drop),
            other => panic!("an operation the port's side does not have: {other}"),
        };
    }
}

fn sides() -> [Side; 2] {
    let port = Side::new(std::env::current_exe().unwrap())
        .arg("port_side")
        .arg("--exact")
        .arg("--test-threads=1")
        .env(ROLE, "driver");
    [stand_in("statements.mjs"), port]
}

fn script() -> Input {
    let lines = SCRIPT.iter().map(|(operation, text)| {
        let words = json::Value::Array(vec![(*operation).into(), (*text).into()]);
        format!("{}\n", json::stringify(&words).unwrap())
    });
    Input {
        stdin: lines.collect::<String>().into_bytes(),
        ..Input::default()
    }
}

/// Where each side stops, and whether both left the same database there.
fn both(bench: &Bench, crash: &Crash) -> (Option<String>, Option<String>) {
    let input = script();
    let [original, port] = sides().map(|side| match bench.crash(&side, &input, crash) {
        Ok(effects) => Some(effects),
        Err(ShadowError::NotReached { .. }) => None,
        Err(e) => panic!("{e}"),
    });
    if let (Some(original), Some(port)) = (&original, &port) {
        let left: Vec<_> = differences(original, port)
            .into_iter()
            .filter(|d| d.path.contains("home/db"))
            .collect();
        assert_eq!(left, [], "{crash:?}");
    }
    (
        original.and_then(|e| e.stopped_at),
        port.and_then(|e| e.stopped_at),
    )
}

#[test]
fn every_point_has_the_same_name_and_number_on_both_sides() {
    let bench = bench();
    let mut names = Vec::new();
    for nth in 1.. {
        let (original, port) = both(&bench, &Crash::at("", nth));
        assert_eq!(original, port, "point {nth}, after {names:?}");
        match original {
            Some(name) => names.push(name),
            None => break,
        }
    }
    // Two points a statement, one for one that fails while running, none for one that cannot be
    // prepared: not an empty agreement.
    assert_eq!(names.len(), 2 * SCRIPT.len() - 4, "{names:#?}");
    assert_eq!(names[2], "before sql -- schema CREATE TABLE t(a UNIQUE)");
    assert!(
        names.contains(&"after sql INSERT INTO t VALUES (2); -- tail".to_owned()),
        "{names:#?}"
    );
}

#[test]
fn a_prefix_of_a_points_name_stops_both_sides() {
    let bench = bench();
    for prefix in [
        "before",
        "before sql",
        "after sql -- add",
        "before sql BEGIN",
    ] {
        let (original, port) = both(&bench, &Crash::at(prefix, 1));
        assert!(original.is_some(), "{prefix}");
        assert_eq!(original, port, "{prefix}");
    }
}

#[test]
fn a_count_that_is_not_one_is_refused_by_both_sides() {
    let bench = bench();
    for nth in ["2.0", "0x2", " 2", "+2", "3e0", "", "x", "0"] {
        for side in sides() {
            let side = side.env("SB_CRASH_NTH", nth);
            let crash = Crash::at("after sql", 1);
            match bench.crash(&side, &script(), &crash) {
                Err(ShadowError::NotReached { stderr, .. }) => {
                    assert!(stderr.contains("SB_CRASH_NTH"), "{nth:?}: {stderr}");
                }
                other => panic!("{nth:?}: {other:?}"),
            }
        }
    }
}
