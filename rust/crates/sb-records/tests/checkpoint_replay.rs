//! Sessions recorded from `src/tasks/task-checkpoint-store.ts`
//! (`rust/fixtures/sb-records/record-checkpoint.ts`): the same calls on the same database give
//! the same answers, errors, rows, bytes and schema.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;

use common::{TempDir, dump, fixture, ready};
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, len16, slice16};
use sb_records::checkpoint_store::{Checkpoint, CheckpointStage, TaskCheckpointStore};
use sb_replay::{Outcome, load_here, object, replay, to_number};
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

/// A call that has been made and not waited for.
type Started = Box<dyn FnOnce() -> Result<Value, DbError>>;

fn started<T: 'static>(
    future: impl Future<Output = Result<T, DbError>> + 'static,
    value: fn(T) -> Value,
) -> Started {
    Box::new(move || ready(future).map(value))
}

/// The value `depth` containers deep that the recording script builds.
fn nest(shape: &str, depth: usize) -> Value {
    (0..depth).fold("leaf".into(), |inner, i| {
        if shape == "array" || (shape == "mixed" && i % 2 == 1) {
            Value::Array(vec![inner])
        } else {
            Value::Object([("a", inner)].into_iter().collect())
        }
    })
}

/// What is compared of a checkpoint too deep to write into a case.
fn summary(found: Option<Checkpoint>) -> Value {
    let Some(found) = found else {
        return Value::Null;
    };
    let text = json::stringify(&Value::Object(found.into_object())).unwrap();
    Value::Array(vec![
        Value::Number(len16(&text) as f64),
        slice16(&text, 0, Some(250)).into_owned().into(),
        slice16(&text, -120, None).into_owned().into(),
    ])
}

fn loaded(found: Option<Checkpoint>) -> Value {
    found.map_or(Value::Null, |c| Value::Object(c.into_object()))
}

fn listed(found: Vec<Checkpoint>) -> Value {
    Value::Array(found.into_iter().map(|c| loaded(Some(c))).collect())
}

fn done(_: ()) -> Value {
    Value::Undefined
}

/// `{ taskId: "task_1", ...over, [field]: nest }`, as the recording script's `cp` makes it.
fn deep_checkpoint(args: &[Value]) -> Checkpoint {
    let mut checkpoint = Checkpoint::new(
        "task_1",
        "chat-1",
        1_780_000_000_000.0,
        CheckpointStage::BudgetExceeded,
        "please finish the task",
        Vec::new(),
    );
    for (key, value) in args[0].as_object().unwrap().iter() {
        checkpoint.set(&key.to_string_lossy(), value.clone());
    }
    let field = args[1].as_str().unwrap().to_utf8().unwrap();
    let shape = args[2].as_str().unwrap().to_utf8().unwrap();
    let deep = nest(&shape, args[3].as_number().unwrap() as usize);
    match field.as_str() {
        "args" => {
            let inner: Object = [("v", deep)].into_iter().collect();
            let call: Object = [("toolName", "t".into()), ("args", Value::Object(inner))]
                .into_iter()
                .collect();
            checkpoint.set("lastToolCall", call);
        }
        "touchedFiles" => {
            checkpoint.set("touchedFiles", Value::Array(vec![deep]));
        }
        field => {
            checkpoint.set(field, deep);
        }
    }
    checkpoint
}

struct Session {
    root: TempDir,
    file: String,
    store: TaskCheckpointStore,
    started: HashMap<String, Started>,
}

impl Session {
    fn new(db: &Db, relative: &str, from: Option<&str>) -> Self {
        let root = TempDir::new();
        std::fs::create_dir(root.join("home")).unwrap();
        let file = match from {
            Some("verbatim") => relative.to_owned(),
            _ => root.join(relative),
        };
        if from == Some("legacy") {
            std::fs::create_dir_all(Path::new(&file).parent().unwrap()).unwrap();
            std::fs::copy(fixture("legacy.db"), &file).unwrap();
        }
        let store =
            TaskCheckpointStore::new(db.clone(), &*file).with_strada_home(root.join("home"));
        Session {
            root,
            file,
            store,
            started: HashMap::new(),
        }
    }

    /// Makes one of the store's `async` calls; `None` for any other step.
    fn call(&mut self, op: &str, args: &[Value]) -> Option<Started> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Undefined);
        let text = |i: usize| arg(i).as_str().cloned().unwrap();
        let optional = |i: usize| arg(i).as_str().cloned();
        Some(match op {
            "save" => {
                let checkpoint = Checkpoint::from_object(arg(0).as_object().unwrap().clone());
                started(self.store.save(&checkpoint), done)
            }
            "saveDeep" => started(self.store.save(&deep_checkpoint(args)), done),
            "loadLatest" => {
                let user: Option<JsString> = optional(1);
                started(self.store.load_latest(&text(0), user.as_ref()), loaded)
            }
            "loadLatestForUser" => {
                started(self.store.load_latest_for_user(&text(0), &text(1)), loaded)
            }
            "loadByTaskId" => started(self.store.load_by_task_id(&text(0)), loaded),
            "loadShape" => started(self.store.load_by_task_id(&text(0)), summary),
            "clear" => started(self.store.clear(&text(0)), done),
            "clearRun" => started(self.store.clear_run(&text(0)), done),
            "listRecent" => {
                // `null` binds as NULL, which is what SQLite makes of a NaN.
                let limit = match arg(1) {
                    Value::Undefined => None,
                    Value::Number(n) => Some(n),
                    _ => Some(f64::NAN),
                };
                let user = optional(2);
                started(
                    self.store.list_recent(&text(0), limit, user.as_ref()),
                    listed,
                )
            }
            "listShape" => started(self.store.list_recent(&text(0), None, None), |found| {
                Value::Array(found.into_iter().map(|c| summary(Some(c))).collect())
            }),
            _ => return None,
        })
    }

    fn step(&mut self, op: &str, args: &[Value]) -> Result<Value, DbError> {
        if let Some(call) = self.call(op, args) {
            return call();
        }
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Undefined);
        let text = |i: usize| arg(i).as_str().cloned().unwrap();
        let utf8 = |i: usize| text(i).to_utf8().unwrap();
        match op {
            "init" => self.store.initialize().map(done),
            "close" => self.store.close().map(done),
            "loadByTaskIdSync" => self.store.load_by_task_id_sync(&text(0)).map(loaded),
            "start" => {
                let call = self.call(&utf8(1), &args[2..]).unwrap();
                self.started.insert(utf8(0), call);
                Ok(Value::Undefined)
            }
            "await" => self.started.remove(&utf8(0)).unwrap()(),
            "rowDeep" => {
                let shape = utf8(1);
                let depth = arg(2).as_number().unwrap() as usize;
                let payload: Object = [("x", nest(&shape, depth))].into_iter().collect();
                let payload = json::stringify(&Value::Object(payload)).unwrap();
                let connection = sb_sqlite::open_database(&self.file)?;
                sb_sqlite::run(
                    &connection,
                    "INSERT INTO task_checkpoints (task_id, chat_id, timestamp, stage, payload, user_id) \
                     VALUES (?, 'chat-1', 5, 'manual_pause', ?, NULL)",
                    &[arg(0), payload.into()],
                )?;
                Ok(Value::Undefined)
            }
            "stored" => {
                let connection = sb_sqlite::open_database(&self.file)?;
                let row = sb_sqlite::get(
                    &connection,
                    "SELECT length(payload) AS length, substr(payload, 1, 250) AS head, \
                     substr(payload, -120) AS tail FROM task_checkpoints WHERE task_id = ?",
                    &[arg(0)],
                )?;
                Ok(row.map_or(Value::Undefined, Value::Object))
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
        let out = message
            .replace(self.root.path(), "$T")
            .replace(&format!("pid {}", std::process::id()), "pid $PID");
        // The original's `path.join` gives `\` on Windows; the recording's is `/`.
        if cfg!(windows) {
            out.replace("$T\\home\\maintenance.lock", "$T/home/maintenance.lock")
        } else {
            out
        }
    }
}

fn session(db: &Db, input: &Value) -> Value {
    let input = input.as_array().unwrap();
    let relative = input[0].as_str().unwrap().to_utf8().unwrap();
    let from = input[1].as_str().map(|s| s.to_string_lossy());
    let mut session = Session::new(db, &relative, from.as_deref());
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
    let path = fixture("checkpoint.json");
    let mut cases = load_here(&path).unwrap();
    if cfg!(windows) {
        // The recording is a Unix one. SQLite's Windows layer refuses a directory with
        // `SQLITE_CANTOPEN_ISDIR`, and Windows drops the trailing space of a file name.
        cases.retain(|case| !["path is a directory", "trailing space"].contains(&&*case.name));
    }
    let report = replay(&cases, |case| Outcome::Ok(session(&db, &case.input)));
    assert!(report.failed == 0, "{}: {report}", path.display());
    // 519 recorded, and 200 more when the recorder ran with `SB_SEED`, the held-out procedure.
    let left_out = if cfg!(windows) { 2 } else { 0 };
    assert!(matches!(report.total + left_out, 519 | 719), "{report}");
}
