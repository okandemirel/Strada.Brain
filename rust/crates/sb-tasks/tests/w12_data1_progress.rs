//! A progress row that cannot be written reaches whoever called the sink, and a run whose
//! first signal is refused fails with that message, against the original's answers.

#![allow(clippy::unwrap_used)]

mod bg;
mod executor_fakes;

use std::cell::RefCell;
use std::rc::Rc;

use bg::{Mocks, manager, test_task, wait_for};
use executor_fakes::virtual_run;
use sb_contracts::AppError;
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskProgressUpdate};
use sb_js::json::Value;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::{Outcome, TempDir, assert_replay, object};
use sb_rt::{AbortController, AbortSignal};
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskEvent, TaskManager};

/// Keeps the sink it is handed.
#[derive(Default)]
struct Captures(RefCell<Option<ProgressSink>>);

impl IBackgroundExecutor for Captures {
    fn enqueue(&self, _: Task, _: AbortSignal, sink: ProgressSink) -> Result<(), AppError> {
        *self.0.borrow_mut() = Some(sink);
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

fn sink_without_a_progress_table() -> Value {
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let path = dir.join("tasks.db");
    let storage = Rc::new(TaskStorage::new(db.clone(), path.clone()));
    storage.initialize().unwrap();
    let executor = Rc::new(Captures::default());
    let manager = TaskManager::new(storage, executor.clone(), None);
    let heard: Rc<RefCell<Vec<Value>>> = Rc::default();
    let into = heard.clone();
    manager.on("task:progress", move |_: &TaskEvent| {
        into.borrow_mut().push("progress".into());
        Ok(())
    });
    manager
        .submit("chat-1", "cli", &"do it".into(), SubmitOptions::default())
        .unwrap();
    let handle = db.open(&path).unwrap();
    db.with(&handle, |c| sb_sqlite::exec(c, "DROP TABLE task_progress"))
        .unwrap();
    db.close(&handle).unwrap();

    let sink = executor.0.borrow().clone().unwrap();
    let thrown = sink(TaskProgressUpdate::Text("working".into()))
        .err()
        .map_or(Value::Null, |error| error.message.into());
    let heard = heard.borrow().clone();
    object([("thrown", thrown), ("heard", Value::Array(heard))])
}

fn refused_first_signal(refusal: String) -> Value {
    let found: Rc<RefCell<Vec<Value>>> = Rc::default();
    let into = found.clone();
    virtual_run(async move {
        let mocks = Mocks::new();
        let manager = manager();
        let executor = mocks.executor(&manager);
        let sink: ProgressSink = Rc::new(move |_| Err(AppError::new(refusal.clone())));
        executor
            .enqueue(test_task(), AbortController::new().signal().clone(), sink)
            .unwrap();
        wait_for("the failure", || manager.count("fail") > 0).await;
        for call in manager.calls.borrow().iter() {
            if call.method != "touch" {
                into.borrow_mut().push(Value::Array(vec![
                    if call.method == "update_status" {
                        "updateStatus"
                    } else {
                        call.method
                    }
                    .into(),
                    call.text.clone().into(),
                ]));
            }
        }
    });
    let calls = found.borrow().clone();
    object([("calls", Value::Array(calls))])
}

#[test]
fn a_progress_write_that_fails_reaches_the_caller() {
    assert_replay(
        std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/sb-goals/W12-DATA1/progress.json"
        )),
        |case| match case.op.as_str() {
            "sink" => Outcome::ok(sink_without_a_progress_table()),
            _ => {
                let refusal = case.input.get("refusal").and_then(Value::as_str).unwrap();
                Outcome::ok(refused_first_signal(refusal.to_string()))
            }
        },
    );
}
