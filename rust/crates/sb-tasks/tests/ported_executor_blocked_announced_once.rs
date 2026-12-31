//! `src/tasks/blocked-announced-once.test.ts`: a stop that needs a person is announced once.
//! The manager and its store are the real ones; a mock the original puts on the manager is a
//! method of the wrapper here.

#![allow(clippy::unwrap_used)]

mod executor_fakes;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use executor_fakes::{virtual_run, with, without_manager};
use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::TempDir;
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, ExecutorTasks};
use sb_tasks::tasks::task_manager::{TaskEvent, TaskManager};

const STOPPED: &str =
    "Steps finished: 0 of 2.\n\nCould not finish \"Sort the recipe cards\" (boom)";

/// The real manager, with the methods the spending case replaces.
struct Stubbable {
    manager: Rc<TaskManager>,
    spending_stubbed: Cell<bool>,
}

impl ExecutorTasks for Stubbable {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        ExecutorTasks::update_status(&*self.manager, id, status)
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        ExecutorTasks::complete(&*self.manager, id, result)
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        ExecutorTasks::fail(&*self.manager, id, error)
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        ExecutorTasks::block(&*self.manager, id, reason)
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        ExecutorTasks::append_task_notice(&*self.manager, id, notice)
    }
    fn announce_blocked_once(
        &self,
        id: &str,
        f: &mut dyn FnMut() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        ExecutorTasks::announce_blocked_once(&*self.manager, id, f)
    }
    fn retry_goal_root(&self, goal_root_id: &str) -> Result<Option<Task>, AppError> {
        if self.spending_stubbed.get() {
            return Ok(Some(with("t2", |_| {})));
        }
        ExecutorTasks::retry_goal_root(&*self.manager, goal_root_id)
    }
    fn replan_goal_root(
        &self,
        goal_root_id: &str,
        failure_reasons: &[JsString],
    ) -> Result<Option<Task>, AppError> {
        if self.spending_stubbed.get() {
            return Ok(Some(with("t3", |_| {})));
        }
        ExecutorTasks::replan_goal_root(&*self.manager, goal_root_id, failure_reasons)
    }
    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        ExecutorTasks::retry_task(&*self.manager, task_id)
    }
    fn list_tasks(&self, chat_id: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        ExecutorTasks::list_tasks(&*self.manager, chat_id, limit)
    }
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        if self.spending_stubbed.get() {
            return Ok(None);
        }
        ExecutorTasks::get_status(&*self.manager, id)
    }
    fn find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        if self.spending_stubbed.get() {
            return Ok(None);
        }
        ExecutorTasks::find_latest_lineage_task(&*self.manager, root_id)
    }
}

fn task() -> Task {
    with("task_1", |t| {
        t.prompt = "Sort the recipe cards.".into();
        t.status = TaskStatus::Executing;
        t.origin = None;
    })
}

struct Harness {
    manager: Rc<TaskManager>,
    wrapper: Rc<Stubbable>,
    storage: Rc<TaskStorage>,
    announced: Rc<RefCell<Vec<String>>>,
    executor: BackgroundExecutor,
    _dir: TempDir,
}

fn harness() -> Harness {
    let dir = TempDir::new().unwrap();
    let storage = Rc::new(TaskStorage::new(Db::spawn().unwrap(), dir.join("tasks.db")));
    storage.initialize().unwrap();
    storage.save(&task()).unwrap();
    let executor = without_manager();
    let manager = TaskManager::new(storage.clone(), Rc::new(without_manager()), None);
    let announced: Rc<RefCell<Vec<String>>> = Rc::default();
    let heard = announced.clone();
    manager.on("task:blocked", move |event| {
        if let TaskEvent::Blocked { result, .. } = event {
            heard.borrow_mut().push(result.to_string_lossy());
        }
        Ok(())
    });
    let wrapper = Rc::new(Stubbable {
        manager: manager.clone(),
        spending_stubbed: Cell::new(false),
    });
    executor.set_task_manager(wrapper.clone());
    executor.abandon_timers();
    executor.stub_methods(|m| {
        m.all_providers_cooling_down_ms = Some(Rc::new(|| 0.0));
        m.lineage_root_task_id = Some(Rc::new(|_| "task_root".to_owned()));
    });
    Harness {
        manager,
        wrapper,
        storage,
        announced,
        executor,
        _dir: dir,
    }
}

impl Harness {
    fn resume(&self, outcome: &str) {
        self.executor
            .auto_resume_blocked_goal_for_tests(&task(), "goal_root", 0.0, &[outcome], STOPPED)
            .unwrap();
    }

    fn announced(&self) -> Vec<String> {
        self.announced.borrow().clone()
    }

    fn block(&self, text: &str) {
        self.manager.block("task_1", &text.into()).unwrap();
    }

    fn notice(&self, text: &str) {
        self.manager
            .append_task_notice("task_1", &text.into())
            .unwrap();
    }
}

#[test]
fn a_question_reaches_the_channel_once_with_the_stuck_steps_and_the_question_together() {
    virtual_run(async {
        let h = harness();
        h.resume("goal_a blocked on deepseek: blocked:ask_user");

        let announced = h.announced();
        assert_eq!(announced.len(), 1);
        assert!(announced[0].contains(STOPPED));
        assert!(announced[0].contains("Paused on a question for you"));
        // What a later reader of the row sees is what the channel was told.
        let row = h.storage.load("task_1").unwrap().unwrap();
        assert_eq!(row.result.unwrap().to_string_lossy(), announced[0]);
    });
}

#[test]
fn a_spent_retry_budget_reaches_the_channel_once_with_the_stuck_steps_and_the_stop_notice() {
    virtual_run(async {
        let h = harness();
        // The next decision is a stop (three rounds without progress).
        h.wrapper.spending_stubbed.set(true);
        for _ in 0..3 {
            h.resume("goal_a failed on deepseek: boom");
        }
        h.announced.borrow_mut().clear();

        h.resume("goal_a failed on deepseek: boom");

        let announced = h.announced();
        assert_eq!(announced.len(), 1);
        assert!(announced[0].contains(STOPPED));
        assert!(announced[0].contains("Goal stopped after"));
    });
}

#[test]
fn two_separate_blocks_inside_one_scope_are_both_announced_and_a_notice_is_not_a_second_message() {
    virtual_run(async {
        let h = harness();
        h.manager
            .announce_blocked_once("task_1", || {
                h.block("first stop");
                h.block("second stop");
                h.notice("needs you");
                Ok::<(), sb_tasks::Error>(())
            })
            .unwrap();

        assert_eq!(h.announced(), ["first stop", "second stop\n\nneeds you"]);
    });
}

#[test]
fn outside_a_scope_each_write_is_still_announced_as_before() {
    virtual_run(async {
        let h = harness();
        h.block("stop");
        h.notice("needs you");

        assert_eq!(h.announced(), ["stop", "stop\n\nneeds you"]);
    });
}
