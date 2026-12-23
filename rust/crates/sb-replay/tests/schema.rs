//! The schema differ on the shapes the app's stores have: full-text tables with their shadow
//! tables, `WITHOUT ROWID`, blobs, text with a NUL, triggers, views, a log not yet folded in.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use sb_js::json::Value;
use sb_replay::TempDir;
use sb_replay::schema::{differences, dump};
use sb_sqlite::Connection;

const STORE: &str = "
    PRAGMA journal_mode = WAL;
    PRAGMA wal_autocheckpoint = 0;
    PRAGMA user_version = 3;
    CREATE TABLE notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT, vector BLOB, n REAL, loose);
    CREATE TABLE links (a TEXT, b TEXT, PRIMARY KEY (a, b)) WITHOUT ROWID;
    CREATE VIRTUAL TABLE notes_fts USING fts5(body);
    CREATE INDEX notes_body ON notes (body);
    CREATE VIEW short AS SELECT id FROM notes WHERE length(body) < 4;
    CREATE TRIGGER indexed AFTER INSERT ON notes BEGIN
      INSERT INTO notes_fts (rowid, body) VALUES (new.id, new.body);
    END;
    INSERT INTO notes (body, vector, n, loose) VALUES ('first note', x'00ff10', 1.5, 0.0);
    INSERT INTO notes (body, vector, n) VALUES ('a' || char(0) || 'b', NULL, -0.0);
    INSERT INTO links VALUES ('x', 'y');
";

/// The store, and `extra` after it, with the log left beside the file.
fn made(dir: &TempDir, name: &str, extra: &str) -> (Connection, String) {
    let file = dir.join(name);
    let connection = sb_sqlite::open_database(&file).unwrap();
    sb_sqlite::exec(&connection, STORE).unwrap();
    sb_sqlite::exec(&connection, extra).unwrap();
    assert!(Path::new(&format!("{file}-wal")).metadata().unwrap().len() > 0);
    (connection, file)
}

fn read(connection: &Connection) -> Value {
    dump(|sql| {
        sb_sqlite::all(connection, sql, &[])
            .map(|rows| rows.into_iter().map(Value::Object).collect())
    })
    .unwrap()
}

#[test]
fn two_stores_made_alike_have_no_differences() {
    let dir = TempDir::new().unwrap();
    let (one, _) = made(&dir, "one.db", "");
    let (two, _) = made(&dir, "two.db", "");
    let dumped = read(&one);
    assert_eq!(differences(&dumped, &read(&two)), []);
    // Not an empty agreement.
    let tables = dumped.get("tables").unwrap();
    for table in [
        "notes",
        "links",
        "notes_fts",
        "notes_fts_data",
        "sqlite_sequence",
    ] {
        let rows = tables.get(table).and_then(|t| t.get("rows"));
        assert!(
            !rows.and_then(Value::as_array).unwrap().is_empty(),
            "{table}"
        );
    }
}

#[test]
fn each_planted_difference_is_reported_where_it_is() {
    let dir = TempDir::new().unwrap();
    let (original, _) = made(&dir, "original.db", "");
    let original = read(&original);
    let planted = [
        // The same number as a number and as text.
        ("UPDATE links SET b = 1", "tables.links.rows[0]."),
        // A byte of a blob.
        (
            "UPDATE notes SET vector = x'00ff11' WHERE id = 1",
            "tables.notes.rows[",
        ),
        // Past a NUL, where `quote` stops.
        (
            "UPDATE notes SET body = 'a' || char(0) || 'c' WHERE id = 2",
            "tables.notes.rows[",
        ),
        // One unit in the last place.
        (
            "UPDATE notes SET n = 1.5000000000000002 WHERE id = 1",
            "tables.notes.rows[",
        ),
        // A column with no type keeps the sign of a zero.
        (
            "UPDATE notes SET loose = -0.0 WHERE id = 1",
            "tables.notes.rows[",
        ),
        (
            "INSERT INTO notes_fts (body) VALUES ('only here')",
            "tables.notes_fts.rows[",
        ),
        (
            "DROP INDEX notes_body; CREATE INDEX notes_body ON notes (body DESC)",
            "master[",
        ),
        (
            "ALTER TABLE links ADD COLUMN c TEXT",
            "tables.links.info[2]",
        ),
        ("DROP VIEW short", "master["),
        ("PRAGMA user_version = 4", "userVersion[0].user_version"),
        ("CREATE TABLE extra (x)", "tables.extra"),
    ];
    for (i, (change, place)) in planted.into_iter().enumerate() {
        let (port, _) = made(&dir, &format!("port-{i}.db"), change);
        let found = differences(&original, &read(&port));
        assert!(
            found.iter().any(|d| d.path.starts_with(place)),
            "{change}: {found:?}"
        );
    }
}

#[test]
fn a_setting_of_the_file_itself_is_reported() {
    let dir = TempDir::new().unwrap();
    let of = |name: &str, pragma: &str| {
        let connection = sb_sqlite::open_database(&dir.join(name)).unwrap();
        // Before the first table: the last three are fixed once the file has one.
        sb_sqlite::exec(&connection, pragma).unwrap();
        sb_sqlite::exec(&connection, "CREATE TABLE t (a); INSERT INTO t VALUES (1);").unwrap();
        read(&connection)
    };
    let original = of("original.db", "");
    let planted = [
        ("PRAGMA application_id = 5", "applicationId"),
        ("PRAGMA page_size = 8192", "pageSize"),
        ("PRAGMA auto_vacuum = FULL", "autoVacuum"),
        ("PRAGMA encoding = 'UTF-16le'", "encoding"),
    ];
    for (i, (pragma, place)) in planted.into_iter().enumerate() {
        let found = differences(&original, &of(&format!("port-{i}.db"), pragma));
        assert!(
            found.iter().any(|d| d.path.starts_with(place)),
            "{pragma}: {found:?}"
        );
    }
}

#[test]
fn both_dumpers_say_the_same_of_a_database() {
    let dir = TempDir::new().unwrap();
    let mut made = 0;
    let report = sb_replay::assert_replay(&common::fixture("schema.json"), |case| {
        made += 1;
        let connection = sb_sqlite::open_database(&dir.join(&format!("{made}.db"))).unwrap();
        let sql = case.input.get("sql").and_then(Value::as_str).unwrap();
        sb_sqlite::exec(&connection, &sql.to_string_lossy()).unwrap();
        sb_replay::Outcome::Ok(read(&connection))
    });
    assert_eq!(report.total, 9);
}
