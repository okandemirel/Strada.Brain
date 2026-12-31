//! The port's checkpoint store and the original's, each killed at the same statement of a save,
//! and each then reading what either left (`sb_replay::shadow`). With no harness: the test
//! binary is also the port's side, run as a process of its own. Needs `node` and the
//! repository's `node_modules`.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::BufRead;

use common::{dump, ready};
use sb_js::json::{self, Object, Value};
use sb_records::checkpoint_store::{Checkpoint, TaskCheckpointStore};
use sb_replay::object;
use sb_replay::shadow::{Bench, Crash, Input, Matrix, Seed, Side};
use sb_sqlite::Db;

/// Set in a process that is to be the port's side.
const ROLE: &str = "SB_CRASH_ROLE";

/// What `fixtures/sb-records/driver.ts` does for the operations used here. `PLANT` makes it
/// wrong on purpose: `stage` writes another stage, `forget` finds nothing when asked.
fn port_side() {
    sb_sqlite::on_statement(sb_replay::crash::sql_point);
    let plant = std::env::var("PLANT").unwrap_or_default();
    let db = Db::spawn().unwrap();
    let mut store = None;
    for line in std::io::stdin().lock().lines() {
        let request = json::parse(&line.unwrap()).unwrap();
        let words = request.as_array().unwrap();
        let operation = words[0].as_str().unwrap().to_string_lossy();
        let reply = match operation.as_str() {
            "init" => {
                let path = words[1].as_str().unwrap().to_string_lossy();
                let mut opened = TaskCheckpointStore::new(db.clone(), path);
                opened.initialize().unwrap();
                store = Some(opened);
                Value::Null
            }
            "save" => {
                for checkpoint in words[1].as_array().unwrap() {
                    let mut fields: Object = checkpoint.as_object().unwrap().clone();
                    if plant == "stage" {
                        fields.insert("stage", "other");
                    }
                    ready(
                        store
                            .as_ref()
                            .unwrap()
                            .save(&Checkpoint::from_object(fields)),
                    )
                    .unwrap();
                }
                Value::Null
            }
            "load" => {
                let task = words[1].as_str().unwrap();
                let found = ready(store.as_ref().unwrap().load_by_task_id(task)).unwrap();
                found
                    .filter(|_| plant != "forget")
                    .map_or(Value::Null, |c| Value::Object(c.into_object()))
            }
            other => panic!("an operation the port's side does not have: {other}"),
        };
        println!("{}", json::stringify(&object([("ok", reply)])).unwrap());
    }
}

fn port(plant: &str) -> Side {
    Side::new(std::env::current_exe().unwrap())
        .env(ROLE, "driver")
        .env("PLANT", plant)
}

/// Both sides killed at `point`, then both reading both rows.
fn matrix(plant: &str, point: &str, nth: u32) -> Matrix {
    let bench = Bench::new()
        .unwrap()
        .with_databases(Box::new(|file| Ok(dump(file))));
    let file = format!("{}/home/.strada/task-checkpoints.db", bench.root());
    // As JSON, which a Windows path needs: its `\` starts an escape.
    let init = format!(
        "[\"init\",{}]\n",
        json::stringify(&Value::from(file)).unwrap()
    );
    let save = |task: &str| {
        format!(
            "[\"save\",[{{\"taskId\":\"{task}\",\"chatId\":\"chat-1\",\"timestamp\":1780000000000,\
             \"stage\":\"manual_pause\",\"lastUserMessage\":\"é {task}\",\"touchedFiles\":[\"a.cs\"]}}]]\n"
        )
    };
    let told = |lines: String| Input {
        stdin: lines.into_bytes(),
        files: vec![("home/.strada".to_owned(), Seed::Dir)],
        ..Input::default()
    };
    let writes = told(format!("{init}{}{}", save("first"), save("second")));
    let reads = told(format!(
        "{init}[\"load\",\"first\"]\n[\"load\",\"second\"]\n"
    ));
    let original = Side::original("rust/fixtures/sb-records/driver.ts");
    bench
        .matrix(
            &original,
            &port(plant),
            &writes,
            &Crash::at(point, nth),
            &reads,
        )
        .unwrap()
}

/// How many of the two rows the original finds after its own crash.
fn found(matrix: &Matrix) -> usize {
    let said = String::from_utf8_lossy(&matrix.recovery.stdout);
    said.matches("\"stage\":\"manual_pause\"").count()
}

fn both_sides_leave_and_recover_the_same_at_each_point() {
    let points = [
        (
            "before sql CREATE TABLE IF NOT EXISTS task_checkpoints",
            1,
            0,
        ),
        (
            "before sql CREATE INDEX IF NOT EXISTS idx_checkpoints_chat_user_ts",
            1,
            0,
        ),
        ("before sql INSERT INTO task_checkpoints", 1, 0),
        ("after sql INSERT INTO task_checkpoints", 1, 1),
        ("before sql INSERT INTO task_checkpoints", 2, 1),
        ("after sql INSERT INTO task_checkpoints", 2, 2),
    ];
    for (point, nth, rows) in points {
        let matrix = matrix("", point, nth);
        assert_eq!(matrix.at_crash, [], "{point} #{nth}");
        assert_eq!(matrix.recovered, [], "{point} #{nth}");
        // Not an empty agreement: killed there, with that much written.
        assert_eq!(matrix.crashed.exit.signal, Some(9), "{point} #{nth}");
        assert_eq!(found(&matrix), rows, "{point} #{nth}");
        // A statement by itself is the same point to both, to the letter.
        let first = matrix.crashed.stopped_at.clone().unwrap();
        assert!(first.starts_with(point), "{first}");
        assert_eq!(matrix.stopped_at, [first.as_str(); 3], "{point} #{nth}");
    }
}

fn a_row_the_port_writes_otherwise_is_reported() {
    let matrix = matrix("stage", "after sql INSERT INTO task_checkpoints", 1);
    let named = |part: &str| matrix.at_crash.iter().any(|d| d.path.contains(part));
    assert!(
        named(
            "crash of the port: database home/.strada/task-checkpoints.db tables.task_checkpoints.rows[0]."
        ),
        "{:?}",
        matrix.at_crash
    );
    // The original reads the port's row and shows the other stage.
    let path = "the original after a crash of the port: stdout";
    assert!(
        matrix.recovered.iter().any(|d| d.path == path),
        "{:?}",
        matrix.recovered
    );
}

fn a_recovery_the_port_gets_wrong_is_reported() {
    let matrix = matrix("forget", "after sql INSERT INTO task_checkpoints", 2);
    // What it leaves is right; only its own reading is not.
    assert_eq!(matrix.at_crash, []);
    let paths: Vec<&str> = matrix.recovered.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "the port after a crash of the original: stdout",
            "the port after a crash of the port: stdout",
        ]
    );
}

/// The one thing of a harness `cargo test` needs: the names, and a filter.
fn main() {
    if std::env::var_os(ROLE).is_some() {
        port_side();
        return;
    }
    let tests: [(&str, fn()); 3] = [
        (
            "both_sides_leave_and_recover_the_same_at_each_point",
            both_sides_leave_and_recover_the_same_at_each_point,
        ),
        (
            "a_row_the_port_writes_otherwise_is_reported",
            a_row_the_port_writes_otherwise_is_reported,
        ),
        (
            "a_recovery_the_port_gets_wrong_is_reported",
            a_recovery_the_port_gets_wrong_is_reported,
        ),
    ];
    let args: Vec<String> = std::env::args().skip(1).collect();
    let filter = args.iter().find(|a| !a.starts_with('-'));
    for (name, test) in tests {
        if args.iter().any(|a| a == "--list") {
            println!("{name}: test");
        } else if filter.is_none_or(|f| name.contains(f.as_str())) {
            test();
            println!("test {name} ... ok");
        }
    }
}
