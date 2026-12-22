//! Sessions recorded from `src/tasks/task-checkpoint-store.ts`
//! (`rust/fixtures/sb-records/record-checkpoint.ts`): the same calls on the same database give
//! the same answers, errors, rows, bytes and schema.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use common::{TempDir, dump, fixture, ready};
use sb_js::JsString;
use sb_js::json::Value;
use sb_records::checkpoint_store::{Checkpoint, TaskCheckpointStore};
use sb_replay::{Outcome, assert_replay, object, to_number};
use sb_sqlite::{Db, DbError};

/// An input as the recording script held it: `{"$js": ...}` back to its value.
fn decode(value: &Value) -> Value {
    match value {
        Value::Object(o) if o.get("$js").is_some() => match o.get("$js").and_then(Value::as_str) {
            Some(s) if *s == "undefined" => Value::Undefined,
            _ => Value::Number(to_number(value)),
        },
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), decode(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(decode).collect()),
        other => other.clone(),
    }
}

struct Session {
    root: TempDir,
    file: String,
    store: TaskCheckpointStore,
}

impl Session {
    fn new(db: &Db, relative: &str, from_legacy: bool) -> Self {
        let root = TempDir::new();
        std::fs::create_dir(root.join("home")).unwrap();
        let file = root.join(relative);
        if from_legacy {
            std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
            std::fs::copy(fixture("legacy.db"), &file).unwrap();
        }
        let store =
            TaskCheckpointStore::new(db.clone(), &*file).with_strada_home(root.join("home"));
        Session { root, file, store }
    }

    fn step(&mut self, op: &str, args: &[Value]) -> Result<Value, DbError> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Undefined);
        let text = |i: usize| arg(i).as_str().cloned().unwrap();
        let optional = |i: usize| arg(i).as_str().cloned();
        let utf8 = |i: usize| text(i).to_utf8().unwrap();
        let loaded = |found: Option<Checkpoint>| {
            found.map_or(Value::Null, |c| Value::Object(c.into_object()))
        };
        let done = |()| Value::Undefined;
        match op {
            "init" => self.store.initialize().map(done),
            "close" => self.store.close().map(done),
            "save" => {
                let checkpoint = Checkpoint::from_object(arg(0).as_object().unwrap().clone());
                ready(self.store.save(&checkpoint)).map(done)
            }
            "loadLatest" => {
                let user: Option<JsString> = optional(1);
                ready(self.store.load_latest(&text(0), user.as_ref())).map(loaded)
            }
            "loadLatestForUser" => {
                ready(self.store.load_latest_for_user(&text(0), &text(1))).map(loaded)
            }
            "loadByTaskId" => ready(self.store.load_by_task_id(&text(0))).map(loaded),
            "loadByTaskIdSync" => self.store.load_by_task_id_sync(&text(0)).map(loaded),
            "clear" => ready(self.store.clear(&text(0))).map(done),
            "listRecent" => {
                // `null` binds as NULL, which is what SQLite makes of a NaN.
                let limit = match arg(1) {
                    Value::Undefined => None,
                    Value::Number(n) => Some(n),
                    _ => Some(f64::NAN),
                };
                let user = optional(2);
                ready(self.store.list_recent(&text(0), limit, user.as_ref()))
                    .map(|found| Value::Array(found.into_iter().map(|c| loaded(Some(c))).collect()))
            }
            "sql" => {
                let connection = sb_sqlite::open_database(&self.file)?;
                sb_sqlite::exec(&connection, &utf8(0)).map(done)
            }
            "dump" => Ok(dump(&self.file)),
            "exists" => Ok(Path::new(&self.root.join(&utf8(0))).exists().into()),
            "lock" => {
                let lock = self.root.join("home/maintenance.lock");
                if arg(0) == Value::Null {
                    let _ = std::fs::remove_file(lock);
                } else {
                    let content = utf8(0).replace("$PID", &std::process::id().to_string());
                    std::fs::write(lock, content).unwrap();
                }
                Ok(Value::Undefined)
            }
            "file" => {
                let file = self.root.join(&utf8(0));
                std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
                std::fs::write(file, utf8(1)).unwrap();
                Ok(Value::Undefined)
            }
            "dir" => {
                std::fs::create_dir_all(self.root.join(&utf8(0))).unwrap();
                Ok(Value::Undefined)
            }
            other => panic!("unknown step {other}"),
        }
    }

    fn clean(&self, message: &str) -> String {
        message
            .replace(self.root.path(), "$T")
            .replace(&format!("pid {}", std::process::id()), "pid $PID")
    }
}

fn session(db: &Db, input: &Value) -> Value {
    let input = input.as_array().unwrap();
    let relative = input[0].as_str().unwrap().to_utf8().unwrap();
    let from_legacy = input[1] != Value::Null;
    let mut session = Session::new(db, &relative, from_legacy);
    let mut results = Vec::new();
    for step in input[2].as_array().unwrap() {
        let step = step.as_array().unwrap();
        let op = step[0].as_str().unwrap().to_utf8().unwrap();
        let args: Vec<Value> = step[1..].iter().map(decode).collect();
        results.push(match session.step(&op, &args) {
            Ok(value) => object([("ok", value)]),
            Err(e) => object([(
                "err",
                object([
                    ("name", e.name().into()),
                    ("message", session.clean(e.message()).into()),
                    ("code", e.code().map_or(Value::Null, Value::from)),
                ]),
            )]),
        });
    }
    session.store.close().unwrap();
    Value::Array(results)
}

#[test]
fn sessions_recorded_from_the_original_replay_equal() {
    let db = Db::spawn().unwrap();
    let report = assert_replay(&fixture("checkpoint.json"), |case| {
        Outcome::Ok(session(&db, &case.input))
    });
    assert!(report.total >= 400, "{report}");
}
