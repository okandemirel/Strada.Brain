//! Sessions recorded from `src/tasks/task-storage.ts` and `chat-work-store.ts`
//! (`rust/fixtures/sb-records/W4-REC2/record-tasks.ts`), database dumps included.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod common;
mod rec2_common;

use common::{TempDir, dump};
use rec2_common::tasks::{task, task_value};
use rec2_common::*;
use sb_js::json::{Object, Value};
use sb_records::host::test_hooks::set_now;
use sb_records::store_error::StoreError;
use sb_records::tasks::chat_work_store::{ClosedState, Lineage, Outcome as ChatOutcome, chat_work_store};
use sb_records::tasks::task_storage::{PruneHistory, TaskStorage};
use sb_replay::{Outcome, assert_replay};
use sb_verify::agents::write_judge::{Ledger, TrustKind};

struct Session {
    dir: TempDir,
    db: sb_sqlite::Db,
    storage: TaskStorage,
}

fn open(dir: &TempDir, db: &sb_sqlite::Db) -> TaskStorage {
    TaskStorage::new(db.clone(), dir.join("db/store.db")).with_strada_home(dir.join("home"))
}

fn maybe(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Null, Into::into)
}

fn ledger_value(l: &Ledger) -> Value {
    let list = |items: &[String]| Value::Array(items.iter().map(|s| s.as_str().into()).collect());
    let own: Object = l
        .own
        .iter()
        .map(|(p, h)| (p.as_str(), Value::from(h.as_str())))
        .collect();
    let trusted: Object = l
        .trusted
        .iter()
        .map(|(k, n)| (k.as_str(), Value::from(*n as f64)))
        .collect();
    object(vec![
        ("changed", list(&l.changed)),
        ("deleted", list(&l.deleted)),
        ("created", list(&l.created)),
        ("own", Value::Object(own)),
        ("windows", (l.windows as f64).into()),
        ("trusted", Value::Object(trusted)),
    ])
}

fn union(into: &mut Vec<String>, more: &Value) {
    for item in strings(more) {
        if !into.contains(&item) {
            into.push(item);
        }
    }
}

fn change(ledger: &mut Ledger, c: &Value) {
    let c = fields(c);
    if let Some(v) = c.get("changed") {
        union(&mut ledger.changed, v);
    }
    if let Some(v) = c.get("deleted") {
        union(&mut ledger.deleted, v);
    }
    if let Some(v) = c.get("created") {
        union(&mut ledger.created, v);
    }
    ledger.windows += opt_num(c.get("windows")).unwrap_or(0.0) as usize;
    for pair in c.get("trusted").and_then(Value::as_array).unwrap_or_default() {
        let pair = pair.as_array().unwrap();
        let kind = TrustKind::parse(&str_of(&pair[0])).unwrap();
        let count = num(&pair[1]) as usize;
        match ledger.trusted.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, total)) => *total += count,
            None => ledger.trusted.push((kind, count)),
        }
    }
    // `Object.assign`, in the order an object lists its keys.
    let mut own: Object = ledger
        .own
        .iter()
        .map(|(p, h)| (p.as_str(), Value::from(h.as_str())))
        .collect();
    for pair in c.get("own").and_then(Value::as_array).unwrap_or_default() {
        let pair = pair.as_array().unwrap();
        own.insert(str_of(&pair[0]).as_str(), str_of(&pair[1]));
    }
    ledger.own = own
        .iter()
        .map(|(p, h)| (p.to_string_lossy(), str_of(h)))
        .collect();
}

impl Session {
    fn run(&mut self, step: &[Value]) -> Result<Value, StoreError> {
        let op = str_of(&step[0]);
        let args = &step[1..];
        let a = |i: usize| arg(args, i);
        let s = |i: usize| str_of(a(i));
        let tasks = |list: Vec<sb_contracts::tasks::types::Task>| {
            Value::Array(list.iter().map(task_value).collect())
        };
        let one = |found: Option<sb_contracts::tasks::types::Task>| {
            found.map_or(Value::Null, |t| task_value(&t))
        };
        let chat = || chat_work_store(&self.db);
        let kind = |i: usize| TrustKind::parse(&s(i)).unwrap();
        let done = |()| undefined();
        let st = &self.storage;
        Ok(match op.as_str() {
            "now" => {
                set_now(Some(num(a(0))));
                undefined()
            }
            "init" => st.initialize().map(done)?,
            "close" => st.close().map(done)?,
            "new" => {
                self.storage = open(&self.dir, &self.db);
                undefined()
            }
            "save" => st.save(&task(a(0))).map(done)?,
            "load" => one(st.load(&s(0))?),
            "cancel" => st
                .mark_cancelled(
                    &s(0),
                    opt_str(Some(a(1)))
                        .and_then(|r| sb_contracts::tasks::types::TaskCancelReason::parse(&r)),
                )
                .map(done)?,
            "supersede" => st.mark_superseded(&s(0))?.into(),
            "status" => st
                .update_status(
                    &s(0),
                    sb_contracts::tasks::types::TaskStatus::parse(&s(1)).unwrap(),
                )
                .map(done)?,
            "result" => st.update_result(&s(0), &js_of(a(1)))?.into(),
            "error" => st.update_error(&s(0), &js_of(a(1))).map(done)?,
            "blocked" => st.update_blocked(&s(0), &js_of(a(1)))?.into(),
            "goalRoot" => st.update_goal_root(&s(0), &s(1)).map(done)?,
            "verification" => st.set_verification(&s(0), &js_of(a(1))).map(done)?,
            "progress" => st.add_progress(&s(0), &js_of(a(1))).map(done)?,
            "touch" => st.touch(&s(0)).map(done)?,
            "executing" => tasks(st.list_executing()?),
            "byChat" => tasks(st.list_by_chat_id(&s(0), opt_num(Some(a(1))))?),
            "open" => one(st.find_open_question(
                &s(0),
                &s(1),
                &s(2),
                [&js_of(a(3)), &js_of(a(4))],
            )?),
            "active" => tasks(st.list_active_by_chat_id(&s(0))?),
            "recoverable" => tasks(st.list_recoverable(opt_num(Some(a(0))))?),
            "incomplete" => tasks(st.load_incomplete(a(0).as_bool())?),
            "prune" => {
                let pruned = st.prune_history(PruneHistory {
                    older_than_ms: num(a(0)),
                    max_progress_per_task: num(a(1)),
                    now: opt_num(Some(a(2))),
                })?;
                object(vec![
                    ("tasks", (pruned.tasks as f64).into()),
                    ("progress", (pruned.progress as f64).into()),
                ])
            }
            "retain" => Value::Array(
                st.goal_roots_to_retain(num(a(0)))?
                    .into_iter()
                    .map(Value::from)
                    .collect(),
            ),
            "byRoot" => one(st.find_latest_by_goal_root(&s(0))?),
            "descendant" => one(st.find_latest_descendant(&s(0))?),
            "contains" => st.lineage_contains(&s(0), &s(1))?.into(),
            "userChat" => st.find_latest_user_chat()?.map_or(Value::Null, |c| {
                object(vec![
                    ("chatId", c.chat_id.into()),
                    ("channelType", c.channel_type.into()),
                ])
            }),
            "rootId" => maybe(st.find_lineage_root_id(&s(0))?),
            "stopped" => st.lineage_has_deliberate_stop(&s(0))?.into(),
            "live" => tasks(st.list_live_in_lineage(&s(0))?),
            "isTask" => chat()?.is_task(&s(0))?.into(),
            "note" => chat()?.note(&s(0), &s(1)).map(done)?,
            "inherit" => chat()?.inherit(&s(0), &s(1)).map(done)?,
            "join" => chat()?
                .join(
                    &s(0),
                    &Lineage {
                        root: s(1),
                        sender: s(2),
                    },
                )
                .map(done)?,
            "lineageOf" => chat()?.lineage_of(&s(0))?.map_or_else(undefined, |l| {
                object(vec![("root", l.root.into()), ("sender", l.sender.into())])
            }),
            "read" => {
                let read = chat()?.read(&s(0))?;
                object(vec![
                    ("closed", read.closed.map_or(Value::Undefined, Value::from)),
                    ("ledger", ledger_value(&read.ledger)),
                ])
            }
            "setClosed" => {
                let state = match opt_str(Some(a(1))).as_deref() {
                    Some("open") => Some(ClosedState::Open),
                    Some("refused") => Some(ClosedState::Refused),
                    Some("unanswered") => Some(ClosedState::Unanswered),
                    _ => None,
                };
                chat()?.set_closed(&s(0), state).map(done)?
            }
            "update" => chat()?.update(&s(0), |l| change(l, a(1))).map(done)?,
            "streak" => chat()?.streak(&s(0), &s(1), kind(2))?.into(),
            "forget" => chat()?.forget(&s(0), &s(1), kind(2)).map(done)?,
            "use" => chat()?
                .r#use(
                    opt_str(Some(a(0))).as_deref(),
                    &s(1),
                    &s(2),
                    kind(3),
                    a(4).as_bool().unwrap(),
                    &strings(a(5)),
                )
                .map(done)?,
            "keep" => chat()?
                .keep_paths(&s(0), &s(1), kind(2), &strings(a(3)))
                .map(done)?,
            "settle" => {
                let outcome = if s(1) == "completed" {
                    ChatOutcome::Completed
                } else {
                    ChatOutcome::Failed
                };
                chat()?
                    .settle(&s(0), outcome)?
                    .map_or_else(undefined, Value::from)
            }
            "undone" => chat()?.forget_undone(&s(0), &strings(a(1))).map(done)?,
            "trustOf" => Value::Array(
                chat()?
                    .trust_of(&s(0))?
                    .into_iter()
                    .map(|r| {
                        object(vec![
                            ("project", r.project.into()),
                            ("kind", r.kind.into()),
                            ("streak", r.streak.into()),
                        ])
                    })
                    .collect(),
            ),
            "reset" => chat()?.reset_trust(&s(0)).map(done)?,
            "sql" => {
                exec(&self.dir.join("db/store.db"), &s(0))?;
                undefined()
            }
            "dump" => dump(&self.dir.join("db/store.db")),
            other => panic!("no step {other}"),
        })
    }
}

#[test]
fn task_sessions_replay() {
    let report = assert_replay(&fixtures().join("tasks.json"), |case| {
        let (steps, from) = session(case);
        set_now(Some(START));
        let dir = TempDir::new();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        if let Some(from) = from {
            std::fs::create_dir_all(dir.join("db")).unwrap();
            std::fs::copy(committed(&from), dir.join("db/store.db")).unwrap();
        }
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = open(&dir, &db);
        let mut s = Session { dir, db, storage };
        let out: Vec<Value> = steps
            .iter()
            .map(|step| match s.run(step) {
                Ok(value) => gave(value),
                Err(e) => thrown(e.name(), &e.to_string(), s.dir.path()),
            })
            .collect();
        s.storage.close().unwrap();
        Outcome::Ok(Value::Array(out))
    });
    println!("{report}");
}
