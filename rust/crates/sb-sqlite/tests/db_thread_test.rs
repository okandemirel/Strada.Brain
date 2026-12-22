//! The DB thread itself, which the original has no counterpart of.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use common::TempDir;
use sb_sqlite::{Db, DbError, exec, get, run};

#[test]
fn every_connection_lives_on_one_thread_that_is_not_the_callers() {
    let db = Db::spawn().unwrap();
    let here = std::thread::current().id();
    let ask = |db: &Db| db.call(|_| Ok(std::thread::current().id())).unwrap();
    let first = ask(&db);
    assert_ne!(first, here);
    assert_eq!(ask(&db.clone()), first);
}

#[test]
fn a_call_is_done_when_it_returns_and_calls_run_in_the_order_made() {
    let db = Db::spawn().unwrap();
    let dir = TempDir::new();
    let connection = db.open(&dir.join("x.db")).unwrap();
    db.with(&connection, |c| exec(c, "CREATE TABLE t (n INTEGER)"))
        .unwrap();
    for n in 0..100 {
        db.with(&connection, move |c| {
            run(c, "INSERT INTO t VALUES (?)", &[f64::from(n).into()])
        })
        .unwrap();
    }
    let ordered = db
        .with(&connection, |c| {
            get(c, "SELECT COUNT(*) AS n FROM t WHERE rowid = n + 1", &[])
        })
        .unwrap()
        .unwrap();
    assert_eq!(ordered.get("n"), Some(&100.0.into()));
}

#[test]
fn a_panic_in_a_job_reaches_the_caller_and_the_thread_goes_on() {
    let db = Db::spawn().unwrap();
    let caught = catch_unwind(AssertUnwindSafe(|| {
        db.call(|_| -> Result<(), DbError> { panic!("in the job") })
    }));
    let panic = caught.unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"in the job"));
    assert_eq!(db.call(|_| Ok(7)).unwrap(), 7);
}

#[test]
fn a_call_from_the_database_thread_panics_and_does_not_hang() {
    let db = Db::spawn().unwrap();
    let inside = db.clone();
    let caught = catch_unwind(AssertUnwindSafe(|| {
        db.call(move |_| inside.call(|_| Ok(())))
    }));
    assert!(caught.is_err());
}

#[test]
fn a_closed_or_dropped_connection_is_closed() {
    let db = Db::spawn().unwrap();
    let dir = TempDir::new();
    let file = dir.join("x.db");
    let wal = format!("{file}-wal");
    let written = || {
        let connection = db.open(&file).unwrap();
        db.with(&connection, |c| {
            exec(
                c,
                "PRAGMA journal_mode = WAL; CREATE TABLE IF NOT EXISTS t (n)",
            )
        })
        .unwrap();
        connection
    };
    // The last connection to close removes the write-ahead log.
    let connection = written();
    assert!(std::path::Path::new(&wal).exists());
    db.close(&connection).unwrap();
    assert!(!std::path::Path::new(&wal).exists());
    db.close(&connection).unwrap();
    let after = db.with(&connection, |_| Ok(()));
    assert_eq!(
        after.unwrap_err().to_string(),
        "The database connection is not open"
    );

    let dropped = written();
    drop(dropped);
    // The close is queued behind nothing: any later call comes after it.
    db.call(|_| Ok(())).unwrap();
    assert!(!std::path::Path::new(&wal).exists());
}
