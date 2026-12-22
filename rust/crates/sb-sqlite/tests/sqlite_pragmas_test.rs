//! `memory/unified/sqlite-pragmas.test.ts`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::fs;

use common::TempDir;
use sb_js::json::{Object, Value};
use sb_sqlite::{
    Connection, SqliteProfile, configure_sqlite_pragmas, exec, open_database, pragma, run,
    validate_and_repair_sqlite,
};

/// The test's `corruptIndexPage`: one key byte of a live cell of an index leaf page is changed,
/// so the page stays valid and no longer matches the table, which a `REINDEX` repairs.
fn corrupt_index_page(file: &str) {
    let page_size = {
        let probe = open_database(file).unwrap();
        number(&probe, "page_size") as usize
    };
    let mut bytes = fs::read(file).unwrap();
    let mut start = page_size;
    while start < bytes.len() {
        let page = start;
        start += page_size;
        if bytes[page] != 0x0a {
            continue;
        }
        let word = |at: usize| usize::from(u16::from_be_bytes([bytes[at], bytes[at + 1]]));
        if word(page + 3) == 0 {
            continue;
        }
        let cell = page + word(page + 8);
        let Some(at) = bytes[cell..].windows(4).position(|w| w == b"row-") else {
            continue;
        };
        if at >= 80 {
            continue;
        }
        bytes[cell + at + 1] = b'x';
        fs::write(file, bytes).unwrap();
        return;
    }
    panic!("no index leaf page containing a key was found");
}

fn rows(connection: &Connection, source: &str) -> Vec<Object> {
    pragma(connection, source).unwrap()
}

/// `db.pragma(name, { simple: true })`.
fn simple(connection: &Connection, name: &str) -> Value {
    rows(connection, name)[0].iter().next().unwrap().1.clone()
}

fn number(connection: &Connection, name: &str) -> f64 {
    simple(connection, name).as_number().unwrap()
}

fn checks(connection: &Connection) -> Vec<String> {
    rows(connection, "integrity_check")
        .iter()
        .map(|r| {
            r.get("integrity_check")
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy()
        })
        .collect()
}

#[test]
fn repairs_a_corrupt_index_with_a_real_reindex_and_returns_true() {
    let dir = TempDir::new();
    let file = dir.join("memory.db");
    {
        let seed = open_database(&file).unwrap();
        exec(
            &seed,
            "CREATE TABLE t (x TEXT); CREATE INDEX idx_t_x ON t(x); BEGIN",
        )
        .unwrap();
        for i in 0..400 {
            run(
                &seed,
                "INSERT INTO t (x) VALUES (?)",
                &[format!("row-{i}-{}", "p".repeat(40)).into()],
            )
            .unwrap();
        }
        exec(&seed, "COMMIT").unwrap();
    }

    corrupt_index_page(&file);

    let damaged = open_database(&file).unwrap();
    assert_ne!(checks(&damaged)[0], "ok", "precondition: really corrupt");
    let healthy = validate_and_repair_sqlite(&damaged, SqliteProfile::Memory);
    assert_eq!(checks(&damaged), ["ok"]);
    assert!(healthy);
}

#[test]
fn returns_true_untouched_for_a_healthy_database() {
    let dir = TempDir::new();
    let db = open_database(&dir.join("memory.db")).unwrap();
    exec(
        &db,
        "CREATE TABLE t (x TEXT); CREATE INDEX idx_t_x ON t(x); INSERT INTO t VALUES ('a');",
    )
    .unwrap();
    assert!(validate_and_repair_sqlite(&db, SqliteProfile::Memory));
}

fn configured(dir: &TempDir, profile: SqliteProfile) -> Connection {
    let db = open_database(":memory:").unwrap();
    configure_sqlite_pragmas(&db, ":memory:", profile, &dir.join("home")).unwrap();
    db
}

/// `cache_size`, `busy_timeout`, `synchronous` (1 is NORMAL), `temp_store` (2 is MEMORY) and
/// `foreign_keys`.
fn settings(connection: &Connection) -> [f64; 5] {
    [
        "cache_size",
        "busy_timeout",
        "synchronous",
        "temp_store",
        "foreign_keys",
    ]
    .map(|name| number(connection, name))
}

fn assert_profile(profile: SqliteProfile, cache_size: f64) {
    let dir = TempDir::new();
    let db = configured(&dir, profile);
    assert_eq!(settings(&db), [cache_size, 5000.0, 1.0, 2.0, 1.0]);
}

#[test]
fn sets_correct_pragmas_for_memory_profile_16mb_cache() {
    let dir = TempDir::new();
    let db = configured(&dir, SqliteProfile::Memory);
    assert_eq!(settings(&db), [-16000.0, 5000.0, 1.0, 2.0, 1.0]);
    // An in-memory database answers "memory", not "wal".
    assert_eq!(simple(&db, "journal_mode"), Value::from("memory"));
}

#[test]
fn sets_correct_pragmas_for_learning_profile_16mb_cache_not_64mb() {
    assert_profile(SqliteProfile::Learning, -16000.0);
}

#[test]
fn sets_correct_pragmas_for_tasks_profile_8mb_cache() {
    assert_profile(SqliteProfile::Tasks, -8000.0);
}

#[test]
fn sets_correct_pragmas_for_preferences_profile_2mb_cache() {
    assert_profile(SqliteProfile::Preferences, -2000.0);
}

const FOUR: [SqliteProfile; 4] = [
    SqliteProfile::Memory,
    SqliteProfile::Learning,
    SqliteProfile::Tasks,
    SqliteProfile::Preferences,
];

#[test]
fn all_profiles_set_wal_normal_sync_temp_store_memory_foreign_keys_on() {
    let dir = TempDir::new();
    for profile in FOUR {
        let db = configured(&dir, profile);
        let [_, busy_timeout, synchronous, temp_store, foreign_keys] = settings(&db);
        assert_eq!(
            [synchronous, temp_store, foreign_keys, busy_timeout],
            [1.0, 2.0, 1.0, 5000.0]
        );
    }
}

#[test]
fn sqlite_profile_type_prevents_invalid_profiles_at_compile_time() {
    let dir = TempDir::new();
    let db = open_database(":memory:").unwrap();
    for profile in FOUR {
        configure_sqlite_pragmas(&db, ":memory:", profile, &dir.join("home")).unwrap();
    }
}

/// The flags of `rust/.cargo/config.toml` reached the build. better-sqlite3 has them in
/// `deps/defines.gypi`.
#[test]
fn compiled_as_node_compiles_it() {
    let db = open_database(":memory:").unwrap();
    let options: Vec<String> = rows(&db, "compile_options")
        .iter()
        .map(|r| {
            r.get("compile_options")
                .and_then(Value::as_str)
                .unwrap()
                .to_string_lossy()
        })
        .collect();
    for wanted in [
        "DQS=0",
        "DEFAULT_CACHE_SIZE=-16000",
        "DEFAULT_WAL_SYNCHRONOUS=1",
        "LIKE_DOESNT_MATCH_BLOBS",
        "DEFAULT_FOREIGN_KEYS",
        "ENABLE_FTS5",
        "ENABLE_MATH_FUNCTIONS",
    ] {
        assert!(options.iter().any(|o| o == wanted), "{wanted}: {options:?}");
    }
    assert!(!options.iter().any(|o| o == "USE_URI"), "{options:?}");
    let version = sb_sqlite::get(&db, "SELECT sqlite_version() AS v", &[]).unwrap();
    assert_eq!(version.unwrap().get("v"), Some(&Value::from("3.53.2")));
}
