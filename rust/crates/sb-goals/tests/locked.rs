//! `goals.db` held with BEGIN IMMEDIATE by a second connection, for less and for more than the
//! busy timeout of 5000 ms, against what the original does
//! (`fixtures/sb-app/W12-BACK1/locked.ts`).

#![allow(clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sb_contracts::goals::types::{GoalStatus, GoalTree};
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate, StorageError};
use sb_js::json::{self, Object, Value};
use sb_replay::{Outcome, TempDir};
use sb_sqlite::{Connection, Db, DbError};
use support::kit::{goal, goal_tree};

fn tree(root: &str) -> GoalTree {
    let child = format!("{root}-a");
    let mut tree = goal_tree(
        root,
        &format!("Tree {root}"),
        vec![
            goal(
                root,
                None,
                &format!("Task {root}"),
                0.0,
                GoalStatus::Pending,
            ),
            goal(
                &child,
                Some(root),
                &format!("Task {child}"),
                1.0,
                GoalStatus::Pending,
            ),
        ],
    );
    tree.session_id = "s".to_owned();
    tree
}

fn act(store: &GoalStorage, name: &str) -> Result<(), StorageError> {
    match name {
        "save" => store.upsert_tree(&tree("new"), Some("executing")),
        "update" => {
            let update = NodeUpdate {
                result: Some("done".into()),
                ..NodeUpdate::default()
            };
            store.update_node_status("old-a", "completed", update)
        }
        _ => {
            assert!(store.get_tree("old")?.is_some(), "the tree is gone");
            Ok(())
        }
    }
}

fn rows(file: &str) -> Value {
    let db = sb_sqlite::open_existing_database(file, true).unwrap();
    let table = |sql: &str| {
        let rows = sb_sqlite::all(&db, sql, &[]).unwrap();
        let rows = rows
            .iter()
            .map(|r| Value::from(r.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>()));
        Value::from(rows.collect::<Vec<_>>())
    };
    Value::from(vec![
        table("SELECT root_id, status FROM goal_trees ORDER BY root_id"),
        table("SELECT id, status FROM goal_nodes ORDER BY id"),
    ])
}

/// Holds the write lock on a thread of its own for `ms`, or until told when `ms` is 0. The
/// returned call lets go and waits for it.
fn holder(file: &str, ms: u64) -> impl FnOnce() {
    let (held, is_held) = mpsc::channel();
    let (let_go, asked) = mpsc::channel::<()>();
    let file = file.to_owned();
    let thread = std::thread::spawn(move || {
        let db = Connection::open(&file).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        held.send(()).unwrap();
        if ms > 0 {
            std::thread::sleep(Duration::from_millis(ms));
        } else {
            let _ = asked.recv();
        }
        db.execute_batch("COMMIT").unwrap();
    });
    is_held.recv().unwrap();
    move || {
        drop(let_go);
        thread.join().unwrap();
    }
}

#[test]
fn a_locked_goals_database_is_waited_for_and_refused_as_by_the_original() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W12-BACK1/locked.json");
    let cases = sb_replay::load(&fixture).unwrap();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let Outcome::Ok(expected) = case.expect else {
            panic!("{}: recorded as thrown", case.name);
        };
        let text = |name: &str| case.input.get(name).and_then(Value::as_str).unwrap();
        let name = text("act").to_string_lossy();
        let Some(Value::Number(ms)) = case.input.get("ms") else {
            panic!("no ms");
        };

        let temp = TempDir::new().unwrap();
        let home = temp.path().to_string();
        let file = format!("{home}/goals.db");
        let db = Db::spawn().unwrap();
        let mut store = GoalStorage::new(db, file.clone()).with_strada_home(home);
        store.initialize().unwrap();
        store.upsert_tree(&tree("old"), Some("executing")).unwrap();

        let release = holder(&file, *ms as u64);
        let started = Instant::now();
        let outcome = act(&store, &name);
        let waited = started.elapsed() >= Duration::from_millis(4_900);
        release();
        let error = match outcome {
            Ok(()) => Value::Null,
            Err(StorageError::Db(e)) => {
                let mut error = Object::new();
                // better-sqlite3's name for a failure of SQLite itself, and its code.
                let DbError::Sqlite { code, message } = &e else {
                    panic!("{}: {e:?}", case.name);
                };
                error.insert("name", "SqliteError");
                error.insert("message", message.as_str());
                error.insert("code", code.as_str());
                Value::Object(error)
            }
            Err(other) => panic!("{}: {other:?}", case.name),
        };
        let after = rows(&file);
        act(&store, &name).unwrap();
        let mut got = Object::new();
        got.insert("error", error);
        got.insert("waitedThroughTimeout", Value::Bool(waited));
        got.insert("after", after);
        got.insert("again", rows(&file));
        assert_eq!(
            json::stringify(&Value::Object(got)).unwrap(),
            json::stringify(&expected).unwrap(),
            "{}",
            case.name
        );
    }
}
