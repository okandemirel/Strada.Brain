//! The DB thread itself, which the original has no counterpart of.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use common::TempDir;
use sb_sqlite::{Db, DbError, Handle, exec, get, run};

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

#[test]
fn the_last_db_to_go_closes_every_connection_before_it_returns() {
    let dir = TempDir::new();
    let file = dir.join("x.db");
    let wal = format!("{file}-wal");
    let db = Db::spawn().unwrap();
    let other = db.clone();
    let connection = db.open(&file).unwrap();
    db.with(&connection, |c| {
        exec(c, "PRAGMA journal_mode = WAL; CREATE TABLE t (n)")
    })
    .unwrap();
    drop(db);
    assert!(std::path::Path::new(&wal).exists());
    // A handle that is still held does not keep the thread.
    drop(other);
    assert!(!std::path::Path::new(&wal).exists());
    drop(connection);
}

/// The last `Db` can be dropped by a job, on the thread that would have to be waited for.
#[test]
fn a_job_that_drops_the_last_db_does_not_wait_for_itself() {
    let db = Db::spawn().unwrap();
    let (tell, told) = std::sync::mpsc::channel();
    let held = db.clone();
    let (go, gone) = std::sync::mpsc::channel::<()>();
    let caller = db.clone();
    let asking = std::thread::spawn(move || {
        caller.call(move |_| {
            gone.recv().unwrap();
            drop(held);
            tell.send(()).unwrap();
            Ok(())
        })
    });
    drop(db);
    go.send(()).unwrap();
    told.recv_timeout(std::time::Duration::from_secs(60))
        .unwrap();
    asking.join().unwrap().unwrap();
}

/// A thread local's destructor runs while its thread exits, where Windows holds the loader
/// lock: the last `Db` must not wait there for the database thread to end.
#[test]
fn a_thread_that_exits_holding_the_last_db_ends_with_it_closed() {
    thread_local! {
        static HELD: RefCell<Option<(Db, Handle)>> = const { RefCell::new(None) };
    }
    let dir = TempDir::new();
    let file = dir.join("x.db");
    let wal = format!("{file}-wal");
    let (tell, told) = std::sync::mpsc::channel();
    let watched = file.clone();
    std::thread::spawn(move || {
        std::thread::spawn(move || {
            let db = Db::spawn().unwrap();
            let connection = db.open(&watched).unwrap();
            db.with(&connection, |c| {
                exec(c, "PRAGMA journal_mode = WAL; CREATE TABLE t (n)")
            })
            .unwrap();
            HELD.set(Some((db, connection)));
        })
        .join()
        .unwrap();
        tell.send(()).unwrap();
    });
    told.recv_timeout(std::time::Duration::from_secs(60))
        .unwrap();
    assert!(!std::path::Path::new(&wal).exists());
}
