//! The campaign's view of the real task manager: what its four settlement listeners hear, and
//! what each of its calls returns (`W12-CAMP1/record-tasks.ts`).

#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use sb_campaign::campaign::campaign_manager::tasks::Tasks;
use sb_contracts::AppError;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskProgressUpdate};
use sb_js::JsString;
use sb_js::json::{Value, parse, stringify};
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::{Case, Outcome, assert_replay};
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};

struct Idle;

impl IBackgroundExecutor for Idle {
    fn enqueue(&self, _: Task, _: sb_rt::AbortSignal, _: ProgressSink) -> Result<(), AppError> {
        Ok(())
    }
    fn pause_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn resume_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn is_conversation_paused(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

const EVENTS: [(&str, &str); 4] = [
    ("task:completed", "completed"),
    ("task:failed", "failed"),
    ("task:blocked", "blocked"),
    ("task:cancelled", "cancelled"),
];

#[derive(Default)]
struct Seen {
    ids: Vec<String>,
}

impl Seen {
    fn task(&mut self, task: Option<Task>) -> Value {
        let Some(t) = task else { return Value::Null };
        if !self.ids.contains(&t.id) {
            self.ids.push(t.id.clone());
        }
        let text = |s: &Option<JsString>| s.as_ref().map_or(Value::Null, |s| s.clone().into());
        Value::Array(vec![
            t.id.as_str().into(),
            t.status.as_str().into(),
            t.prompt.clone().into(),
            text(&t.result),
            text(&t.error),
            t.cancel_reason.map_or(Value::Null, |r| r.as_str().into()),
            t.parent_id.as_deref().map_or(Value::Null, Value::from),
        ])
    }

    /// The value with each task id replaced by the order it was first seen in.
    fn named(&self, value: &Value) -> Value {
        let mut out = stringify(value).unwrap();
        for (i, id) in self.ids.iter().enumerate() {
            out = out.replace(id, &format!("#{i}"));
        }
        parse(&out).unwrap()
    }
}

async fn play(steps: Vec<Value>) -> Value {
    let dir = sb_replay::TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let storage = Rc::new(TaskStorage::new(db, format!("{}/tasks.db", dir.path())));
    storage.initialize().unwrap();
    let manager = TaskManager::new(storage, Rc::new(Idle), None);
    let tasks: Tasks = manager.clone();
    let heard: Rc<RefCell<Vec<Value>>> = Rc::default();
    let listening: Vec<(&str, u64)> = EVENTS
        .iter()
        .map(|&(event, status)| {
            let heard = heard.clone();
            let id = tasks.on(
                event,
                Box::new(move |task_id, payload| {
                    heard.borrow_mut().push(Value::Array(vec![
                        status.into(),
                        task_id.into(),
                        payload.clone().into(),
                    ]));
                    Ok(())
                }),
            );
            (event, id)
        })
        .collect();
    let mut seen = Seen::default();
    let mut out = Vec::new();
    for step in &steps {
        heard.borrow_mut().clear();
        let step = step.as_array().unwrap();
        let op = step[0].as_str().unwrap().to_string_lossy();
        let id = |i: usize, seen: &Seen| match &step[i] {
            Value::Number(n) => seen.ids[*n as usize].clone(),
            other => other.as_str().unwrap().to_string_lossy(),
        };
        let text = || step[2].as_str().unwrap().clone();
        let result: Result<Value, AppError> = (|| {
            Ok(match op.as_str() {
                "submit" => {
                    let prompt = step[1].as_str().unwrap();
                    let task = tasks.submit("c1", "telegram", prompt, SubmitOptions::default())?;
                    seen.task(Some(task))
                }
                "complete" => {
                    manager
                        .complete(&id(1, &seen), &text())
                        .map_err(|e| e.into_app())?;
                    Value::Null
                }
                "fail" => {
                    manager
                        .fail(&id(1, &seen), &text())
                        .map_err(|e| e.into_app())?;
                    Value::Null
                }
                "block" => {
                    manager
                        .block(&id(1, &seen), &text())
                        .map_err(|e| e.into_app())?;
                    Value::Null
                }
                "progress" => {
                    let message = TaskProgressUpdate::Text(text());
                    manager
                        .add_progress(&id(1, &seen), &message)
                        .map_err(|e| e.into_app())?;
                    Value::Null
                }
                "status" => {
                    let task = tasks.get_status(&id(1, &seen))?;
                    seen.task(task)
                }
                "latest" => {
                    let task = tasks.find_latest_lineage_task(&id(1, &seen))?;
                    seen.task(task)
                }
                "root" => tasks
                    .find_lineage_root_id(&id(1, &seen))?
                    .map_or(Value::Null, Value::from),
                "in" => tasks.is_in_lineage(&id(1, &seen), &id(2, &seen))?.into(),
                "stopped" => tasks.lineage_has_deliberate_stop(&id(1, &seen))?.into(),
                "live" => {
                    let all = tasks.list_live_in_lineage(&id(1, &seen))?;
                    Value::Array(all.into_iter().map(|t| seen.task(Some(t))).collect())
                }
                "list" => {
                    let all = tasks.list_tasks("c1", step[1].as_number().unwrap())?;
                    let mut all: Vec<Value> = all.into_iter().map(|t| seen.task(Some(t))).collect();
                    // Two tasks of one millisecond have no order of their own.
                    all.sort_by_key(|t| {
                        let id = t.as_array().and_then(|t| t[0].as_str());
                        id.and_then(|id| seen.ids.iter().position(|s| *s == id.to_string_lossy()))
                    });
                    Value::Array(all)
                }
                "cancel" => {
                    let reason = step[2].as_str().map(|r| {
                        if r.to_string_lossy() == "user" {
                            TaskCancelReason::User
                        } else {
                            TaskCancelReason::Superseded
                        }
                    });
                    tasks.cancel(&id(1, &seen), reason)?.into()
                }
                "resume" => {
                    let task = tasks.resume_task(&id(1, &seen))?;
                    seen.task(task)
                }
                "retry" => {
                    let task = tasks.retry_task(&id(1, &seen))?;
                    seen.task(task)
                }
                "summary" => tasks.prior_progress_summary(&id(1, &seen))?.into(),
                "off" => {
                    for &(event, listener) in &listening {
                        tasks.off(event, listener);
                    }
                    Value::Null
                }
                other => panic!("unknown step {other}"),
            })
        })();
        let result =
            result.unwrap_or_else(|e| sb_replay::object([("thrown", e.message.as_str().into())]));
        let now = Value::Array(vec![result, Value::Array(heard.borrow().clone())]);
        out.push(seen.named(&now));
    }
    Value::Array(out)
}

#[test]
fn the_campaign_hears_the_task_manager_as_the_original_does() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-campaign/W12-CAMP1/tasks.json");
    assert_replay(&path, |case: &Case| {
        let steps = case.input.get("steps").and_then(Value::as_array).unwrap();
        Outcome::ok(sb_rt::run(play(steps.to_vec())).unwrap())
    });
}
