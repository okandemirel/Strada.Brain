//! A daemon database in a folder of its own, for the ported test files.

use std::rc::Rc;

use sb_js::json::Object;
use sb_records::daemon::daemon_storage::DaemonStorage;

use crate::common::TempDir;
use crate::rec1_common::db;

pub struct Fresh {
    pub storage: Rc<DaemonStorage>,
    pub file: String,
    pub dir: TempDir,
}

pub fn storage_at(dir: &TempDir, file: &str) -> Rc<DaemonStorage> {
    Rc::new(DaemonStorage::new(db(), file).with_strada_home(dir.join("home")))
}

/// A storage over a file that does not exist yet, not initialized.
pub fn unopened() -> Fresh {
    let dir = TempDir::new();
    let file = dir.join("daemon.db");
    let storage = storage_at(&dir, &file);
    Fresh { storage, file, dir }
}

pub fn fresh() -> Fresh {
    let fresh = unopened();
    fresh.storage.initialize().unwrap();
    fresh
}

/// The test's own SQL on a connection of its own.
pub fn exec(file: &str, sql: &str) {
    let connection = sb_sqlite::open_database(file).unwrap();
    sb_sqlite::exec(&connection, sql).unwrap();
}

pub fn query(file: &str, sql: &str) -> Vec<Object> {
    let connection = sb_sqlite::open_database(file).unwrap();
    sb_sqlite::all(&connection, sql, &[]).unwrap()
}

/// One column of a query, as text.
pub fn column(file: &str, sql: &str, name: &str) -> Vec<String> {
    query(file, sql)
        .iter()
        .map(|row| {
            row.get(name)
                .and_then(|v| v.as_str())
                .unwrap()
                .to_string_lossy()
        })
        .collect()
}

pub fn tables(file: &str) -> Vec<String> {
    column(
        file,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
        "name",
    )
}
