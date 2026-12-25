//! `src/learning/storage/migrations/migration-backup.test.ts`.

#![allow(clippy::unwrap_used)]

use sb_js::json::Value;
use sb_learning::learning::storage::migrations::{Migration, MigrationRunner};
use sb_replay::TempDir;
use sb_sqlite::Db;

#[test]
fn holds_every_committed_row_including_those_not_yet_checkpointed() {
    let dir = TempDir::new().unwrap();
    let path = dir.join("learning.db");
    let db = Db::spawn().unwrap();
    let handle = db.open(&path).unwrap();
    db.with(&handle, |c| {
        sb_sqlite::exec(
            c,
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE instincts (id TEXT PRIMARY KEY);
             INSERT INTO instincts (id) VALUES ('committed-before-migration')",
        )
    })
    .unwrap();

    MigrationRunner::new(db.clone(), handle.clone(), path.clone())
        .run(vec![Migration {
            name: "999-test".to_owned(),
            up: Box::new(|c, _| sb_sqlite::exec(c, "CREATE TABLE extra (x INTEGER)")),
        }])
        .unwrap();

    let backups: Vec<String> = sb_js::dir::read_dir_sorted(dir.path())
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .filter(|name| name.starts_with("learning.db.bak-"))
        .collect();
    assert_eq!(backups.len(), 1);
    let backup = db.open(&dir.join(&backups[0])).unwrap();
    let rows = db
        .with(&backup, |c| {
            sb_sqlite::all(c, "SELECT id FROM instincts", &[])
        })
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].get("id"),
        Some(&Value::from("committed-before-migration"))
    );
}
