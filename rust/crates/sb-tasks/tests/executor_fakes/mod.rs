//! The hand-built executor of the ported tests: the original makes one from its prototype and
//! gives it a fake task manager. Here it is a real executor with no armed timers.

// Every test binary uses a part of this.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::sync::OnceLock;

use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::checkpoint_replay::{ReplayHolds, ReplayTasks, replay_in_flight};
use sb_js::JsString;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_replay::TempDir;
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, BackgroundExecutorOptions, ExecutorTasks, RunWallet,
};

/// The process's log file; the logger is made once.
pub fn logger() -> &'static str {
    static LOG: OnceLock<(TempDir, String)> = OnceLock::new();
    &LOG.get_or_init(|| {
        let dir = TempDir::new().unwrap();
        let path = dir.join("log");
        sb_log::logger::create_logger_with_console("debug", &path, Box::new(std::io::sink()))
            .unwrap();
        (dir, path)
    })
    .1
}

/// One test on the virtual clock. Anything uncaught ends it.
pub fn virtual_run(test: impl Future<Output = ()> + 'static) {
    logger();
    sb_rt::run_with(sb_rt::Hooks::default(), async move {
        sb_rt::use_virtual_time();
        test.await;
    })
    .unwrap();
}

/// `vi.advanceTimersByTimeAsync(ms)`.
pub async fn advance(ms: f64) {
    sb_rt::sleep(ms).await;
    for _ in 0..16 {
        sb_rt::set_immediate().await;
    }
}

pub struct NoOrchestrator;

impl IOrchestrator for NoOrchestrator {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no port"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no clock"))
    }
}

pub fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

pub fn options(orchestrator: Rc<dyn IOrchestrator>) -> BackgroundExecutorOptions {
    BackgroundExecutorOptions::new(orchestrator, health())
}

/// `Object.create(BackgroundExecutor.prototype)`: nothing is armed and no manager is set.
pub fn without_manager() -> BackgroundExecutor {
    let executor = BackgroundExecutor::new(options(Rc::new(NoOrchestrator)));
    executor.abandon_timers();
    executor
}

/// The same with `taskManager` assigned, which arms nothing either.
pub fn bare(manager: Rc<dyn ExecutorTasks>) -> BackgroundExecutor {
    let executor = without_manager();
    executor.set_task_manager(manager);
    executor.abandon_timers();
    executor
}

/// The same with `allProvidersCoolingDownMs = () => 0`.
pub fn bare_not_cooling(manager: Rc<dyn ExecutorTasks>) -> BackgroundExecutor {
    let executor = bare(manager);
    executor.stub_methods(|m| m.all_providers_cooling_down_ms = Some(Rc::new(|| 0.0)));
    executor
}

/// A row of a person's mission in the CLI, blocked, with the prompt "sprint".
pub fn task(id: &str) -> Task {
    Task {
        estimated_cost_usd: None,
        id: id.to_owned(),
        chat_id: "cli-local".to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "".into(),
        status: TaskStatus::Blocked,
        prompt: "sprint".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: 1.0,
        updated_at: 1.0,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: Some(TaskOrigin::User),
        trigger_name: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_tree: None,
        force_shared_planning: None,
        user_content: None,
        attachments: None,
        orchestrator: None,
    }
}

pub fn with(id: &str, edit: impl FnOnce(&mut Task)) -> Task {
    let mut row = task(id);
    edit(&mut row);
    row
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub method: &'static str,
    pub id: String,
    pub text: String,
}

type ById<T> = Option<Rc<dyn Fn(&Fake, &str) -> T>>;
type All<T> = Option<Rc<dyn Fn(&Fake) -> T>>;

/// The methods a test gives its own behaviour; an empty field is the default below.
#[derive(Clone, Default)]
pub struct Handlers {
    pub get_status: ById<Option<Task>>,
    pub find_lineage_root_id: ById<Option<String>>,
    pub find_latest_lineage_task: ById<Option<Task>>,
    pub list_tasks: ById<Vec<Task>>,
    pub list_recoverable_tasks: All<Vec<Task>>,
    pub list_paused_by_restart: All<Vec<Task>>,
    pub retry_task: ById<Result<Option<Task>, AppError>>,
    /// Both `retryGoalRoot` and `replanGoalRoot`.
    pub goal_root: All<Result<Option<Task>, AppError>>,
    pub append_task_notice: ById<Result<(), AppError>>,
}

/// The fake task manager: every write is recorded in order.
#[derive(Default)]
pub struct Fake {
    pub rows: RefCell<Vec<Task>>,
    pub calls: RefCell<Vec<Call>>,
    pub on: RefCell<Handlers>,
    pub holds: ReplayHolds,
    /// Writes change the rows, as a store's do.
    pub stores: Cell<bool>,
}

impl Fake {
    pub fn new(rows: Vec<Task>) -> Rc<Self> {
        let fake = Fake::default();
        *fake.rows.borrow_mut() = rows;
        Rc::new(fake)
    }

    pub fn handle(&self, set: impl FnOnce(&mut Handlers)) {
        set(&mut self.on.borrow_mut());
    }

    fn handlers(&self) -> Handlers {
        self.on.borrow().clone()
    }

    pub fn row(&self, id: &str) -> Option<Task> {
        self.rows.borrow().iter().find(|r| r.id == id).cloned()
    }

    pub fn edit(&self, id: &str, edit: impl FnOnce(&mut Task)) {
        if let Some(row) = self.rows.borrow_mut().iter_mut().find(|r| r.id == id) {
            edit(row);
        }
    }

    fn record(&self, method: &'static str, id: &str, text: String) {
        self.calls.borrow_mut().push(Call {
            method,
            id: id.to_owned(),
            text,
        });
    }

    pub fn calls_of(&self, method: &str) -> Vec<Call> {
        let calls = self.calls.borrow();
        calls
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    pub fn count(&self, method: &str) -> usize {
        self.calls_of(method).len()
    }

    pub fn ids(&self, method: &str) -> Vec<String> {
        self.calls_of(method).into_iter().map(|c| c.id).collect()
    }

    pub fn texts(&self, method: &str) -> Vec<String> {
        self.calls_of(method).into_iter().map(|c| c.text).collect()
    }

    /// Where the `nth` call of a method stands among all calls.
    pub fn position(&self, method: &str, nth: usize) -> usize {
        let calls = self.calls.borrow();
        calls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.method == method)
            .nth(nth)
            .map(|(at, _)| at)
            .unwrap()
    }

    fn write(&self, id: &str, status: TaskStatus, result: Option<&JsString>) {
        if !self.stores.get() {
            return;
        }
        let now = sb_rt::date_now();
        self.edit(id, |row| {
            row.status = status;
            if let Some(result) = result {
                row.result = Some(result.clone());
            }
            row.updated_at = now;
        });
    }

    fn goal_root_answer(&self) -> Result<Option<Task>, AppError> {
        match self.handlers().goal_root {
            Some(answer) => answer(self),
            None => Ok(Some(task("task_2"))),
        }
    }
}

impl ExecutorTasks for Fake {
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        self.record("update_status", id, status.as_str().to_owned());
        self.write(id, status, None);
        Ok(())
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        self.record("complete", id, result.to_string_lossy());
        self.write(id, TaskStatus::Completed, Some(result));
        Ok(())
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        self.record("fail", id, error.to_string_lossy());
        self.write(id, TaskStatus::Failed, Some(error));
        Ok(())
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        self.record("block", id, reason.to_string_lossy());
        self.write(id, TaskStatus::Blocked, Some(reason));
        Ok(())
    }
    fn touch(&self, id: &str) -> Result<(), AppError> {
        self.record("touch", id, String::new());
        Ok(())
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        self.record("append_task_notice", id, notice.to_string_lossy());
        match self.handlers().append_task_notice {
            Some(answer) => answer(self, id),
            None => Ok(()),
        }
    }
    fn retry_goal_root(&self, goal_root_id: &str) -> Result<Option<Task>, AppError> {
        self.record("retry_goal_root", goal_root_id, String::new());
        self.goal_root_answer()
    }
    fn replan_goal_root(
        &self,
        goal_root_id: &str,
        _: &[JsString],
    ) -> Result<Option<Task>, AppError> {
        self.record("replan_goal_root", goal_root_id, String::new());
        self.goal_root_answer()
    }
    fn retry_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.record("retry_task", task_id, String::new());
        match self.handlers().retry_task {
            Some(answer) => answer(self, task_id),
            None => Ok(Some(task("task_new"))),
        }
    }
    fn resume_task(&self, task_id: &str) -> Result<Option<Task>, AppError> {
        self.record("resume_task", task_id, String::new());
        Ok(Some(task("task_new")))
    }
    fn list_recoverable_tasks(&self, _: f64) -> Result<Vec<Task>, AppError> {
        let answer = self.handlers().list_recoverable_tasks;
        Ok(answer.map_or_else(Vec::new, |f| f(self)))
    }
    fn list_paused_by_restart(&self, _: f64) -> Result<Vec<Task>, AppError> {
        let answer = self.handlers().list_paused_by_restart;
        Ok(answer.map_or_else(Vec::new, |f| f(self)))
    }
    fn list_tasks(&self, chat_id: &str, _: f64) -> Result<Vec<Task>, AppError> {
        let answer = self.handlers().list_tasks;
        Ok(answer.map_or_else(Vec::new, |f| f(self, chat_id)))
    }
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        match self.handlers().get_status {
            Some(answer) => Ok(answer(self, id)),
            None => Ok(self.row(id)),
        }
    }
    fn find_lineage_root_id(&self, task_id: &str) -> Option<Result<Option<String>, AppError>> {
        let answer = self.handlers().find_lineage_root_id?;
        Some(Ok(answer(self, task_id)))
    }
    fn find_latest_lineage_task(&self, root_id: &str) -> Result<Option<Task>, AppError> {
        let answer = self.handlers().find_latest_lineage_task;
        Ok(answer.and_then(|f| f(self, root_id)))
    }
    fn replay_in_flight(&self, task_id: &str) -> bool {
        replay_in_flight(self, task_id)
    }
}

impl ReplayTasks for Fake {
    fn replay_holds(&self) -> &ReplayHolds {
        &self.holds
    }
    fn get_status(&self, task_id: &str) -> Option<Task> {
        self.row(task_id)
    }
    fn set_aside_blocked(&self, _: &str) -> Result<(), AppError> {
        // `h.task.status = "failed"`: the first row the harness made.
        self.edit("task_1", |row| row.status = TaskStatus::Failed);
        Ok(())
    }
}

/// `{ isGlobalExceeded }`, with no `canSpend`.
pub struct Wallet(pub Rc<dyn Fn() -> Result<bool, AppError>>);

impl RunWallet for Wallet {
    fn reserve_if_affordable(
        &self,
        _: f64,
        _: BudgetSource,
        _: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        Err(AppError::new("reserveIfAffordable is not a function"))
    }
    fn release(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        Err(AppError::new("getTaskReservationUsd is not a function"))
    }
    fn is_global_exceeded(&self, _: Option<&str>) -> Result<bool, AppError> {
        (self.0)()
    }
    fn answers_can_spend(&self) -> bool {
        false
    }
    fn can_spend(&self, _: f64, _: BudgetSource, _: Option<&str>) -> Result<bool, AppError> {
        Err(AppError::new("canSpend is not a function"))
    }
    fn record_cost(&self, _: f64, _: BudgetSource, _: &CostMetadata) -> Result<(), AppError> {
        Ok(())
    }
}

/// Boxed `LocalFuture` of a ready value.
pub fn ready<T: 'static>(value: T) -> LocalFuture<'static, T> {
    Box::pin(std::future::ready(value))
}
