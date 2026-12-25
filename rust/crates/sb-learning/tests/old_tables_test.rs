//! A table that the port leaves out stays in the database that has it, rows and all.

#![allow(clippy::unwrap_used)]

use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;

#[test]
fn an_old_evolution_proposals_row_survives_initialize() {
    sb_rt::run(async {
        let dir = TempDir::new().unwrap();
        let path = dir.join("learning.db");
        std::fs::copy(
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../fixtures/sb-learning/W5-LRN1/scenarios-db/permanent.db"
            ),
            &path,
        )
        .unwrap();
        let storage =
            LearningStorage::with_strada_home(Db::spawn().unwrap(), path, dir.join("home"));
        storage.initialize().unwrap();
        let (db, handle) = storage.get_database().unwrap();
        let rows = db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT id FROM evolution_proposals", &[])
            })
            .unwrap();
        assert_eq!(rows.len(), 1);
        storage.close().unwrap();
    })
    .unwrap();
}
