//! `learning/storage/maintenance-exclusion.test.ts`, and the `LearningStorage` case of
//! `core/database-backup.test.ts`: a learning store takes part in a restore's exclusion. The
//! storage is told its Strada home, where the original sets `STRADA_HOME`.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_sqlite::{Db, MAINTENANCE_LOCK_FILE, acquire_maintenance_exclusion};

struct Fixture {
    _dir: TempDir,
    home: String,
    file: String,
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let home = dir.join("strada-home");
    std::fs::create_dir_all(&home).unwrap();
    let file = dir.join("learning.db");
    Fixture {
        _dir: dir,
        home,
        file,
    }
}

fn storage(f: &Fixture) -> LearningStorage {
    LearningStorage::with_strada_home(Db::spawn().unwrap(), f.file.clone(), f.home.clone())
}

#[test]
fn refuses_to_open_names_the_holder_and_opens_again_once_it_is_released() {
    let f = fixture();
    let mut held = acquire_maintenance_exclusion(&f.home, "restore").unwrap();
    sb_rt::run(async move {
        let blocked = storage(&f);
        let refused = blocked.initialize().unwrap_err().to_string();
        let pid = format!("pid {}", std::process::id());
        assert!(
            refused
                .find("maintenance operation (restore)")
                .is_some_and(|at| refused.get(at..).is_some_and(|rest| rest.contains(&pid))),
            "{refused}"
        );
        // It opened, and the restore's swap then replaced the file under this connection.
        assert!(!Path::new(&f.file).exists());
        held.release().unwrap();
        blocked.close().unwrap();

        let after = storage(&f);
        after.initialize().unwrap();
        assert!(Path::new(&f.file).exists());
        after.close().unwrap();
    })
    .unwrap();
}

#[test]
fn opens_through_a_lock_whose_holder_is_gone_rather_than_wedging_the_daemon() {
    let f = fixture();
    std::fs::write(
        Path::new(&f.home).join(MAINTENANCE_LOCK_FILE),
        r#"{"pid":999999999,"startedAtIso":"2026-01-01T00:00:00.000Z","purpose":"restore"}"#,
    )
    .unwrap();
    sb_rt::run(async move {
        let store = storage(&f);
        store.initialize().unwrap();
        assert!(Path::new(&f.file).exists());
        store.close().unwrap();
    })
    .unwrap();
}

/// The only place the question can be answered without creating anything.
#[test]
fn a_store_that_wants_no_file_created_asks_before_it_opens() {
    let f = fixture();
    let _held = acquire_maintenance_exclusion(&f.home, "restore").unwrap();
    sb_rt::run(async move {
        let refused = storage(&f).initialize().unwrap_err().to_string();
        assert!(
            refused.to_lowercase().contains("maintenance operation"),
            "{refused}"
        );
        assert!(!Path::new(&f.file).exists());
    })
    .unwrap();
}
