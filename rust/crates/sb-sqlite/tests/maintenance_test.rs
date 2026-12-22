//! The cases of `core/database-backup.test.ts` whose subject is the exclusion alone: asking,
//! claiming and configuring. Those that restore belong to the backup unit.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use common::TempDir;
use sb_js::json;
use sb_sqlite::{
    DbError, MAINTENANCE_LOCK_FILE, SqliteProfile, acquire_maintenance_exclusion,
    assert_no_maintenance_exclusion, configure_sqlite_pragmas, exec, open_database,
};

const DEAD: &str =
    r#"{"pid":999999999,"startedAtIso":"2026-01-01T00:00:00.000Z","purpose":"restore"}"#;

fn refused(result: Result<(), DbError>) {
    let message = result.unwrap_err().to_string().to_lowercase();
    assert!(message.contains("maintenance"), "{message}");
}

/// `toThrow(/maintenance operation/i)`: the refusal of an opener, not of a claim.
fn refused_as_operation(result: Result<(), DbError>) {
    let message = result.unwrap_err().to_string().to_lowercase();
    assert!(message.contains("maintenance operation"), "{message}");
}

fn claim(dir: &str) -> Result<(), DbError> {
    acquire_maintenance_exclusion(dir, "restore").map(|mut held| held.release().unwrap())
}

#[test]
fn lets_a_store_open_the_database_again_once_the_exclusion_is_gone() {
    let dir = TempDir::new();
    let guarded = dir.join("guarded");
    fs::create_dir(&guarded).unwrap();
    let mut held = acquire_maintenance_exclusion(&guarded, "restore").unwrap();
    let asked = || assert_no_maintenance_exclusion(&guarded, "open learning.db");
    // Only a live holder blocks: a lock left by a dead process must never wedge the daemon out
    // of its own databases.
    refused(asked());
    fs::write(format!("{guarded}/{MAINTENANCE_LOCK_FILE}"), DEAD).unwrap();
    asked().unwrap();
    held.release().unwrap();
    asked().unwrap();
}

#[test]
fn never_removes_a_lock_it_did_not_write() {
    let dir = TempDir::new();
    let lock = dir.join(MAINTENANCE_LOCK_FILE);
    fs::write(&lock, DEAD).unwrap();
    for _ in 0..2 {
        refused(claim(dir.path()));
        assert_eq!(fs::read_to_string(&lock).unwrap(), DEAD);
    }
}

#[test]
fn does_not_read_an_empty_lock_as_corrupt_and_never_writes_a_partial_one() {
    let dir = TempDir::new();
    let lock = dir.join(MAINTENANCE_LOCK_FILE);
    // An empty lock is what another claimant looks like between creating and writing.
    fs::write(&lock, "").unwrap();
    refused(claim(dir.path()));
    assert!(Path::new(&lock).exists());

    fs::remove_file(&lock).unwrap();
    let mut held = acquire_maintenance_exclusion(dir.path(), "restore").unwrap();
    let payload = json::parse(&fs::read_to_string(&lock).unwrap()).unwrap();
    assert_eq!(
        payload.get("pid").and_then(json::Value::as_number),
        Some(f64::from(std::process::id()))
    );
    assert_eq!(payload.get("purpose"), Some(&"restore".into()));
    held.release().unwrap();
    assert!(!Path::new(&lock).exists());
}

// `every store asks before opening (round 13 #18)`.

fn home_with_lock(dir: &TempDir, pid: u32) -> String {
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        format!("{home}/{MAINTENANCE_LOCK_FILE}"),
        format!(
            "{{\"pid\":{pid},\"purpose\":\"restore\",\"startedAtIso\":\"2026-01-01T00:00:00.000Z\"}}\n"
        ),
    )
    .unwrap();
    home
}

fn configure(file: &str, home: &str) -> Result<(), DbError> {
    let db = open_database(file)?;
    configure_sqlite_pragmas(&db, file, SqliteProfile::Memory, home)
}

fn size(file: &str) -> u64 {
    fs::metadata(file).unwrap().len()
}

#[test]
fn refuses_to_configure_a_database_while_a_live_maintenance_holder_is_swapping() {
    let dir = TempDir::new();
    let home = home_with_lock(&dir, std::process::id());
    let message = configure(&dir.join("memory.db"), &home)
        .unwrap_err()
        .to_string();
    assert!(message.contains("maintenance operation"), "{message}");
}

#[test]
fn a_refused_open_deletes_nothing_because_it_cannot_vouch_for_the_pathname() {
    let dir = TempDir::new();
    let home = home_with_lock(&dir, std::process::id());
    let file = dir.join("memory.db");
    refused_as_operation(configure(&file, &home));
    // The file the open created is still there, and that is the safe answer.
    assert_eq!(size(&file), 0);
}

#[test]
fn a_refused_open_never_removes_a_database_that_has_content() {
    let dir = TempDir::new();
    let home = home_with_lock(&dir, std::process::id());
    let file = dir.join("memory.db");
    {
        let seed = open_database(&file).unwrap();
        exec(
            &seed,
            "CREATE TABLE kept (id INTEGER PRIMARY KEY); INSERT INTO kept VALUES (1)",
        )
        .unwrap();
    }
    let before = size(&file);
    assert!(before > 0);
    refused_as_operation(configure(&file, &home));
    assert_eq!(size(&file), before);
    let reopened = open_database(&file).unwrap();
    let count = sb_sqlite::get(&reopened, "SELECT COUNT(*) AS n FROM kept", &[])
        .unwrap()
        .unwrap();
    assert_eq!(count.get("n"), Some(&1.0.into()));
}

#[test]
fn a_lock_left_by_a_dead_holder_never_keeps_the_daemon_out_of_its_own_store() {
    let dir = TempDir::new();
    let home = home_with_lock(&dir, 0x7fff_fffe);
    configure(&dir.join("memory.db"), &home).unwrap();
}

/// Where the port differs on purpose: the message is a Rust string, so a lone surrogate in a
/// hand-written lock is U+FFFD, which is also what the original writes out as UTF-8.
#[test]
fn a_lone_surrogate_in_the_holders_words_is_a_replacement_character() {
    let dir = TempDir::new();
    let lock = format!(
        r#"{{"pid":{},"purpose":"\ud800\ud83d\ude00"}}"#,
        std::process::id()
    );
    fs::write(dir.join(MAINTENANCE_LOCK_FILE), lock).unwrap();
    let message = assert_no_maintenance_exclusion(dir.path(), "open a.db")
        .unwrap_err()
        .to_string();
    assert!(message.contains("(\u{FFFD}\u{1F600})"), "{message}");
}
