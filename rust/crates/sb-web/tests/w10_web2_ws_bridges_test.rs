//! `dashboard/workspace-runtime-bridge.test.ts` and the unit tests of the workspace runtime,
//! learning and task bridges. Goal storage is a real one, so what the original reads off the
//! `updateNodeStatus` spy is read back from the store.

#![allow(clippy::unwrap_used, clippy::string_slice, clippy::disallowed_methods)]

mod common;
mod w10_web2_ws_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::core::event_bus::{LearningEvent, ToolResultEvent};
use sb_contracts::daemon::daemon_events::{DaemonEvent, GoalStartedEvent};
use sb_contracts::dashboard::task_feed::{TaskFeed, TaskManagerEvent, TaskRecovery, TaskScope};
use sb_contracts::dashboard::workspace_events::*;
use sb_contracts::goals::types::{
    GoalLifecycleEvent, GoalNode, GoalNodes, GoalStatus, GoalTree, ReviewStatus,
};
use sb_contracts::tasks::types::{
    TaskCancelReason, TaskProgressKind, TaskProgressSignal, TaskProgressUpdate,
};
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::json::{Object, Value};
use sb_replay::TempDir;
use sb_rt::{Bus, NodeEmitter, Thrown};
use sb_sqlite::Db;
use sb_web::dashboard::learning_workspace_bridge::LearningWorkspaceBridge;
use sb_web::dashboard::monitor_lifecycle::MonitorLifecycle;
use sb_web::dashboard::task_workspace_bridge::TaskWorkspaceBridge;
use sb_web::dashboard::workspace_runtime_bridge::WorkspaceRuntimeBridge;
use w10_web2_ws_support::{logger, record, text_of, under, workspace_bus};

// ─── the doubles ─────────────────────────────────────────────────────────────

/// The calls a `TaskManager` double was given, and what it answers.
#[derive(Default)]
struct Manager {
    calls: RefCell<Vec<String>>,
    answer: bool,
}

impl Manager {
    fn said(&self, call: String) -> Result<bool, AppError> {
        self.calls.borrow_mut().push(call);
        Ok(self.answer)
    }
}

impl TaskRecovery for Manager {
    fn retry_task(&self, task_id: &str) -> Result<bool, AppError> {
        self.said(format!("retryTask {task_id}"))
    }
    fn retry_goal_root(&self, root_id: &str, _: Option<&str>) -> Result<bool, AppError> {
        self.said(format!("retryGoalRoot {root_id}"))
    }
    fn resume_task(&self, task_id: &str) -> Result<bool, AppError> {
        self.said(format!("resumeTask {task_id}"))
    }
    fn resume_goal_root(&self, root_id: &str) -> Result<bool, AppError> {
        self.said(format!("resumeGoalRoot {root_id}"))
    }
    fn cancel(&self, task_id: &str, reason: TaskCancelReason) -> Result<bool, AppError> {
        self.said(format!("cancel {task_id} {}", reason.as_str()))
    }
    fn cancel_goal_root(&self, root_id: &str, reason: TaskCancelReason) -> Result<bool, AppError> {
        self.said(format!("cancelGoalRoot {root_id} {}", reason.as_str()))
    }
}

struct Goals {
    storage: Rc<GoalStorage>,
    _temp: TempDir,
}

impl Goals {
    fn new(tree: &GoalTree) -> Self {
        let temp = TempDir::new().unwrap();
        let path = format!("{}/goals.db", temp.path());
        let mut storage =
            GoalStorage::new(Db::spawn().unwrap(), path).with_strada_home(temp.path().to_string());
        storage.initialize().unwrap();
        storage.upsert_tree(tree, None).unwrap();
        Self {
            storage: Rc::new(storage),
            _temp: temp,
        }
    }

    fn node(&self, root: &str, id: &str) -> GoalNode {
        self.storage
            .get_tree(root)
            .unwrap()
            .unwrap()
            .nodes
            .get(id)
            .unwrap()
            .clone()
    }
}

fn node(id: &str, parent: Option<&str>, task: &str, status: GoalStatus) -> GoalNode {
    GoalNode {
        id: id.to_owned(),
        parent_id: parent.map(str::to_owned),
        task: task.into(),
        depends_on: Vec::new(),
        depth: if parent.is_some() { 1.0 } else { 0.0 },
        status,
        result: None,
        error: None,
        created_at: 1.0,
        updated_at: 1.0,
        started_at: None,
        completed_at: None,
        retry_count: Some(0.0),
        redecomposition_count: Some(0.0),
        review_status: None,
        review_iterations: None,
    }
}

fn tree(root: &str, nodes: Vec<GoalNode>) -> GoalTree {
    GoalTree {
        root_id: root.to_owned(),
        session_id: "s".to_owned(),
        task_description: "Goal".into(),
        nodes: nodes
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect::<GoalNodes>(),
        created_at: 1.0,
        plan_summary: None,
    }
}

/// `root-1` with the one node `node-1`.
fn one_node(result: Option<&str>, retries: f64, redecompositions: f64) -> Goals {
    let mut one = node("node-1", None, "Step", GoalStatus::Pending);
    one.result = result.map(Into::into);
    one.retry_count = Some(retries);
    one.redecomposition_count = Some(redecompositions);
    Goals::new(&tree("root-1", vec![one]))
}

fn update(status: &str, output: Option<&str>, error: Option<&str>) -> WorkspaceEvent {
    WorkspaceEvent::MonitorTaskUpdate(MonitorTaskUpdate {
        root_id: "root-1".into(),
        node_id: "node-1".into(),
        status: status.into(),
        output: output.map(Into::into),
        error: error.map(Into::into),
        review_status: None,
        agent_id: None,
        phase: None,
        progress: None,
        elapsed: None,
        started_at: None,
        completed_at: None,
        conversation_id: None,
    })
}

fn move_task(root: &str, node: &str, task: &str, status: &str) -> MonitorMoveTask {
    MonitorMoveTask {
        root_id: Some(root.into()),
        node_id: Some(node.into()),
        task_id: Some(task.into()),
        new_status: Some(status.into()),
        new_review_status: None,
        review_status: None,
        from_column: None,
        to_column: None,
    }
}

fn task_ref(task: Option<&str>, root: &str, node: Option<&str>) -> MonitorTaskRef {
    MonitorTaskRef {
        task_id: task.map(Into::into),
        root_id: Some(root.into()),
        node_id: node.map(Into::into),
    }
}

fn text(value: &Option<sb_js::JsString>) -> String {
    value
        .as_ref()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default()
}

/// Whether one of the notifications has this title and severity.
fn told(notes: &[Value], title: &str, severity: &str) -> bool {
    notes
        .iter()
        .any(|n| text_of(n, "title") == title && text_of(n, "severity") == severity)
}

// ─── dashboard/workspace-runtime-bridge.test.ts ──────────────────────────────

const NODE_OUTPUT: &str = "Created Assets/Scripts/Weather/WindService.cs and 3 edit-mode tests.";

#[test]
fn persists_the_output_the_event_carries() {
    logger();
    let bus = workspace_bus();
    let goals = one_node(None, 0.0, 0.0);
    WorkspaceRuntimeBridge::new(
        bus.clone(),
        Some(goals.storage.clone()),
        Rc::new(Manager::default()),
    )
    .start();
    bus.emit(&update("completed", Some(NODE_OUTPUT), None));
    let row = goals.node("root-1", "node-1");
    assert_eq!(row.status, GoalStatus::Completed);
    assert_eq!(text(&row.result), NODE_OUTPUT);
}

#[test]
fn keeps_the_rows_existing_result_when_the_event_carries_none() {
    logger();
    let bus = workspace_bus();
    let goals = one_node(Some(""), 0.0, 0.0);
    WorkspaceRuntimeBridge::new(
        bus.clone(),
        Some(goals.storage.clone()),
        Rc::new(Manager::default()),
    )
    .start();
    bus.emit(&update("executing", None, None));
    let row = goals.node("root-1", "node-1");
    assert_eq!(row.status, GoalStatus::Executing);
    assert_eq!(text(&row.result), "");
}

/// A board for a decomposed goal, re-rooted under the monitor episode.
struct Episode {
    bus: sb_contracts::dashboard::workspace_bus::WorkspaceBus,
    seen: Rc<RefCell<Vec<(&'static str, Value)>>>,
    goals: Goals,
    episode_id: String,
}

fn episode() -> Episode {
    logger();
    let bus = workspace_bus();
    let seen = record(
        &bus,
        &[
            "monitor:dag_init",
            "monitor:task_update",
            "workspace:notification",
        ],
    );
    let step = node(
        "goal_step_1",
        Some("goal_root_1"),
        "Step",
        GoalStatus::Pending,
    );
    let plan = tree(
        "goal_root_1",
        vec![
            node("goal_root_1", None, "Root", GoalStatus::Executing),
            step,
        ],
    );
    let goals = Goals::new(&plan);
    WorkspaceRuntimeBridge::new(
        bus.clone(),
        Some(goals.storage.clone()),
        Rc::new(Manager::default()),
    )
    .start();
    let lifecycle = MonitorLifecycle::new(bus.clone());
    lifecycle.request_start("scope-1", "build the thing".into(), None);
    lifecycle.goal_decomposed("scope-1", &plan, None);
    let board = under(&seen, "monitor:dag_init").pop().unwrap();
    seen.borrow_mut().clear();
    Episode {
        episode_id: text_of(&board, "rootId"),
        bus,
        seen,
        goals,
    }
}

#[test]
fn maps_the_episode_id_to_the_goal_tree_applies_the_move_and_confirms_it_on_the_board() {
    sb_rt::run(async {
        let board = episode();
        assert!(board.episode_id.starts_with("ep-"), "{}", board.episode_id);

        let mut moved = move_task(&board.episode_id, "goal_step_1", "goal_step_1", "completed");
        moved.to_column = Some("done".into());
        board.bus.emit(&WorkspaceEvent::MonitorMoveTask(moved));

        let row = board.goals.node("goal_root_1", "goal_step_1");
        assert_eq!(row.status, GoalStatus::Completed);
        let confirm = under(&board.seen, "monitor:task_update").remove(0);
        assert_eq!(text_of(&confirm, "rootId"), board.episode_id);
        assert_eq!(text_of(&confirm, "nodeId"), "goal_step_1");
        assert_eq!(text_of(&confirm, "status"), "completed");
    })
    .unwrap();
}

#[test]
fn refuses_a_node_that_is_not_on_that_boards_goal_tree_and_says_so() {
    sb_rt::run(async {
        let board = episode();
        board.bus.emit(&WorkspaceEvent::MonitorMoveTask(move_task(
            &board.episode_id,
            "step-0",
            "step-0",
            "completed",
        )));

        let row = board.goals.node("goal_root_1", "goal_step_1");
        assert_eq!(row.status, GoalStatus::Pending);
        assert!(under(&board.seen, "monitor:task_update").is_empty());
        let note = under(&board.seen, "workspace:notification").remove(0);
        assert_eq!(text_of(&note, "severity"), "warning");
    })
    .unwrap();
}

// ─── tests/unit/workspace-runtime-bridge.test.ts ─────────────────────────────

#[test]
fn persists_monitor_task_updates_into_goal_storage() {
    logger();
    let bus = workspace_bus();
    let goals = one_node(Some("checkpoint"), 2.0, 1.0);
    WorkspaceRuntimeBridge::new(
        bus.clone(),
        Some(goals.storage.clone()),
        Rc::new(Manager::default()),
    )
    .start();
    bus.emit(&update("executing", None, None));
    let row = goals.node("root-1", "node-1");
    assert_eq!(row.status, GoalStatus::Executing);
    assert_eq!(text(&row.result), "checkpoint");
    assert_eq!(row.error, None);
    assert_eq!(row.retry_count, Some(2.0));
    assert_eq!(row.redecomposition_count, Some(1.0));
    assert_eq!(row.review_status, Some(ReviewStatus::None));
    assert_eq!(row.review_iterations, Some(0.0));
}

#[test]
fn persists_failure_reasons_from_monitor_task_updates_into_goal_storage() {
    logger();
    let bus = workspace_bus();
    let goals = one_node(Some("checkpoint"), 0.0, 0.0);
    WorkspaceRuntimeBridge::new(
        bus.clone(),
        Some(goals.storage.clone()),
        Rc::new(Manager::default()),
    )
    .start();
    bus.emit(&update("failed", None, Some("Aborted")));
    let row = goals.node("root-1", "node-1");
    assert_eq!(row.status, GoalStatus::Failed);
    assert_eq!(text(&row.result), "checkpoint");
    assert_eq!(text(&row.error), "Aborted");
    assert_eq!(row.review_status, Some(ReviewStatus::None));
}

#[test]
fn routes_retry_and_resume_commands_through_task_manager_and_emits_notifications() {
    let bus = workspace_bus();
    let seen = record(&bus, &["workspace:notification"]);
    let manager = Rc::new(Manager {
        answer: true,
        ..Manager::default()
    });
    WorkspaceRuntimeBridge::new(bus.clone(), None, manager.clone()).start();

    bus.emit(&WorkspaceEvent::MonitorRetryTask(task_ref(
        Some("task-old"),
        "root-1",
        Some("node-2"),
    )));
    bus.emit(&WorkspaceEvent::MonitorResumeTask(task_ref(
        Some("task-old"),
        "root-1",
        None,
    )));

    assert_eq!(
        *manager.calls.borrow(),
        ["retryTask task-old", "resumeTask task-old"]
    );
    let notes = under(&seen, "workspace:notification");
    assert!(told(&notes, "Retry queued", "info"));
    assert!(told(&notes, "Resume queued", "info"));
}

#[test]
fn routes_cancel_commands_through_task_manager_and_prefers_task_attempts_when_provided() {
    let bus = workspace_bus();
    let manager = Rc::new(Manager {
        answer: true,
        ..Manager::default()
    });
    WorkspaceRuntimeBridge::new(bus.clone(), None, manager.clone()).start();

    bus.emit(&WorkspaceEvent::MonitorCancelTask(task_ref(
        Some("task-active"),
        "root-1",
        None,
    )));
    assert_eq!(*manager.calls.borrow(), ["cancel task-active user"]);

    bus.emit(&WorkspaceEvent::MonitorCancelTask(task_ref(
        None, "root-1", None,
    )));
    assert_eq!(manager.calls.borrow()[1], "cancelGoalRoot root-1 user");
}

#[test]
fn routes_move_task_through_goal_storage_and_emits_notification() {
    logger();
    let bus = workspace_bus();
    let seen = record(&bus, &["workspace:notification"]);
    let goals = one_node(Some("data"), 0.0, 0.0);
    WorkspaceRuntimeBridge::new(
        bus.clone(),
        Some(goals.storage.clone()),
        Rc::new(Manager::default()),
    )
    .start();

    let mut moved = move_task("root-1", "node-1", "task-1", "pending");
    moved.from_column = Some("issues".into());
    moved.to_column = Some("backlog".into());
    moved.new_review_status = Some("none".into());
    bus.emit(&WorkspaceEvent::MonitorMoveTask(moved));

    let row = goals.node("root-1", "node-1");
    assert_eq!(row.status, GoalStatus::Pending);
    assert_eq!(text(&row.result), "data");
    assert_eq!(row.error, None);
    assert_eq!(row.review_status, Some(ReviewStatus::None));
    assert!(told(
        &under(&seen, "workspace:notification"),
        "Task moved",
        "info"
    ));
}

// ─── tests/unit/learning-workspace-bridge.test.ts ────────────────────────────

fn bus_of<E: sb_rt::Event + 'static>() -> Bus<E> {
    Bus::new(|error| panic!("{}", error.message), sb_rt::date_now)
}

struct Learning {
    learning: Bus<LearningEvent>,
    daemon: Bus<DaemonEvent>,
    seen: Rc<RefCell<Vec<(&'static str, Value)>>>,
    bridge: LearningWorkspaceBridge,
}

fn learning() -> Learning {
    let learning = bus_of::<LearningEvent>();
    let daemon = bus_of::<DaemonEvent>();
    let workspace = workspace_bus();
    let seen = record(
        &workspace,
        &[
            "monitor:agent_activity",
            "monitor:task_update",
            "workspace:mode_suggest",
        ],
    );
    let bridge = LearningWorkspaceBridge::new(learning.clone(), daemon.clone(), workspace);
    Learning {
        learning,
        daemon,
        seen,
        bridge,
    }
}

fn tool_result(tool: &str, success: bool, timestamp: f64) -> LearningEvent {
    LearningEvent::ToolResult(ToolResultEvent {
        session_id: "sess".into(),
        tool_name: tool.into(),
        input: Object::new().into(),
        output: "content".into(),
        success,
        error_details: None,
        retry_count: None,
        task_run_id: None,
        applied_instinct_ids: None,
        timestamp,
    })
}

fn goal_status(root: &str, node: &str, status: GoalStatus) -> LearningEvent {
    LearningEvent::GoalStatusChanged(GoalLifecycleEvent {
        root_id: root.into(),
        node_id: node.into(),
        status,
        depth: 1.0,
        timestamp: 3000.0,
    })
}

fn goal_started(root: &str, conversation: Option<&str>) -> DaemonEvent {
    DaemonEvent::GoalStarted(GoalStartedEvent {
        root_id: root.into(),
        task_description: "Deploy to production".into(),
        conversation_id: conversation.map(Into::into),
        node_count: 5.0,
        estimated_minutes: None,
        timestamp: 4000.0,
    })
}

fn number_of(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_number)
}

#[test]
fn tool_result_on_the_learning_bus_becomes_agent_activity() {
    let l = learning();
    l.bridge.start();
    l.learning.emit(&tool_result("readFile", true, 1000.0));
    let received = under(&l.seen, "monitor:agent_activity");
    assert_eq!(received.len(), 1);
    assert_eq!(text_of(&received[0], "tool"), "readFile");
    assert_eq!(text_of(&received[0], "action"), "tool_execute");
    assert_eq!(number_of(&received[0], "timestamp"), Some(1000.0));
    assert!(text_of(&received[0], "detail").contains("readFile"));
}

#[test]
fn a_failed_tool_result_maps_to_the_detail() {
    let l = learning();
    l.bridge.start();
    l.learning.emit(&tool_result("writeFile", false, 2000.0));
    let received = under(&l.seen, "monitor:agent_activity");
    assert_eq!(received.len(), 1);
    assert!(text_of(&received[0], "detail").contains("failed"));
}

#[test]
fn goal_status_changed_becomes_a_task_update() {
    let l = learning();
    l.bridge.start();
    l.learning
        .emit(&goal_status("root-abc", "node-xyz", GoalStatus::Completed));
    let received = under(&l.seen, "monitor:task_update");
    assert_eq!(received.len(), 1);
    assert_eq!(text_of(&received[0], "rootId"), "root-abc");
    assert_eq!(text_of(&received[0], "nodeId"), "node-xyz");
    assert_eq!(text_of(&received[0], "status"), "completed");
}

#[test]
fn goal_started_on_the_daemon_bus_suggests_the_monitor_mode() {
    let l = learning();
    l.bridge.start();
    l.daemon.emit(&goal_started("root-1", None));
    let received = under(&l.seen, "workspace:mode_suggest");
    assert_eq!(received.len(), 1);
    assert_eq!(text_of(&received[0], "mode"), "monitor");
    assert!(text_of(&received[0], "reason").contains("Deploy to production"));
}

#[test]
fn goal_started_names_its_conversation_scope_on_the_mode_suggestion() {
    let l = learning();
    l.bridge.start();
    l.daemon.emit(&goal_started("root-2", Some("profile-2")));
    let received = under(&l.seen, "workspace:mode_suggest");
    assert_eq!(text_of(&received[0], "conversationId"), "profile-2");
}

#[test]
fn bridge_stop_removes_all_listeners() {
    let l = learning();
    l.bridge.start();
    l.bridge.stop();
    l.learning.emit(&tool_result("anyTool", true, 5000.0));
    l.learning.emit(&goal_status("r", "n", GoalStatus::Pending));
    l.daemon.emit(&goal_started("r2", None));
    assert!(l.seen.borrow().is_empty());
}

#[test]
fn bridge_handles_missing_optional_fields() {
    let l = learning();
    l.bridge.start();
    l.learning.emit(&tool_result("minTool", true, 9000.0));
    let received = under(&l.seen, "monitor:agent_activity");
    assert_eq!(received.len(), 1);
    assert!(received[0].get("taskId").is_none());
}

#[test]
fn stop_is_idempotent() {
    let l = learning();
    l.bridge.start();
    l.bridge.stop();
    l.bridge.stop();
}

// ─── tests/unit/task-workspace-bridge.test.ts ────────────────────────────────

#[derive(Default)]
struct Feed {
    events: NodeEmitter<TaskManagerEvent, Thrown>,
    /// The one task `getStatus` knows.
    known: Option<(&'static str, TaskScope)>,
}

impl TaskFeed for Feed {
    fn events(&self) -> &NodeEmitter<TaskManagerEvent, Thrown> {
        &self.events
    }

    fn get_status(&self, task_id: &str) -> Result<Option<TaskScope>, AppError> {
        Ok(self
            .known
            .as_ref()
            .filter(|(id, _)| *id == task_id)
            .map(|(_, scope)| scope.clone()))
    }
}

struct Tasks {
    feed: Rc<Feed>,
    seen: Rc<RefCell<Vec<(&'static str, Value)>>>,
    bridge: TaskWorkspaceBridge,
}

impl Tasks {
    fn over(feed: Feed) -> Self {
        let feed = Rc::new(feed);
        let bus = workspace_bus();
        let seen = record(&bus, &["monitor:agent_activity"]);
        let bridge = TaskWorkspaceBridge::new(feed.clone(), bus);
        bridge.start();
        Self { feed, seen, bridge }
    }

    fn new() -> Self {
        Self::over(Feed::default())
    }

    fn emit(&self, event: TaskManagerEvent) {
        self.feed.events.emit(&event).unwrap();
    }

    fn activities(&self) -> Vec<Value> {
        under(&self.seen, "monitor:agent_activity")
    }
}

fn created(id: &str, owner: Option<(&str, &str)>, title: &str) -> TaskManagerEvent {
    TaskManagerEvent::Created {
        id: id.into(),
        chat_id: owner.map(|(chat, _)| chat.into()),
        user_id: owner.map(|(_, user)| user.into()),
        title: Some(title.into()),
        prompt: None,
    }
}

fn failed(id: &str) -> TaskManagerEvent {
    TaskManagerEvent::Failed {
        task_id: id.into(),
        error: "Out of budget".into(),
    }
}

fn progress(id: &str, message: TaskProgressUpdate) -> TaskManagerEvent {
    TaskManagerEvent::Progress {
        task_id: id.into(),
        message,
    }
}

fn blocked(id: &str) -> TaskManagerEvent {
    TaskManagerEvent::Blocked {
        task_id: id.into(),
        checkpoint: "Needs approval".into(),
    }
}

#[test]
fn forwards_task_created_as_agent_activity() {
    let t = Tasks::new();
    let mut event = created("task_1", None, "Fix bug");
    if let TaskManagerEvent::Created { prompt, .. } = &mut event {
        *prompt = Some("fix the bug".into());
    }
    t.emit(event);
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "action"), "task_created");
    assert_eq!(text_of(&activities[0], "taskId"), "task_1");
    assert!(text_of(&activities[0], "detail").contains("Fix bug"));
}

#[test]
fn forwards_task_completed_as_agent_activity() {
    let t = Tasks::new();
    t.emit(TaskManagerEvent::Completed {
        task_id: "task_2".into(),
    });
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "action"), "task_completed");
    assert_eq!(text_of(&activities[0], "taskId"), "task_2");
}

#[test]
fn forwards_task_failed_as_agent_activity() {
    let t = Tasks::new();
    t.emit(failed("task_3"));
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "action"), "task_failed");
    assert!(text_of(&activities[0], "detail").contains("Out of budget"));
}

#[test]
fn forwards_task_blocked_as_agent_activity() {
    let t = Tasks::new();
    t.emit(blocked("task_4"));
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "action"), "task_blocked");
}

#[test]
fn forwards_task_cancelled_as_agent_activity() {
    let t = Tasks::new();
    t.emit(TaskManagerEvent::Cancelled {
        task_id: "task_5".into(),
    });
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "action"), "task_cancelled");
}

#[test]
fn forwards_task_progress_as_agent_activity() {
    let t = Tasks::new();
    t.emit(progress(
        "task_6",
        TaskProgressUpdate::Text("Analyzing files".into()),
    ));
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "action"), "task_progress");
    assert_eq!(text_of(&activities[0], "detail"), "Analyzing files");
}

#[test]
fn forwards_task_progress_with_a_structured_message() {
    let t = Tasks::new();
    t.emit(progress(
        "task_7",
        TaskProgressUpdate::Signal(TaskProgressSignal {
            kind: TaskProgressKind::Analysis,
            message: "Running".into(),
            user_summary: Some("Analyzing project".into()),
            reason: None,
            files: None,
            tool_names: None,
            delegation_type: None,
        }),
    ));
    let activities = t.activities();
    assert_eq!(activities.len(), 1);
    assert_eq!(text_of(&activities[0], "detail"), "Running");
}

#[test]
fn task_bridge_stop_removes_all_listeners() {
    let t = Tasks::new();
    t.bridge.stop();
    t.emit(created("task_8", None, "Should not appear"));
    assert!(t.activities().is_empty());
}

#[test]
fn names_the_task_owners_scope_on_every_frame_of_a_task_it_saw_created() {
    let t = Tasks::new();
    t.emit(created("task_9", Some(("chat-9", "profile-9")), "Fix it"));
    t.emit(progress(
        "task_9",
        TaskProgressUpdate::Text("Reading files".into()),
    ));
    t.emit(blocked("task_9"));
    t.emit(failed("task_9"));
    let scopes: Vec<String> = t
        .activities()
        .iter()
        .map(|a| text_of(a, "conversationId"))
        .collect();
    assert_eq!(scopes, ["profile-9"; 4]);
}

#[test]
fn asks_the_task_manager_for_the_scope_of_a_task_it_did_not_see_created() {
    let t = Tasks::over(Feed {
        known: Some((
            "task_10",
            TaskScope {
                chat_id: "chat-10".into(),
                user_id: Some("profile-10".into()),
            },
        )),
        ..Feed::default()
    });
    t.emit(failed("task_10"));
    t.emit(failed("task_unknown"));
    let activities = t.activities();
    assert_eq!(text_of(&activities[0], "conversationId"), "profile-10");
    // Nothing to attribute it to: no scope is invented.
    assert!(activities[1].get("conversationId").is_none());
}
