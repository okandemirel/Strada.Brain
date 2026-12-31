//! The task stage's start-up recovery against what the original left of the same task
//! databases (`fixtures/sb-app/W10-BOOT3/record-recovery.ts`).

#![allow(clippy::unwrap_used)]

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::path::Path;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::TaskRuntimeStageDeps;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::logger::create_logger_with_console;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::{Outcome, TempDir};
use sb_sqlite::Db;
use stage::{Boot, boot};

const INSERT: &str = "INSERT INTO tasks (id, chat_id, channel_type, title, status, prompt, error, \
    origin, parent_id, created_at, updated_at) VALUES (?, 'chat-1', 'invented', \
    'An invented task', ?, 'do it', ?, ?, ?, ?, ?)";

fn seed(path: &str, seeds: &[Value]) {
    let db = Db::spawn().unwrap();
    TaskStorage::new(db.clone(), path.to_owned())
        .initialize()
        .unwrap();
    let handle = db.open(path).unwrap();
    let now = sb_rt::date_now();
    let rows: Vec<Vec<Value>> = seeds
        .iter()
        .map(|seed| {
            let member = |key: &str| seed.get(key).cloned().unwrap();
            let age = member("age").as_number().unwrap();
            vec![
                member("id"),
                member("status"),
                member("error"),
                member("origin"),
                member("parent"),
                Value::Number(now - age),
                Value::Number(now - age),
            ]
        })
        .collect();
    db.with(&handle, move |c| {
        for row in &rows {
            sb_sqlite::run(c, INSERT, row)?;
        }
        Ok(())
    })
    .unwrap();
}

fn rows(path: &str) -> Value {
    let db = Db::spawn().unwrap();
    let handle = db.open(path).unwrap();
    let found = db
        .with(&handle, |c| {
            sb_sqlite::all(c, "SELECT id, status, error FROM tasks ORDER BY id", &[])
        })
        .unwrap();
    Value::Array(found.into_iter().map(Value::Object).collect())
}

#[test]
fn start_up_recovery_leaves_the_tasks_as_the_original_does() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-app/W10-BOOT3/recovery.json");
    let logs = TempDir::new().unwrap();
    let log_file = format!("{}/process.log", logs.path());
    let process =
        create_logger_with_console("debug", &log_file, Box::new(std::io::sink())).unwrap();
    let mut seen = 0;
    sb_replay::assert_replay(&fixture, |case| {
        let seeds = case
            .input
            .get("seeds")
            .and_then(Value::as_array)
            .unwrap()
            .to_vec();
        let path: Rc<std::cell::RefCell<String>> = Rc::default();
        let used = path.clone();
        let left = w10_boot3_support::run(async move {
            let deps = TaskRuntimeStageDeps {
                create_task_storage: Some(Box::new(move |path| {
                    used.borrow_mut().clone_from(&path.to_owned());
                    std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
                    seed(path, &seeds);
                    Rc::new(TaskStorage::new(Db::spawn().unwrap(), path.to_owned()))
                })),
                ..TaskRuntimeStageDeps::default()
            };
            let booted = boot(Boot {
                deps,
                ..Boot::default()
            })
            .await;
            let left = rows(&path.borrow());
            booted.close().await;
            left
        });
        let entries = process.ring_buffer();
        let lines = entries[seen..]
            .iter()
            .map(|e| format!("{} {}", e.level.name(), e.message.to_string_lossy()))
            .filter(|line| {
                ["recover", "Recover", "retired", "Prun"]
                    .iter()
                    .any(|word| line.contains(word))
            })
            .map(|line| Value::String(JsString::from(line.as_str())))
            .collect();
        seen = entries.len();
        let mut out = Object::new();
        out.insert("rows", left);
        out.insert("lines", Value::Array(lines));
        Outcome::ok(Value::Object(out))
    });
}
