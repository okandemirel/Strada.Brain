//! The say around each call that runs SQL (`on_statement`), which the crash run stops the port
//! at. One test: the hook is for the whole process.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

use std::sync::Mutex;

use sb_sqlite::{all, check, exec, get, on_statement, open_database, pragma, run};

static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn note(phase: &str, sql: &str) {
    SAID.lock().unwrap().push(format!("{phase} {sql}"));
}

fn second(_: &str, _: &str) {
    SAID.lock().unwrap().push("the second hook".to_owned());
}

fn said() -> Vec<String> {
    std::mem::take(&mut SAID.lock().unwrap())
}

#[test]
fn says_each_call_as_it_was_given() {
    let db = open_database(":memory:").unwrap();
    on_statement(note);
    on_statement(second);
    let both = |sql: &str| vec![format!("before {sql}"), format!("after {sql}")];

    // A script is one call, comments and all, on a connection opened before the hook too. The
    // trigger and what the full-text table runs inside itself are none.
    let script = "-- schema\nCREATE TABLE t (a UNIQUE);\nCREATE VIRTUAL TABLE f USING fts5(a);\n\
                  CREATE TRIGGER kept AFTER INSERT ON t BEGIN INSERT INTO f VALUES (new.a); END;";
    exec(&db, script).unwrap();
    assert_eq!(said(), both(script));

    let insert = "INSERT INTO t VALUES (1); -- tail";
    run(&db, insert, &[]).unwrap();
    assert_eq!(said(), both(insert));
    get(&db, "SELECT a FROM t", &[]).unwrap();
    assert_eq!(said(), both("SELECT a FROM t"));
    all(&db, "SELECT a FROM f", &[]).unwrap();
    assert_eq!(said(), both("SELECT a FROM f"));
    pragma(&db, "user_version = 7").unwrap();
    assert_eq!(said(), both("PRAGMA user_version = 7"));

    // A call that fails has no "after": run into a constraint, or bound with too much.
    assert!(run(&db, insert, &[]).is_err());
    assert!(run(&db, "SELECT 1", &[1.0.into()]).is_err());
    assert_eq!(
        said(),
        [format!("before {insert}"), "before SELECT 1".to_owned()]
    );
    // What cannot be prepared is not run, and preparing is not running.
    assert!(run(&db, "INSERT INTO nowhere VALUES (1)", &[]).is_err());
    check(&db, "SELECT a FROM t").unwrap();
    assert_eq!(said(), Vec::<String>::new());
}
