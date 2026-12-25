//! The case of `src/daemon/daemon-storage.test.ts` that watches every statement of a
//! migration. The statement hook is one per process, so it has a test binary of its own.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

mod common;
mod rec1_common;
#[path = "rec1_common/storage.rs"]
mod storage;

use std::sync::Mutex;

use common::TempDir;
use rec1_common::db;
use sb_records::daemon::daemon_storage::DaemonStorage;
use storage::exec;

type Seen = Vec<(String, bool)>;
static STATEMENTS: Mutex<Seen> = Mutex::new(Vec::new());

/// The original patches the driver to ask, at each statement of the migration, whether a
/// second connection can take the write lock. The port asks at the same place through the
/// statement hook of `sb-sqlite`: `(statement, lock held)` for each schema read or write.
#[test]
fn holds_the_write_lock_while_it_inspects_and_alters_the_budget_tables() {
    static FILE: Mutex<String> = Mutex::new(String::new());
    fn probe(when: &str, sql: &str) {
        let budget = [
            "ALTER TABLE budget_",
            "CREATE TABLE budget_owners ",
            "DROP TABLE budget_owners",
            "PRAGMA table_info(budget_",
        ]
        .iter()
        .any(|p| sql.contains(p));
        let file = FILE.lock().unwrap().clone();
        if when != "before" || !budget || file.is_empty() {
            return;
        }
        let other = write_lock_is_held(&file);
        STATEMENTS
            .lock()
            .unwrap()
            .push((sql.trim().to_owned(), other));
    }
    let dir = TempDir::new();
    let file = dir.join("daemon.db");
    exec(
        &file,
        "CREATE TABLE budget_owners (owner_pid INTEGER PRIMARY KEY, owner_generation TEXT NOT NULL, heartbeat_at INTEGER NOT NULL)",
    );
    sb_sqlite::on_statement(probe);
    FILE.lock().unwrap().clone_from(&file);
    let storage = DaemonStorage::new(db(), file.as_str()).with_strada_home(dir.join("home"));
    storage.initialize().unwrap();
    FILE.lock().unwrap().clear();
    let seen = STATEMENTS.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|(s, _)| s.starts_with("ALTER TABLE budget_")),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|(s, _)| s.starts_with("PRAGMA table_info(budget_")),
        "{seen:?}"
    );
    assert!(seen.iter().all(|(_, held)| *held), "{seen:?}");
}

/// `true` when a second connection is refused the write lock.
fn write_lock_is_held(file: &str) -> bool {
    let other = sb_sqlite::open_database(file).unwrap();
    sb_sqlite::pragma(&other, "busy_timeout = 0").unwrap();
    let taken = sb_sqlite::exec(&other, "BEGIN IMMEDIATE").is_ok();
    if taken {
        sb_sqlite::exec(&other, "ROLLBACK").unwrap();
    }
    !taken
}
