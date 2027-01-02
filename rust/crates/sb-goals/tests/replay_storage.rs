//! The goal store against what the original recorded: each call's answer, then the whole file.
//! `SB_GOALS_KEEP=<dir>` leaves the databases in `<dir>` for a read by the original.

#![allow(clippy::unwrap_used)]

mod support;

use std::collections::HashSet;

use sb_contracts::goals::types::GoalTree;
use sb_goals::goals::goal_storage::{GoalStorage, NodeUpdate, StorageError};
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome, TempDir, assert_replay};
use sb_sqlite::Db;
use support::*;

/// A time as the recorder writes it: an offset from the scenario's base when near it.
fn offset(value: f64, base: f64) -> Value {
    number(if (value - base).abs() < 1e10 {
        value - base
    } else {
        value
    })
}

fn moved(value: &Value, base: f64) -> Value {
    match value {
        Value::Number(n) => offset(*n, base),
        other => other.clone(),
    }
}

fn shown(tree: &GoalTree, base: f64) -> Value {
    let time = |t: Option<f64>| t.map_or(Value::Null, |t| offset(t, base));
    let count = |n: Option<f64>| n.map_or(Value::Null, number);
    record(vec![
        ("rootId", string(tree.root_id.as_str())),
        ("sessionId", string(tree.session_id.as_str())),
        ("task", string(tree.task_description.clone())),
        ("createdAt", offset(tree.created_at, base)),
        (
            "planSummary",
            or_null(tree.plan_summary.clone(), Value::String),
        ),
        (
            "nodes",
            array(tree.nodes.iter(), |(key, n)| {
                record(vec![
                    ("key", string(key.as_str())),
                    ("id", string(n.id.as_str())),
                    ("parentId", or_null(n.parent_id.as_deref(), string)),
                    ("task", string(n.task.clone())),
                    (
                        "dependsOn",
                        array(n.depends_on.iter(), |d| string(d.as_str())),
                    ),
                    ("depth", number(n.depth)),
                    ("status", n.status.as_str().into()),
                    ("result", or_null(n.result.clone(), Value::String)),
                    ("error", or_null(n.error.clone(), Value::String)),
                    ("createdAt", offset(n.created_at, base)),
                    ("updatedAt", offset(n.updated_at, base)),
                    ("startedAt", time(n.started_at)),
                    ("completedAt", time(n.completed_at)),
                    ("retryCount", count(n.retry_count)),
                    ("redecompositionCount", count(n.redecomposition_count)),
                    (
                        "reviewStatus",
                        or_null(n.review_status.as_ref(), |s| s.as_str().into()),
                    ),
                    ("reviewIterations", count(n.review_iterations)),
                ])
            }),
        ),
    ])
}

fn dump(db: &Db, path: &str, base: f64) -> Value {
    let handle = db.open(path).unwrap();
    let dumped = db
        .with(&handle, move |c| {
            let schema = sb_sqlite::all(
                c,
                "SELECT type, name, sql FROM sqlite_master ORDER BY type, name",
                &[],
            )?;
            let rows = |table: &str| -> Result<Value, sb_sqlite::DbError> {
                let columns: Vec<String> = sb_sqlite::pragma(c, &format!("table_info({table})"))?
                    .iter()
                    .filter_map(|row| row.get("name").and_then(Value::as_str))
                    .map(|name| name.to_string_lossy())
                    .collect();
                if columns.is_empty() {
                    return Ok(Value::Array(Vec::new()));
                }
                let select: Vec<String> = columns
                    .iter()
                    .map(|c| format!("typeof({c}), {c}"))
                    .collect();
                let sql = format!("SELECT {} FROM {table} ORDER BY rowid", select.join(", "));
                Ok(array(sb_sqlite::all(c, &sql, &[])?, |row: Object| {
                    Value::Array(row.iter().map(|(_, v)| moved(v, base)).collect())
                }))
            };
            let journal = sb_sqlite::pragma(c, "journal_mode")?;
            Ok::<_, sb_sqlite::DbError>(record(vec![
                ("schema", array(schema, Value::Object)),
                ("journal", journal[0].get("journal_mode").cloned().unwrap()),
                ("trees", rows("goal_trees")?),
                ("nodes", rows("goal_nodes")?),
            ]))
        })
        .unwrap();
    db.close(&handle).unwrap();
    dumped
}

fn failed(error: StorageError) -> Value {
    let name = match &error {
        StorageError::Db(e) => e.name(),
        StorageError::Js(e) => return thrown_js(e.clone()),
        _ => "Error",
    };
    record(vec![(
        "err",
        record(vec![
            ("name", name.into()),
            ("message", error.to_string().as_str().into()),
        ]),
    )])
}

fn thrown_js(error: sb_js::JsError) -> Value {
    record(vec![(
        "err",
        record(vec![
            ("name", format!("{:?}", error.kind).as_str().into()),
            ("message", error.message.as_str().into()),
        ]),
    )])
}

fn step(store: &mut GoalStorage, op: &Value, base: f64) -> Result<Value, StorageError> {
    let trees = |found: Vec<GoalTree>| array(found.iter(), |t| shown(t, base));
    let kind = text(op, "kind");
    Ok(match kind.as_str() {
        "init" => store.initialize().map(|()| Value::Null)?,
        "close" => store.close().map(|()| Value::Null)?,
        "upsert" => {
            let status = opt_text(op, "status");
            store.upsert_tree(&tree(get(op, "tree").unwrap(), base), status.as_deref())?;
            Value::Null
        }
        "get" => or_null(store.get_tree(&text(op, "root"))?, |t| shown(&t, base)),
        "getStatus" => or_null(store.get_tree_status(&text(op, "root"))?, Value::String),
        "update" => {
            let update = NodeUpdate {
                result: opt_js(op, "result"),
                error: opt_js(op, "error"),
                retry_count: opt_num(op, "retry"),
                redecomposition_count: opt_num(op, "redecomposition"),
                review_status: opt_js(op, "review"),
                review_iterations: opt_num(op, "iterations"),
            };
            store.update_node_status(&text(op, "node"), &text(op, "status"), update)?;
            Value::Null
        }
        "bySession" => trees(store.get_trees_by_session(&text(op, "session"))?),
        "delete" => store.delete_tree(&text(op, "root")).map(|()| Value::Null)?,
        "interrupted" => trees(store.get_interrupted_trees()?),
        "treeStatus" => {
            store.update_tree_status(&text(op, "root"), &text(op, "status"))?;
            Value::Null
        }
        "pruneOld" => number(store.prune_old_trees(opt_num(op, "maxAge"))? as f64),
        "pruneStale" => {
            let keep: HashSet<String> = list(op, "keep")
                .iter()
                .map(|k| k.as_str().unwrap().to_string_lossy())
                .collect();
            let now = opt_num(op, "now").map(|now| base + now);
            number(store.prune_stale_active_trees(num(op, "maxAge"), &keep, now)? as f64)
        }
        other => panic!("unknown operation {other}"),
    })
}

/// Reads the database file the original wrote.
fn read(input: &Value, dir: &std::path::Path) -> Outcome {
    let hex = text(input, "file");
    let bytes: Vec<u8> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect();
    let path = dir.join("from-the-original.db");
    std::fs::write(&path, bytes).unwrap();
    let mut store = GoalStorage::new(Db::spawn().unwrap(), path.to_string_lossy().into_owned())
        .with_strada_home(dir.to_string_lossy().into_owned());
    store.initialize().unwrap();
    let base = 1_790_000_000_000.0;
    let trees = |found: Vec<GoalTree>| array(found.iter(), |t| shown(t, base));
    let out = record(vec![
        ("session", trees(store.get_trees_by_session("s1").unwrap())),
        ("interrupted", trees(store.get_interrupted_trees().unwrap())),
    ]);
    store.close().unwrap();
    Outcome::ok(out)
}

async fn scenario(name: String, input: Value, dir: std::path::PathBuf) -> Outcome {
    let db = Db::spawn().unwrap();
    let path = dir
        .join(format!("{}.db", name.replace(' ', "-")))
        .to_string_lossy()
        .into_owned();
    let preload: Vec<String> = list(&input, "preload")
        .iter()
        .map(|s| s.as_str().unwrap().to_string_lossy())
        .collect();
    if !preload.is_empty() {
        let handle = db.open(&path).unwrap();
        db.with(&handle, move |c| {
            preload.iter().try_for_each(|sql| sb_sqlite::exec(c, sql))
        })
        .unwrap();
        db.close(&handle).unwrap();
    }
    sb_rt::use_virtual_time();
    let base = sb_rt::date_now();
    let mut store = GoalStorage::new(db.clone(), path.clone())
        .with_strada_home(dir.to_string_lossy().into_owned());
    let init = record(vec![("kind", "init".into()), ("at", number(0.0))]);
    let mut steps = Vec::new();
    for op in std::iter::once(&init).chain(list(&input, "ops")) {
        let ahead = base + num(op, "at") - sb_rt::date_now();
        sb_rt::pass_virtual_time(ahead.max(0.0) as u64);
        steps.push(match step(&mut store, op, base) {
            Ok(out) => record(vec![("ok", out)]),
            Err(error) => failed(error),
        });
    }
    store.close().unwrap();
    Outcome::ok(record(vec![
        ("steps", Value::Array(steps)),
        ("file", dump(&db, &path, base)),
    ]))
}

#[test]
fn storage_replays() {
    let temp = TempDir::new().unwrap();
    let dir = std::env::var_os("SB_GOALS_KEEP")
        .map_or_else(|| temp.path().into(), std::path::PathBuf::from);
    for (file, part) in [
        ("storage.json", "main"),
        ("storage-heldout.json", "heldout"),
    ] {
        let dir = dir.join(part);
        std::fs::create_dir_all(&dir).unwrap();
        assert_replay(&fixture(file), |case: &Case| {
            if case.op == "read" {
                return read(&case.input, &dir);
            }
            sb_rt::run(scenario(case.name.clone(), case.input.clone(), dir.clone())).unwrap()
        });
    }
}
