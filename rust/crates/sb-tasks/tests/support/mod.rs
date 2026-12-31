//! Real stores, a capturing executor and a task builder for the ported unit tests.

// Not every test file uses every helper.
#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::goals::types::{GoalNode, GoalNodes, GoalStatus, GoalTree};
use sb_contracts::tasks::orchestrator_contract::{IBackgroundExecutor, ProgressSink};
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::tasks::task_storage::TaskStorage;
use sb_replay::TempDir;
use sb_rt::{AbortSignal, date_now};
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::TaskManager;

/// Runs a test body on the runtime, with virtual time.
pub fn run(body: impl Future<Output = ()> + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        body.await;
    })
    .unwrap();
}

/// What the executor was called with.
#[derive(Default)]
pub struct Executor {
    pub enqueued: RefCell<Vec<Task>>,
    pub signals: RefCell<Vec<AbortSignal>>,
    pub aborts: Rc<Cell<u32>>,
    pub paused: RefCell<Vec<String>>,
    pub resumed: RefCell<Vec<String>>,
    /// Run by `enqueue`; what it returns is what `enqueue` throws.
    #[allow(clippy::type_complexity)]
    pub on_enqueue: RefCell<Option<Box<dyn Fn(&Task) -> Result<(), AppError>>>>,
}

impl IBackgroundExecutor for Executor {
    fn enqueue(
        &self,
        task: Task,
        signal: AbortSignal,
        _on_progress: ProgressSink,
    ) -> Result<(), AppError> {
        let aborts = self.aborts.clone();
        signal.add_listener(move |_| {
            aborts.set(aborts.get() + 1);
            Ok(())
        });
        self.signals.borrow_mut().push(signal);
        self.enqueued.borrow_mut().push(task.clone());
        match self.on_enqueue.borrow().as_ref() {
            Some(hook) => hook(&task),
            None => Ok(()),
        }
    }

    fn pause_conversation(&self, key: &str) -> Result<(), AppError> {
        self.paused.borrow_mut().push(key.to_owned());
        Ok(())
    }

    fn resume_conversation(&self, key: &str) -> Result<(), AppError> {
        self.resumed.borrow_mut().push(key.to_owned());
        Ok(())
    }

    fn is_conversation_paused(&self, _key: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

/// The stores of one test, in a directory of their own.
pub struct Stores {
    pub dir: TempDir,
    pub db: Db,
    pub storage: Rc<TaskStorage>,
}

impl Stores {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let db = Db::spawn().unwrap();
        let storage = Rc::new(TaskStorage::new(db.clone(), dir.join("tasks.db")));
        storage.initialize().unwrap();
        Stores { dir, db, storage }
    }

    /// A manager over these tasks, and its executor.
    pub fn manager(&self) -> (Rc<TaskManager>, Rc<Executor>) {
        let executor = Rc::new(Executor::default());
        let manager = TaskManager::new(self.storage.clone(), executor.clone(), None);
        (manager, executor)
    }

    pub fn manager_with(&self, goals: &Rc<GoalStorage>) -> (Rc<TaskManager>, Rc<Executor>) {
        let executor = Rc::new(Executor::default());
        let manager = TaskManager::new(self.storage.clone(), executor.clone(), Some(goals.clone()));
        (manager, executor)
    }

    pub fn goals(&self) -> Rc<GoalStorage> {
        let mut goals = GoalStorage::new(self.db.clone(), self.dir.join("goals.db"))
            .with_strada_home(self.dir.path().to_owned());
        goals.initialize().unwrap();
        Rc::new(goals)
    }

    pub fn checkpoints(&self) -> Rc<TaskCheckpointStore> {
        let mut store = TaskCheckpointStore::new(self.db.clone(), self.dir.join("checkpoints.db"))
            .with_strada_home(self.dir.path().to_owned());
        store.initialize().unwrap();
        Rc::new(store)
    }

    pub fn save(&self, task: &Task) {
        self.storage.save(task).unwrap();
    }

    pub fn load(&self, id: &str) -> Task {
        self.storage.load(id).unwrap().unwrap()
    }

    /// Runs statements on one of the databases, on a connection of its own.
    pub fn sql(&self, file: &str, sql: &str) {
        let handle = self.db.open(&self.dir.join(file)).unwrap();
        let sql = sql.to_owned();
        self.db
            .with(&handle, move |c| sb_sqlite::exec(c, &sql))
            .unwrap();
        self.db.close(&handle).unwrap();
    }

    pub fn rows(&self, file: &str, sql: &'static str) -> Vec<Object> {
        let handle = self.db.open(&self.dir.join(file)).unwrap();
        let found = self
            .db
            .with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
            .unwrap();
        self.db.close(&handle).unwrap();
        found
    }

    /// From here on, every update of a task row is noted.
    pub fn watch_writes(&self) {
        self.sql(
            "tasks.db",
            "CREATE TABLE writes (id TEXT); CREATE TRIGGER note_writes AFTER UPDATE ON tasks \
             BEGIN INSERT INTO writes VALUES (NEW.id); END",
        );
    }

    /// The ids of the rows updated since `watch_writes`, or since the last call.
    pub fn writes(&self) -> Vec<String> {
        let found = self
            .rows("tasks.db", "SELECT id FROM writes")
            .iter()
            .map(|row| column(row, "id"))
            .collect();
        self.sql("tasks.db", "DELETE FROM writes");
        found
    }
}

pub fn column(row: &Object, name: &str) -> String {
    row.get(name)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_default()
}

pub fn js(text: &str) -> JsString {
    text.into()
}

pub fn string(text: Option<&JsString>) -> String {
    text.map(ToString::to_string).unwrap_or_default()
}

/// An executing task of chat `chat-1`.
pub fn task(id: &str) -> Task {
    let now = date_now();
    Task {
        estimated_cost_usd: None,
        id: id.to_owned(),
        chat_id: "chat-1".to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        monitor_scope: None,
        user_id: None,
        goal_root_id: None,
        agent_id: None,
        campaign_id: None,
        title: "test task".into(),
        status: TaskStatus::Executing,
        prompt: "test prompt".into(),
        result: None,
        verification: None,
        error: None,
        progress: Vec::new(),
        created_at: now,
        updated_at: now,
        cancel_reason: None,
        completed_at: None,
        parent_id: None,
        origin: None,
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

fn node(id: &str, parent: Option<&str>, task: &str, depends_on: &[&str]) -> GoalNode {
    let now = date_now();
    GoalNode {
        id: id.into(),
        parent_id: parent.map(Into::into),
        task: task.into(),
        depends_on: depends_on.iter().map(|d| (*d).into()).collect(),
        depth: if parent.is_some() { 1.0 } else { 0.0 },
        status: GoalStatus::parse("pending").unwrap(),
        result: None,
        error: None,
        created_at: now,
        updated_at: now,
        started_at: None,
        completed_at: None,
        retry_count: None,
        redecomposition_count: None,
        review_status: None,
        review_iterations: None,
    }
}

/// A root, a failed node and, where `with_pending`, a node waiting on the failed one.
pub fn goal_tree(root: &str, with_pending: bool) -> GoalTree {
    let mut nodes = GoalNodes::default();
    nodes.set(root.into(), node(root, None, "Root", &[]));
    let mut failed = node("goal_failed", Some(root), "Fix bug", &[]);
    failed.status = GoalStatus::parse("failed").unwrap();
    failed.error = Some("boom".into());
    nodes.set("goal_failed".into(), failed);
    if with_pending {
        nodes.set(
            "goal_pending".into(),
            node("goal_pending", Some(root), "Verify", &["goal_failed"]),
        );
    }
    GoalTree {
        root_id: root.into(),
        session_id: "chat-1".to_owned(),
        task_description: "Repair the pipeline".into(),
        nodes,
        created_at: date_now(),
        plan_summary: None,
    }
}
