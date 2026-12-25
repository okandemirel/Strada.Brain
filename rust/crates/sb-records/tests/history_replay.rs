//! Sessions recorded from `src/history/project-history.ts` and `project-history-recorder.ts`
//! (`rust/fixtures/sb-records/W4-REC1/record-history.ts`), the logged lines included.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec1_common;

use std::rc::Rc;

use common::{TempDir, dump};
use rec1_common::*;
use sb_contracts::AppError;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::history::project_history::*;
use sb_records::history::project_history_recorder::*;
use sb_records::host::test_hooks::{set_now, set_random_byte};
use sb_replay::{Outcome, assert_replay};

struct Session {
    dir: TempDir,
    db: sb_sqlite::Db,
    storage: Rc<DaemonStorage>,
    store: ProjectHistoryStore,
    recorder: Option<ProjectHistoryRecorder>,
    logged: usize,
}

fn open(dir: &TempDir, db: &sb_sqlite::Db) -> Rc<DaemonStorage> {
    let storage =
        DaemonStorage::new(db.clone(), dir.join("db/store.db")).with_strada_home(dir.join("home"));
    storage.initialize().unwrap();
    Rc::new(storage)
}

fn js(value: Option<&Value>) -> Option<JsString> {
    value.and_then(Value::as_str).cloned()
}

fn recorder_input(value: &Value) -> ProjectHistoryRecorderInput {
    let o = fields(value);
    let owner = o
        .get("owner")
        .and_then(Value::as_object)
        .map(|w| ProjectHistoryRecorderOwner {
            user_id: js(w.get("userId")),
            profile_id: js(w.get("profileId")),
            shared: w.get("shared").and_then(Value::as_bool) == Some(true),
            shared_with: w
                .get("sharedWith")
                .and_then(Value::as_array)
                .map(|ids| ids.iter().filter_map(|id| js(Some(id))).collect()),
        });
    ProjectHistoryRecorderInput {
        kind: opt_str(o.get("kind")).unwrap(),
        summary: js(o.get("summary")).unwrap(),
        owner,
        version: o
            .get("version")
            .and_then(Value::as_object)
            .map(|v| ProjectHistoryVersion {
                campaign_revision: js(v.get("campaignRevision")),
                commit_sha: js(v.get("commitSha")),
            }),
        payload: o.get("payload").and_then(Value::as_object).cloned(),
        project_id: js(o.get("projectId")),
        dedupe_key: js(o.get("dedupeKey")),
    }
}

fn event(found: Option<ProjectHistoryEvent>) -> Value {
    found.map_or(Value::Undefined, |e| e.to_value())
}

fn query(value: &Value) -> ReadProjectHistoryQuery {
    let empty = Object::new();
    let o = value.as_object().unwrap_or(&empty);
    ReadProjectHistoryQuery {
        viewer: opt_str(o.get("viewer")),
        project_id: opt_str(o.get("projectId")),
        kinds: o
            .get("kinds")
            .and_then(Value::as_array)
            .map(|k| k.iter().map(str_of).collect()),
        limit: o.get("limit").cloned().unwrap_or_default(),
    }
}

enum Failed {
    History(ProjectHistoryError),
    App(AppError),
}

impl From<ProjectHistoryError> for Failed {
    fn from(error: ProjectHistoryError) -> Self {
        Failed::History(error)
    }
}

impl From<AppError> for Failed {
    fn from(error: AppError) -> Self {
        Failed::App(error)
    }
}

fn call(s: &mut Session, step: &[Value]) -> Result<Value, Failed> {
    let op = str_of(&step[0]);
    let a = &step[1..];
    let raw = |i: usize| a.get(i).cloned().unwrap_or_default();
    let text = |i| str_of(arg(a, i));
    Ok(match op.as_str() {
        "now" => {
            set_now(Some(num(&a[0])));
            Value::Undefined
        }
        "record" => s.store.record(&a[0])?.to_value(),
        "list" => Value::Array(
            s.store
                .list(&query(arg(a, 0)))?
                .iter()
                .map(ProjectHistoryEvent::to_value)
                .collect(),
        ),
        "get" => event(s.store.get(&text(0), opt_str(Some(arg(a, 1))).as_deref())?),
        "fresh" => {
            s.store = ProjectHistoryStore::new(Rc::clone(&s.storage));
            Value::Undefined
        }
        "shared" => {
            s.store = get_project_history_store(&s.storage);
            Value::Undefined
        }
        "restart" => {
            s.storage.close().unwrap();
            s.storage = open(&s.dir, &s.db);
            s.store = get_project_history_store(&s.storage);
            Value::Undefined
        }
        "close" => {
            s.storage.close().unwrap();
            Value::Undefined
        }
        "create" => {
            s.recorder = Some(create_project_history_recorder(
                Rc::clone(&s.storage),
                &text(0),
            ));
            Value::Undefined
        }
        "rec" => event((s.recorder.as_ref().unwrap())(&recorder_input(&a[0]))?),
        "safe" => {
            let thrower: ProjectHistoryRecorder = Rc::new(|_| Err(AppError::new("broken")));
            let used = match text(0).as_str() {
                "none" => None,
                "throws" => Some(&thrower),
                _ => s.recorder.as_ref(),
            };
            event(safe_record_project_history(used, &recorder_input(&a[1]))?)
        }
        "normalize" => normalize_project_history_owner(&raw(0))?.to_value(),
        "idFor" => project_history_event_id_for(&text(0), a[1].as_str().unwrap()).into(),
        "newId" => new_project_history_event_id(&text(0), arg(a, 1).as_number())?.into(),
        "isId" => a[0]
            .as_str()
            .and_then(JsString::to_utf8)
            .is_some_and(|v| is_project_history_event_id(&v))
            .into(),
        "isKind" => is_project_history_kind(&a[0]).into(),
        "clamp" => clamp_limit(&a[0]).map_err(ProjectHistoryError::Js)?.into(),
        "sql" => {
            let connection = sb_sqlite::open_database(&s.dir.join("db/store.db")).unwrap();
            sb_sqlite::exec(&connection, &text(0)).unwrap();
            Value::Undefined
        }
        "dump" => {
            let whole = dump(&s.dir.join("db/store.db"));
            let table = whole
                .get("tables")
                .and_then(|t| t.get("project_history"))
                .unwrap();
            object(vec![
                ("info", table.get("info").unwrap().clone()),
                ("rows", table.get("rows").unwrap().clone()),
            ])
        }
        other => panic!("unknown call {other}"),
    })
}

/// The lines logged since the last look.
fn lines(logged: &mut usize, root: &str) -> Vec<Value> {
    let ring = sb_log::get_log_ring_buffer();
    let fresh = ring
        .iter()
        .skip(*logged)
        .map(|entry| {
            let meta = entry.meta.clone().map_or(Value::Null, Value::Object);
            let meta = sb_js::json::stringify(&meta).unwrap().replace(root, "$T");
            object(vec![
                ("level", format!("{:?}", entry.level).to_lowercase().into()),
                ("message", entry.message.clone().into()),
                ("meta", sb_js::json::parse(&meta).unwrap()),
            ])
        })
        .collect();
    *logged = ring.len();
    fresh
}

#[test]
fn project_history_sessions() {
    let logs = TempDir::new();
    sb_log::create_logger("debug", &logs.join("log")).unwrap();
    set_random_byte(Some(BYTE));
    let report = assert_replay(&fixtures().join("history.json"), |case| {
        let (steps, _) = session(case);
        set_now(Some(START));
        let dir = TempDir::new();
        let db = db();
        let storage = open(&dir, &db);
        let store = get_project_history_store(&storage);
        let mut s = Session {
            dir,
            db,
            storage,
            store,
            recorder: None,
            logged: sb_log::get_log_ring_buffer().len(),
        };
        let mut out = Vec::new();
        for step in &steps {
            let outcome = match call(&mut s, step) {
                Ok(value) => gave(value),
                Err(Failed::History(e)) => thrown(e.name(), &e.to_string(), s.dir.path()),
                Err(Failed::App(e)) => thrown(&e.name, &e.message, s.dir.path()),
            };
            // As JSON leaves it: what was recorded was taken through `JSON.stringify`.
            let mut outcome = encode(&outcome);
            let log = lines(&mut s.logged, s.dir.path());
            if !log.is_empty()
                && let Value::Object(o) = &mut outcome
            {
                o.insert("log", Value::Array(log));
            }
            out.push(outcome);
        }
        Outcome::ok(Value::Array(out))
    });
    assert!(report.total > 0);
}
