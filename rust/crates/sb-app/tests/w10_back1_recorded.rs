//! W10-BACK1: what the change of engine rests on, as the original recorded it
//! (`rust/fixtures/sb-app/W10-BACK1/record.ts`): the lines of `ps` the Node engine takes for a
//! runtime, and the learning store on a file with and without the full-text index.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::path::PathBuf;

use sb_app::core::auto_updater::parse_ps_runtime_processes;
use sb_contracts::learning::types::{ErrorCategory, ErrorPattern};
use sb_js::json::{self, Value};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_replay::{Case, Outcome, TempDir};
use sb_sqlite::Db;

fn cases(op: &str) -> Vec<Case> {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-app/W10-BACK1/cases.json");
    let found: Vec<Case> = sb_replay::load(&file)
        .unwrap()
        .into_iter()
        .filter(|c| c.op == op)
        .collect();
    assert!(!found.is_empty(), "no case of {op}");
    found
}

fn ok(case: &Case) -> &Value {
    match &case.expect {
        Outcome::Ok(value) => value,
        other => panic!("{}: {other:?}", case.name),
    }
}

fn member<'a>(value: &'a Value, name: &str) -> &'a Value {
    match value {
        Value::Object(object) => object.get(name).unwrap(),
        other => panic!("no {name} in {other:?}"),
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string_lossy(),
        other => panic!("not a text: {other:?}"),
    }
}

fn list(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        other => panic!("not a list: {other:?}"),
    }
}

#[test]
fn the_lines_of_ps_taken_for_a_runtime() {
    for case in cases("ps") {
        let found = parse_ps_runtime_processes(&text(&case.input));
        let found: Vec<(f64, String)> = found.into_iter().map(|p| (p.pid, p.command)).collect();
        let expected: Vec<(f64, String)> = list(ok(&case))
            .iter()
            .map(|p| match member(p, "pid") {
                Value::Number(pid) => (*pid, text(member(p, "command"))),
                other => panic!("not a pid: {other:?}"),
            })
            .collect();
        assert_eq!(found, expected, "{}", case.name);
    }
}

/// The table as it is before any full-text index, as the recording makes it.
const TABLE: &str = "CREATE TABLE error_patterns (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, category TEXT NOT NULL, code_pattern TEXT,
  message_pattern TEXT NOT NULL UNIQUE, file_patterns TEXT NOT NULL,
  occurrence_count INTEGER NOT NULL DEFAULT 1, solution_instinct_id TEXT,
  first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL)";

const PINNED: f64 = 1_800_000_000_000.0;

fn upsert(storage: &LearningStorage, message: &Value, n: usize) -> Result<(), String> {
    let files = if n % 2 == 1 {
        vec!["a.cs".into()]
    } else {
        Vec::new()
    };
    let seen = PINNED + n as f64;
    let pattern = ErrorPattern {
        id: format!("error_{n}"),
        name: "unknown pattern".into(),
        category: ErrorCategory::Unknown,
        code_pattern: None,
        message_pattern: match message {
            Value::String(text) => text.clone(),
            other => panic!("not a message: {other:?}"),
        },
        stack_pattern: None,
        file_patterns: files,
        tool_patterns: None,
        occurrence_count: 1.0,
        solution_instinct_id: None,
        first_seen: seen,
        last_seen: seen,
        average_resolution_ms: None,
        is_active: true,
    };
    storage
        .upsert_error_pattern(&pattern)
        .map_err(|e| e.to_string())
}

/// The case's store made by the port: what each upsert said, and what the file then holds.
fn learning(input: &Value) -> Vec<(&'static str, String)> {
    let written = list(member(input, "written")).to_vec();
    let upserts = list(member(input, "upserts")).to_vec();
    let indexed = matches!(member(input, "indexed"), Value::Bool(true));
    let done = sb_rt::run(async move {
        let dir = TempDir::new().unwrap();
        let file = dir.join("learning.db");
        let db = Db::spawn().unwrap();
        if !indexed {
            let raw = db.open(&file).unwrap();
            let rows = written.clone();
            db.with(&raw, move |c| {
                sb_sqlite::exec(c, TABLE)?;
                for (i, message) in rows.into_iter().enumerate() {
                    sb_sqlite::run(
                        c,
                        "INSERT INTO error_patterns VALUES (?, 'unknown pattern', 'unknown', NULL, ?, '[]', 1, NULL, 1, 1)",
                        &[format!("error_old_{i}").into(), message],
                    )?;
                }
                Ok::<_, sb_sqlite::DbError>(())
            })
            .unwrap();
            db.close(&raw).unwrap();
        }
        let storage = LearningStorage::with_strada_home(db.clone(), file.clone(), dir.join("home"));
        storage.initialize().unwrap();
        if indexed {
            for (i, message) in written.iter().enumerate() {
                upsert(&storage, message, i).unwrap();
            }
        }
        let said: Vec<Value> = upserts
            .iter()
            .enumerate()
            .map(|(i, message)| match upsert(&storage, message, 100 + i) {
                Ok(()) => Value::from("counted"),
                Err(e) => Value::from(e.as_str()),
            })
            .collect();
        storage.close().unwrap();
        let read = db.open(&file).unwrap();
        let mut found = vec![("done", json::stringify(&Value::Array(said)).unwrap())];
        for (name, sql) in [
            (
                "schema",
                r"SELECT name, sql FROM sqlite_master WHERE name LIKE 'error_patterns\_%' ESCAPE '\' ORDER BY name",
            ),
            (
                "counts",
                "SELECT message_pattern AS message, occurrence_count AS count FROM error_patterns ORDER BY rowid",
            ),
            (
                "found",
                "SELECT rowid AS row FROM error_patterns_fts WHERE error_patterns_fts MATCH 'error' ORDER BY rowid",
            ),
        ] {
            let rows = db
                .with(&read, move |c| sb_sqlite::all(c, sql, &[]))
                .unwrap();
            let rows = rows.into_iter().map(Value::Object).collect();
            found.push((name, json::stringify(&Value::Array(rows)).unwrap()));
        }
        db.close(&read).unwrap();
        found
    });
    done.unwrap()
}

#[test]
fn the_learning_store_with_and_without_the_index() {
    for case in cases("learning") {
        let expected = ok(&case);
        for (name, found) in learning(&case.input) {
            let recorded = json::stringify(member(expected, name)).unwrap();
            assert_eq!(found, recorded, "{}: {name}", case.name);
        }
    }
}
