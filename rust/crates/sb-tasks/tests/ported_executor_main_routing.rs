//! `src/tasks/background-executor.test.ts`, "BackgroundExecutor - Pre-decomposed Tree Path".
//! `aiProvider` and `channel` are passed `undefined` there and the port has neither option.
//! The mock goal storage is never asserted on, so there is none.

#![allow(clippy::unwrap_used)]

mod bg;
mod executor_fakes;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Mutex;

use executor_fakes::{Fake, virtual_run};
use sb_agent::agents::orchestrator::SupervisorAdmissionReason;
use sb_contracts::AppError;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease;
use sb_contracts::agents::providers::provider_core_interface::{MessageContent, UserContent};
use sb_contracts::agents::supervisor::supervisor_types::{OnWorkerUsage, WorkerRunMode};
use sb_contracts::channels::channel_messages_interface::{Attachment, AttachmentType};
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::tasks::orchestrator_contract::ProgressSink;
use sb_contracts::tasks::types::{SupervisorMode, Task, TaskStatus};
use sb_contracts::traits::MonitorSink;
use sb_contracts::types::index::ImageSource;
use sb_js::JsString;
use sb_js::json::Value;
use sb_rt::{AbortController, Bus, BusListener, Handled};
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, BackgroundExecutorOptions, ExecutorTasks, WorkerRunOutput, WorkerRunParams,
};

// ─── Mocks of this block ────────────────────────────────────────────────────

/// `createMockDaemonEventBus()`: keeps every goal event emitted.
#[derive(Clone)]
struct Events {
    bus: Bus<DaemonEvent>,
    seen: Rc<RefCell<Vec<DaemonEvent>>>,
}

fn events() -> Events {
    let bus = Bus::<DaemonEvent>::new(|_| {}, sb_rt::date_now);
    let seen: Rc<RefCell<Vec<DaemonEvent>>> = Rc::default();
    for name in ["goal:started", "goal:complete", "goal:failed"] {
        let seen = seen.clone();
        let listener: BusListener<DaemonEvent> = Rc::new(move |event: &DaemonEvent| {
            seen.borrow_mut().push(event.clone());
            Handled::Done(Ok(()))
        });
        bus.on(name, &listener);
    }
    Events { bus, seen }
}

/// `createMockMonitorLifecycle()`: each call with its arguments.
#[derive(Default)]
struct Monitor {
    calls: RefCell<Vec<(&'static str, String)>>,
    trees: RefCell<Vec<GoalTree>>,
}

impl Monitor {
    fn call(&self, name: &'static str, args: String) -> Result<(), AppError> {
        self.calls.borrow_mut().push((name, args));
        Ok(())
    }

    fn of(&self, name: &str) -> Vec<String> {
        let calls = self.calls.borrow();
        let named = calls.iter().filter(|(n, _)| *n == name);
        named.map(|(_, args)| args.clone()).collect()
    }
}

impl MonitorSink for Monitor {
    fn request_start(
        &self,
        scope: String,
        message: sb_js::JsString,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "requestStart",
            format!("{scope}|{}|{monitor:?}", message.to_string_lossy()),
        )
    }
    fn join_episode(
        &self,
        scope: String,
        message: sb_js::JsString,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call(
            "joinEpisode",
            format!("{scope}|{}|{monitor:?}", message.to_string_lossy()),
        )
    }
    fn goal_decomposed(
        &self,
        scope: String,
        tree: GoalTree,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.trees.borrow_mut().push(tree);
        self.call("goalDecomposed", format!("{scope}|{monitor:?}"))
    }
    fn goal_restructured(
        &self,
        scope: String,
        _: GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.call("goalRestructured", scope)
    }
    fn request_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call("requestEnd", format!("{scope}|{failed:?}|{monitor:?}"))
    }
    fn join_episode_end(
        &self,
        scope: String,
        failed: Option<bool>,
        monitor: Option<String>,
    ) -> Result<(), AppError> {
        self.call("joinEpisodeEnd", format!("{scope}|{failed:?}|{monitor:?}"))
    }
    fn step_batch(
        &self,
        scope: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        self.call("stepBatch", scope)
    }
}

/// A task manager that only says whether foreground work is active.
struct Foreground;

impl ExecutorTasks for Foreground {
    fn update_status(&self, _: &str, _: TaskStatus) -> Result<(), AppError> {
        Ok(())
    }
    fn complete(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn fail(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn block(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn append_task_notice(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    fn retry_goal_root(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn replan_goal_root(&self, _: &str, _: &[JsString]) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn retry_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn list_tasks(&self, _: &str, _: f64) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn get_status(&self, _: &str) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn has_active_foreground_tasks(&self) -> Result<bool, AppError> {
        Ok(true)
    }
}

/// The options the cases of this block build their executor with.
fn options(mocks: &bg::Mocks, events: &Events) -> BackgroundExecutorOptions {
    let mut options = mocks.options();
    options.daemon_event_bus = Some(events.bus.clone());
    options
}

fn build(options: BackgroundExecutorOptions, manager: &Rc<Fake>) -> BackgroundExecutor {
    bg::executor_with(options, manager)
}

fn image(name: &str, data: &str) -> Vec<Attachment> {
    let bytes = data.as_bytes().to_vec();
    vec![Attachment {
        r#type: AttachmentType::Image,
        name: name.to_owned(),
        url: None,
        size: Some(bytes.len() as f64),
        data: Some(bytes),
        mime_type: Some("image/png".to_owned()),
    }]
}

/// `createTestTask(goalTree)`.
fn planned(tree: &GoalTree) -> Task {
    bg::task_with(|t| t.goal_tree = Some(tree.clone()))
}

async fn completed_with(manager: &Rc<Fake>, text: &str) {
    bg::wait_for("complete", || manager.texts("complete") == [text]).await;
    assert_eq!(manager.ids("complete"), ["task_test123"]);
}

fn none_of(manager: &Fake, methods: &[&str]) {
    for method in methods {
        assert_eq!(manager.count(method), 0, "{method} was called");
    }
}

fn is_lease(got: Option<&Rc<dyn WorkspaceLease>>, lease: &Rc<bg::Lease>) -> bool {
    let lease: Rc<dyn WorkspaceLease> = lease.clone();
    got.is_some_and(|got| Rc::ptr_eq(got, &lease))
}

fn supervised_run(output: &str, succeeded: f64) -> bg::Mocks {
    let mocks = bg::Mocks::new();
    mocks
        .admit
        .resolve(bg::supervised(bg::supervisor_result(output, succeeded)));
    mocks
}

/// The mock whose admission first calls `onGoalDecomposed(tree)`.
fn decomposing_run(
    tree: &GoalTree,
    result: sb_contracts::supervisor::supervisor_types::SupervisorResult,
) -> bg::Mocks {
    let mocks = bg::Mocks::new();
    let tree = tree.clone();
    mocks.admit.answer_with(move |params| {
        if let Some(decomposed) = &params.on_goal_decomposed
            && let Err(error) = decomposed(tree.clone())
        {
            return std::future::ready(Err(error));
        }
        std::future::ready(Ok(bg::supervised(result.clone())))
    });
    mocks
}

// ─── Cases ──────────────────────────────────────────────────────────────────

#[test]
fn a_full_supervisor_failure_replans_instead_of_replaying_the_same_tree_codex_2026_09_12_r2() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mut failure = bg::supervisor_result("No node succeeded: 1 failed, 2 skipped", 0.0);
        failure.success = false;
        failure.total_nodes = 3.0;
        failure.failed = 1.0;
        failure.skipped = 2.0;
        failure.node_results = vec![sb_contracts::supervisor::supervisor_types::NodeResult {
            node_id: "n1".into(),
            status: sb_contracts::supervisor::supervisor_types::NodeStatus::Failed,
            output: bg::js("REQUIRED EVIDENCE MISSING"),
            blocked_reason: None,
            artifacts: Vec::new(),
            tool_results: Vec::new(),
            provider: String::new(),
            model: String::new(),
            cost: 0.0,
            duration: 0.0,
            terminal_key: None,
            infrastructure_fault: None,
        }];
        let mocks = decomposing_run(&tree, failure);
        let manager = bg::manager();
        let executor = build(options(&mocks, &events()), &manager);
        executor.stub_methods(|m| {
            m.all_providers_cooling_down_ms = Some(Rc::new(|| 0.0));
            m.completed_node_count = Some(Rc::new(|| Some(0.0)));
        });
        let rounds = {
            let manager = manager.clone();
            move || manager.count("retry_goal_root") + manager.count("replan_goal_root")
        };

        let _ = bg::enqueue(&executor, planned(&tree));
        bg::wait_for("the first round", || rounds() > 0).await;
        // The first full failure is worth one retry…
        assert_eq!(manager.count("retry_goal_root"), 1);

        let _ = bg::enqueue(&executor, planned(&tree));
        bg::wait_for("the second round", || rounds() > 1).await;
        // …and a second round that completed nothing changes the PLAN.
        assert_eq!(manager.count("replan_goal_root"), 1);
    });
}

#[test]
fn routes_pre_decomposed_goaltree_through_supervisor_when_available() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mocks = supervised_run("supervisor task done", 2.0);
        let manager = bg::manager();
        let planner = bg::Planner::new();
        let mut options = options(&mocks, &events());
        options.decomposer = Some(planner.decomposer.clone());
        let executor = build(options, &manager);
        let _ = bg::enqueue(&executor, planned(&tree));

        completed_with(&manager, "supervisor task done").await;
        none_of(&manager, &["fail"]);
        let asked = mocks.admit.call(0);
        assert_eq!(asked.prompt, bg::js("Do something complex"));
        assert_eq!(asked.goal_tree.as_ref(), Some(&tree));
        planner.never_decomposed().await;
    });
}

#[test]
fn integrates_milestone_branches_only_after_the_lease_has_been_written_back() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mocks = supervised_run("done", 1.0);
        let lease = bg::Lease::new("lease-task", "/tmp/task-lease");
        lease.commits_as(WorkspaceCommitResult {
            written: vec!["Assets/Scenes/Observatory.unity".into()],
            ..bg::commit_result()
        });
        let order = lease.order.clone();
        let mut options = options(&mocks, &events());
        options.workspace_lease_manager = Some(bg::Leases::of(&lease));
        let executor = BackgroundExecutor::new(options);
        executor.stub_methods(|m| {
            let order = order.clone();
            m.integrate_milestone_branches = Some(Rc::new(move || {
                order.borrow_mut().push("integrate".into());
            }));
        });
        executor.set_task_manager(bg::manager());
        let _ = bg::enqueue(&executor, planned(&tree));
        bg::wait_for("integrate", || {
            order.borrow().iter().any(|step| step == "integrate")
        })
        .await;
        assert_eq!(*order.borrow(), ["commit", "release", "integrate"]);
    });
}

#[test]
fn promises_per_node_workspaces_to_the_supervisor_only_when_it_owns_a_lease_manager() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mocks = supervised_run("done", 1.0);
        let lease = bg::Lease::new("lease-task", "/tmp/task-lease");
        let mut with_leases = options(&mocks, &events());
        with_leases.workspace_lease_manager = Some(bg::Leases::of(&lease));
        let with_manager = build(with_leases, &bg::manager());
        let _ = bg::enqueue(&with_manager, planned(&tree));
        bg::wait_for("the first admission", || mocks.admit.count() == 1).await;
        let asked = mocks.admit.call(0);
        assert_eq!(asked.node_workspaces.map(|n| n.as_str()), Some("per-node"));
        assert!(is_lease(asked.workspace_lease.as_ref(), &lease));

        let mut real_tree = planned(&tree);
        real_tree.workspace_policy = Some(sb_contracts::tasks::types::TaskWorkspacePolicy::None);
        let _ = bg::enqueue(&with_manager, real_tree);
        bg::wait_for("the second admission", || mocks.admit.count() == 2).await;
        assert!(
            mocks.admit.call(1).node_workspaces.is_none(),
            "a real-tree repair must not be promised worktrees"
        );

        let without_manager = build(options(&mocks, &events()), &bg::manager());
        let _ = bg::enqueue(&without_manager, planned(&tree));
        bg::wait_for("the third admission", || mocks.admit.count() == 3).await;
        assert!(
            mocks.admit.call(2).node_workspaces.is_none(),
            "no lease manager: nothing could replace the withheld lease"
        );
    });
}

#[test]
fn routes_top_level_complex_tasks_through_supervisor_even_without_a_prebuilt_goal_tree() {
    virtual_run(async {
        let prompt =
            "Audit the architecture, split the work across providers, and reconcile the findings";
        let mocks = supervised_run("supervisor handled complex task", 3.0);
        let manager = bg::manager();
        let planner = bg::Planner::new();
        let mut options = options(&mocks, &events());
        options.decomposer = Some(planner.decomposer.clone());
        let executor = build(options, &manager);
        let _ = bg::enqueue(&executor, bg::task_with(|t| t.prompt = bg::js(prompt)));

        completed_with(&manager, "supervisor handled complex task").await;
        let asked = mocks.admit.call(0);
        assert_eq!(asked.prompt, bg::js(prompt));
        assert!(asked.goal_tree.is_none());
        assert_eq!(asked.task_run_id.as_deref(), Some("task_test123"));
        assert_eq!(mocks.runner.count(), 0);
        planner.never_decomposed().await;
    });
}

#[test]
fn keeps_image_backed_queued_goal_tasks_on_the_shared_supervisor_path_when_admission_succeeds() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let attachments = image("layout.png", "png-data");
        let mocks = supervised_run("supervisor handled image-backed goal", 2.0);
        let manager = bg::manager();
        let executor = build(options(&mocks, &events()), &manager);
        let mut task = planned(&tree);
        task.attachments = Some(attachments.clone());
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "supervisor handled image-backed goal").await;
        let asked = mocks.admit.call(0);
        assert_eq!(asked.prompt, bg::js("Do something complex"));
        assert_eq!(asked.goal_tree.as_ref(), Some(&tree));
        assert_eq!(asked.attachments, Some(attachments));
        assert_eq!(asked.task_run_id.as_deref(), Some("task_test123"));
        assert_eq!(mocks.runner.count(), 0);
        none_of(&manager, &["fail", "block"]);
    });
}

#[test]
fn falls_back_to_a_direct_worker_for_rich_input_goal_trees_when_supervisor_declines_them() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let attachments = image("layout.png", "png-data");
        let mocks = bg::Mocks::new();
        mocks
            .admit
            .resolve(bg::direct(SupervisorAdmissionReason::Busy));
        let manager = bg::manager();
        let executor = build(options(&mocks, &events()), &manager);
        let mut task = planned(&tree);
        task.attachments = Some(attachments.clone());
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "task done").await;
        let run = mocks.runner.call(0);
        assert_eq!(run.prompt(), "Do something complex");
        assert_eq!(run.request.attachments, Some(attachments));
        assert_eq!(run.request.supervisor_mode, Some(SupervisorMode::Off));
        assert_eq!(mocks.runner.count(), 1);
        none_of(&manager, &["fail", "block"]);
    });
}

#[test]
fn blocks_queued_goal_tasks_when_supervisor_returns_a_partial_result() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mut partial =
            bg::supervisor_result("Completed:\nstep 1\n\nSkipped:\n[step-2] skipped", 1.0);
        partial.success = false;
        partial.partial = true;
        partial.total_nodes = 2.0;
        partial.skipped = 1.0;
        let mocks = decomposing_run(&tree, partial);
        let events = events();
        let manager = bg::manager();
        // `retryGoalRoot: vi.fn()` answers nothing.
        manager.handle(|on| on.goal_root = Some(Rc::new(|_| Ok(None))));
        let executor = build(options(&mocks, &events), &manager);
        let _ = bg::enqueue(&executor, planned(&tree));

        // The block says the goal is being retried, and is written before the retry is
        // submitted (a task still running cannot be retried).
        bg::wait_for("block", || manager.count("block") > 0).await;
        bg::settle().await;
        assert_eq!(
            manager.texts("block"),
            [
                "Completed:\nstep 1\n\nSkipped:\n[step-2] skipped\n\nRetrying automatically now (automatic retry 1); finished steps are kept."
            ]
        );
        assert_eq!(manager.ids("block"), ["task_test123"]);
        let root = tree.root_id.to_string();
        assert_eq!(manager.ids("retry_goal_root"), std::slice::from_ref(&root));
        assert!(manager.position("block", 0) < manager.position("retry_goal_root", 0));
        none_of(&manager, &["complete", "fail"]);
        let failed = events.seen.borrow().iter().any(|event| {
            matches!(event, DaemonEvent::GoalFailed(e)
                if e.root_id == root
                    && e.error == bg::js("Goal execution blocked"))
        });
        assert!(failed, "no goal:failed for the blocked goal");
    });
}

fn monitored(
    tree: &GoalTree,
    output: &str,
    manager: &Rc<Fake>,
) -> (BackgroundExecutor, Rc<Monitor>) {
    let mocks = decomposing_run(tree, bg::supervisor_result(output, 2.0));
    let monitor = Rc::new(Monitor::default());
    let executor = BackgroundExecutor::new(options(&mocks, &events()));
    executor.set_monitor_lifecycle(monitor.clone());
    executor.set_task_manager(manager.clone());
    (executor, monitor)
}

#[test]
fn keeps_queued_supervisor_monitor_lifecycle_on_the_conversation_scope() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let manager = bg::manager();
        let (executor, monitor) = monitored(&tree, "supervisor task done", &manager);
        let mut task = planned(&tree);
        task.chat_id = "chat-monitor".into();
        task.conversation_id = Some("thread-7".into());
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "supervisor task done").await;
        bg::settle().await;
        // A top-level task (no monitorScope) is its own whole-goal root.
        assert_eq!(
            monitor.of("requestStart"),
            ["thread-7|Do something complex|None"]
        );
        assert_eq!(monitor.of("joinEpisode"), Vec::<String>::new());
        assert_eq!(monitor.of("goalDecomposed"), ["thread-7|None"]);
        assert_eq!(*monitor.trees.borrow(), [tree]);
        assert_eq!(monitor.of("requestEnd"), ["thread-7|Some(false)|None"]);
        assert_eq!(monitor.of("joinEpisodeEnd"), Vec::<String>::new());
    });
}

#[test]
fn a_sub_goal_task_with_a_parent_monitorscope_joins_the_parent_episode_no_new_conversation() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let manager = bg::manager();
        let (executor, monitor) = monitored(&tree, "sub-goal done", &manager);
        let mut task = planned(&tree);
        task.chat_id = "worker-chat".into();
        task.conversation_id = Some("worker-thread".into());
        task.monitor_scope = Some("parent-goal-scope".into());
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "sub-goal done").await;
        bg::settle().await;
        // The sub-goal run JOINs the parent episode and settles via joinEpisodeEnd.
        assert_eq!(
            monitor.of("joinEpisode"),
            ["worker-thread|Do something complex|Some(\"parent-goal-scope\")"]
        );
        assert_eq!(monitor.of("requestStart"), Vec::<String>::new());
        assert_eq!(
            monitor.of("goalDecomposed"),
            ["worker-thread|Some(\"parent-goal-scope\")"]
        );
        assert_eq!(*monitor.trees.borrow(), [tree]);
        assert_eq!(
            monitor.of("joinEpisodeEnd"),
            ["worker-thread|Some(false)|Some(\"parent-goal-scope\")"]
        );
        assert_eq!(monitor.of("requestEnd"), Vec::<String>::new());
    });
}

#[test]
fn emits_goal_lifecycle_events_for_queued_supervisor_executions() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mocks = decomposing_run(&tree, bg::supervisor_result("supervisor task done", 2.0));
        let events = events();
        let manager = bg::manager();
        let executor = build(options(&mocks, &events), &manager);
        let _ = bg::enqueue(&executor, planned(&tree));

        completed_with(&manager, "supervisor task done").await;
        bg::settle().await;
        let root = tree.root_id.to_string();
        // dashboard#3: whose goal it is travels with the description.
        let started = events.seen.borrow().iter().any(|event| {
            matches!(event, DaemonEvent::GoalStarted(e)
                if e.root_id == root
                    && e.task_description == tree.task_description
                    && e.conversation_id.as_deref() == Some("chat1"))
        });
        assert!(started);
        let finished = events.seen.borrow().iter().any(|event| {
            matches!(event, DaemonEvent::GoalComplete(e)
                if e.root_id == root
                    && e.task_description == tree.task_description
                    && e.success_count == 2.0)
        });
        assert!(finished);
    });
}

#[test]
fn supervisormode_off_runs_as_one_agent_no_admission_call_no_task_lease_even_for_a_long_prompt_2026_09_09()
 {
    virtual_run(async {
        let mocks = bg::Mocks::new();
        let lease = bg::Lease::new("lease", "/tmp/lease");
        let leases = bg::Leases::of(&lease);
        let mut options = mocks.options();
        let planner = bg::Planner::new();
        planner.wants(bg::LONG_PROMPT);
        options.decomposer = Some(planner.decomposer.clone());
        options.workspace_lease_manager = Some(leases.clone());
        let manager = bg::manager();
        let executor = build(options, &manager);
        let task = bg::task_with(|t| {
            t.prompt = bg::js(bg::LONG_PROMPT);
            t.supervisor_mode = Some(SupervisorMode::Off);
        });
        let _ = bg::enqueue(&executor, task);
        bg::wait_for("complete", || manager.count("complete") > 0).await;

        assert_eq!(mocks.admit.count(), 0);
        // No task-level lease; the worker envelope's own lease is still fine.
        let requests = leases.requests.borrow();
        let labels: Vec<&str> = requests.iter().filter_map(|r| r.label.as_deref()).collect();
        assert!(!labels.contains(&"task-task_test123"));
        assert_eq!(labels.len(), requests.len());
        assert!(labels.iter().all(|l| l.ends_with("-worker-task_test123")));
    });
}

#[test]
fn routes_to_direct_worker_when_task_has_no_goaltree_even_if_shoulddecompose_returns_true() {
    virtual_run(async {
        let mocks = bg::Mocks::new();
        let mut options = mocks.options();
        let planner = bg::Planner::new();
        planner.wants(bg::LONG_PROMPT);
        options.decomposer = Some(planner.decomposer.clone());
        let manager = bg::manager();
        let executor = build(options, &manager);
        let _ = bg::enqueue(
            &executor,
            bg::task_with(|t| t.prompt = bg::js(bg::LONG_PROMPT)),
        );
        bg::wait_for("complete", || manager.count("complete") > 0).await;

        none_of(&manager, &["fail"]);
        // Supervisor admission is still evaluated.
        assert!(mocks.admit.count() > 0);
        planner.never_decomposed().await;
        assert!(mocks.runner.count() > 0);
    });
}

#[test]
fn defers_runnable_daemon_queue_entries_while_foreground_work_is_active() {
    virtual_run(async {
        let mocks = bg::Mocks::new();
        let executor = BackgroundExecutor::new(options(&mocks, &events()));
        executor.set_task_manager(Rc::new(Foreground));
        let sink: ProgressSink = Rc::new(|_| Ok(()));
        let daemon = bg::task_with(|t| {
            t.id = "task_daemon".into();
            t.origin = Some(TaskOrigin::Daemon);
            t.chat_id = "daemon".into();
            t.channel_type = "daemon".into();
        });
        let user = bg::task_with(|t| {
            t.id = "task_user".into();
            t.origin = Some(TaskOrigin::User);
            t.chat_id = "chat-user".into();
        });
        for task in [daemon, user] {
            let signal = AbortController::new().signal().clone();
            executor.push_queued_for_tests(task, signal, sink.clone());
        }

        assert_eq!(
            executor.find_next_runnable_index_for_tests().unwrap(),
            Some(1)
        );
        executor.remove_queued_for_tests(1);
        assert_eq!(executor.find_next_runnable_index_for_tests().unwrap(), None);
    });
}

#[test]
fn re_enters_shared_planning_for_rich_input_tasks_that_were_goal_planned_without_a_persisted_tree()
{
    virtual_run(async {
        let prompt = "Inspect this screenshot and explain the layout bug";
        let attachments = image("layout.png", "png-data");
        let mocks = supervised_run("supervisor handled grounded rich task", 1.0);
        let manager = bg::manager();
        let planner = bg::Planner::new();
        let mut options = options(&mocks, &events());
        options.decomposer = Some(planner.decomposer.clone());
        let executor = build(options, &manager);
        let task = bg::task_with(|t| {
            t.prompt = bg::js(prompt);
            t.force_shared_planning = Some(true);
            t.attachments = Some(attachments.clone());
        });
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "supervisor handled grounded rich task").await;
        let asked = mocks.admit.call(0);
        assert_eq!(asked.prompt, bg::js(prompt));
        assert!(asked.goal_tree.is_none());
        assert_eq!(asked.attachments, Some(attachments));
        assert_eq!(asked.task_run_id.as_deref(), Some("task_test123"));
        assert_eq!(mocks.runner.count(), 0);
        planner.never_decomposed().await;
    });
}

#[test]
fn preserves_queued_multimodal_usercontent_when_rich_input_has_no_attachment_mirror() {
    virtual_run(async {
        let prompt = "Inspect this screenshot and explain the layout bug";
        let content = UserContent::Blocks(vec![
            MessageContent::Text {
                text: bg::js(prompt),
            },
            MessageContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "cG5nLWRhdGE=".into(),
                },
            },
        ]);
        let mocks = bg::Mocks::new();
        mocks
            .admit
            .resolve(bg::direct(SupervisorAdmissionReason::MultimodalPassthrough));
        let manager = bg::manager();
        let planner = bg::Planner::new();
        let mut options = options(&mocks, &events());
        options.decomposer = Some(planner.decomposer.clone());
        let executor = build(options, &manager);
        let task = bg::task_with(|t| {
            t.prompt = bg::js(prompt);
            t.force_shared_planning = Some(true);
            t.user_content = Some(content.clone());
        });
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "task done").await;
        let asked = mocks.admit.call(0);
        assert_eq!(asked.user_content, Some(content.clone()));
        assert!(asked.attachments.is_none());
        let run = mocks.runner.call(0);
        assert_eq!(run.prompt(), prompt);
        assert_eq!(run.request.user_content, Some(Some(content)));
        assert_eq!(run.request.supervisor_mode, Some(SupervisorMode::Off));
        planner.never_decomposed().await;
    });
}

#[test]
fn falls_back_to_direct_worker_when_supervisor_declines_a_pre_decomposed_goaltree() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mocks = bg::Mocks::new();
        let manager = bg::manager();
        let planner = bg::Planner::new();
        let mut options = options(&mocks, &events());
        options.decomposer = Some(planner.decomposer.clone());
        let executor = build(options, &manager);
        let _ = bg::enqueue(&executor, planned(&tree));

        completed_with(&manager, "task done").await;
        none_of(&manager, &["fail"]);
        let asked = mocks.admit.call(0);
        assert_eq!(asked.prompt, bg::js("Do something complex"));
        assert_eq!(asked.goal_tree.as_ref(), Some(&tree));
        planner.never_decomposed().await;
        // With direct_goal_execution removed, the task goes through direct_worker.
        assert!(mocks.runner.count() > 0);
    });
}

/// A goal task with this image that admission declines: asked with the tree and the image,
/// then run once by one agent.
async fn declined_with_image(manager: Rc<Fake>, name: &str, data: &str) {
    let tree = bg::goal_tree();
    let attachments = image(name, data);
    let mocks = bg::Mocks::new();
    let executor = build(options(&mocks, &events()), &manager);
    let mut task = planned(&tree);
    task.attachments = Some(attachments.clone());
    let _ = bg::enqueue(&executor, task);

    completed_with(&manager, "task done").await;
    let asked = mocks.admit.call(0);
    assert_eq!(asked.prompt, bg::js("Do something complex"));
    assert_eq!(asked.goal_tree.as_ref(), Some(&tree));
    assert_eq!(asked.attachments.as_ref(), Some(&attachments));
    assert_eq!(asked.task_run_id.as_deref(), Some("task_test123"));
    let run = mocks.runner.call(0);
    assert_eq!(run.prompt(), "Do something complex");
    assert_eq!(run.request.attachments, Some(attachments));
    assert_eq!(run.request.supervisor_mode, Some(SupervisorMode::Off));
    assert_eq!(mocks.runner.count(), 1);
}

#[test]
fn keeps_image_backed_goal_tasks_on_the_direct_worker_path_when_supervisor_declines_them() {
    virtual_run(declined_with_image(bg::manager(), "layout.png", "png"));
}

#[test]
fn routes_queued_pre_decomposed_tasks_through_supervisor_before_inline_goal_execution() {
    virtual_run(async {
        let tree = bg::goal_tree();
        let mocks = supervised_run("supervisor handled queued task", 2.0);
        let manager = bg::manager();
        let executor = build(options(&mocks, &events()), &manager);
        let _ = bg::enqueue(&executor, planned(&tree));

        completed_with(&manager, "supervisor handled queued task").await;
        let asked = mocks.admit.call(0);
        assert_eq!(asked.prompt, bg::js("Do something complex"));
        assert_eq!(asked.goal_tree.as_ref(), Some(&tree));
        assert_eq!(mocks.runner.count(), 0);
        none_of(&manager, &["fail", "block"]);
    });
}

#[test]
fn acquires_a_task_scoped_workspace_before_queued_supervisor_routing_and_releases_it_after_completion()
 {
    virtual_run(async {
        let tree = bg::goal_tree();
        let lease = bg::Lease::new("lease-task", "/tmp/task-lease");
        let leases = bg::Leases::of(&lease);
        let mocks = bg::Mocks::new();
        // `reason: "fallback"`: a direct_worker answer of no known reason.
        mocks
            .admit
            .resolve(bg::direct(SupervisorAdmissionReason::Unavailable));
        let mut options = options(&mocks, &events());
        options.workspace_lease_manager = Some(leases.clone());
        let manager = bg::manager();
        let executor = build(options, &manager);
        let mut task = planned(&tree);
        task.attachments = Some(image("layout.png", "png"));
        let _ = bg::enqueue(&executor, task);

        completed_with(&manager, "task done").await;
        bg::settle().await;
        let requests = leases.requests.borrow();
        assert!(requests.iter().any(|r| {
            r.label.as_deref() == Some("task-task_test123")
                && r.worker_id.as_deref() == Some("task_test123")
                && r.source_root.is_none()
                && !r.force_temp_copy
        }));
        assert!(is_lease(
            mocks.admit.call(0).workspace_lease.as_ref(),
            &lease
        ));
        let run = mocks.runner.call(0);
        assert_eq!(run.prompt(), "Do something complex");
        assert!(is_lease(run.request.workspace_lease.as_ref(), &lease));
        assert_eq!(lease.releases.get(), 1);
    });
}

#[test]
fn routes_queued_decomposable_tasks_through_supervisor_before_calling_the_decomposer() {
    virtual_run(async {
        let mocks = supervised_run("supervisor handled decomposable task", 2.0);
        let mut options = options(&mocks, &events());
        let planner = bg::Planner::new();
        planner.wants(bg::LONG_PROMPT);
        options.decomposer = Some(planner.decomposer.clone());
        let manager = bg::manager();
        let executor = build(options, &manager);
        let _ = bg::enqueue(
            &executor,
            bg::task_with(|t| t.prompt = bg::js(bg::LONG_PROMPT)),
        );

        completed_with(&manager, "supervisor handled decomposable task").await;
        assert_eq!(mocks.admit.call(0).prompt, bg::js(bg::LONG_PROMPT));
        planner.never_decomposed().await;
        assert_eq!(mocks.runner.count(), 0);
    });
}

#[test]
fn keeps_vision_backed_queued_tasks_on_the_direct_worker_path_instead_of_executing_the_prebuilt_tree()
 {
    virtual_run(declined_with_image(bg::manager(), "design.png", "png-data"));
}

#[test]
fn does_not_overwrite_cancelled_tasks_back_to_executing_when_already_aborted() {
    virtual_run(async {
        let mocks = bg::Mocks::new();
        let manager = bg::manager();
        let executor = mocks.executor(&manager);
        let controller = AbortController::new();
        controller.abort(sb_rt::AbortReason::Other("aborted".into()));
        let progressed = Rc::new(Cell::new(0));
        let sink: ProgressSink = {
            let progressed = progressed.clone();
            Rc::new(move |_| {
                progressed.set(progressed.get() + 1);
                Ok(())
            })
        };
        executor
            .enqueue(bg::test_task(), controller.signal().clone(), sink)
            .unwrap();

        sb_rt::sleep(50.0).await;
        bg::settle().await;
        none_of(&manager, &["update_status", "complete", "fail"]);
        assert_eq!(progressed.get(), 0);
    });
}

fn chat_task(id: &str, chat: &str, channel: &str) -> Task {
    bg::task_with(|t| {
        t.id = id.to_owned();
        t.chat_id = chat.to_owned();
        t.channel_type = channel.to_owned();
    })
}

fn two_slots(mocks: &bg::Mocks, manager: &Rc<Fake>) -> BackgroundExecutor {
    let mut options = mocks.options_without_admission();
    options.concurrency_limit = Some(2.0);
    build(options, manager)
}

fn ran(mocks: &bg::Mocks, nth: usize) -> (String, Option<String>) {
    let request = mocks.runner.call(nth).request;
    (request.chat_id.clone(), request.task_run_id.clone())
}

#[test]
fn never_runs_two_tasks_from_the_same_conversation_in_parallel() {
    virtual_run(async {
        let mocks = bg::Mocks::new();
        let gate: sb_rt::Task<()> = sb_rt::Task::pending();
        let calls = Rc::new(Cell::new(0));
        mocks.runner.answer_with({
            let gate = gate.clone();
            move |_| {
                calls.set(calls.get() + 1);
                let (call, gate) = (calls.get(), gate.clone());
                async move {
                    if call == 1 {
                        gate.await;
                        Ok(bg::completed("first done"))
                    } else if call == 2 {
                        Ok(bg::completed("second done"))
                    } else {
                        Ok(bg::completed("third done"))
                    }
                }
            }
        });
        let manager = bg::manager();
        let executor = two_slots(&mocks, &manager);
        for (id, chat) in [
            ("task_same_1", "shared"),
            ("task_same_2", "shared"),
            ("task_other", "other"),
        ] {
            let _ = bg::enqueue(&executor, chat_task(id, chat, "web"));
        }

        bg::wait_for("two runs", || mocks.runner.count() == 2).await;
        assert_eq!(
            ran(&mocks, 0),
            ("shared".into(), Some("task_same_1".into()))
        );
        assert_eq!(ran(&mocks, 1), ("other".into(), Some("task_other".into())));

        gate.settle(());
        bg::wait_for("three completions", || manager.count("complete") == 3).await;
        assert_eq!(
            ran(&mocks, 2),
            ("shared".into(), Some("task_same_2".into()))
        );
        none_of(&manager, &["fail"]);
    });
}

#[test]
fn treats_matching_chat_ids_from_different_channels_as_separate_conversations() {
    virtual_run(async {
        let mocks = bg::Mocks::new();
        mocks.runner.resolve_text("done");
        let manager = bg::manager();
        let executor = two_slots(&mocks, &manager);
        let _ = bg::enqueue(&executor, chat_task("task_cli", "shared", "cli"));
        let _ = bg::enqueue(&executor, chat_task("task_web", "shared", "web"));

        bg::wait_for("two completions", || manager.count("complete") == 2).await;
        assert_eq!(mocks.runner.count(), 2);
        assert_ne!(
            mocks.runner.call(0).request.channel_type,
            mocks.runner.call(1).request.channel_type
        );
    });
}

/// The mock orchestrator with `runWorkerTask` only, over these leases.
fn worker_executor(mocks: &bg::Mocks, leases: Rc<bg::Leases>) -> BackgroundExecutor {
    let mut options = mocks.options_without_admission();
    options.workspace_lease_manager = Some(leases);
    let executor = BackgroundExecutor::new(options);
    executor.abandon_timers();
    executor
}

async fn envelope(
    executor: BackgroundExecutor,
    params: WorkerRunParams,
) -> Result<WorkerRunOutput, AppError> {
    let orchestrator = Rc::new(bg::Orchestrator { admitter: None });
    executor.run_worker_envelope(orchestrator, params).await
}

fn delegated(prompt: &str, task_run_id: &str) -> WorkerRunParams {
    WorkerRunParams {
        mode: WorkerRunMode::Delegated,
        prompt: bg::js(prompt),
        signal: AbortController::new().signal().clone(),
        on_progress: Rc::new(|_| Ok(())),
        chat_id: "chat1".into(),
        task_run_id: task_run_id.to_owned(),
        channel_type: "web".into(),
        conversation_id: Some("thread-1".into()),
        user_id: Some("user-1".into()),
        assigned_provider: None,
        assigned_model: None,
        attachments: None,
        user_content: None,
        on_usage: None,
        workspace_lease: None,
        workspace_source_root: Some("/tmp/parent-workspace".into()),
        workspace_policy: None,
        supervisor_mode: Some(SupervisorMode::Off),
        goal_context: None,
        monitor_scope: None,
        child_budget: None,
    }
}

#[test]
fn reuses_the_shared_worker_envelope_for_delegated_runs_and_releases_acquired_leases() {
    virtual_run(async {
        let lease = bg::Lease::new("lease-1", "/tmp/lease-1");
        let leases = bg::Leases::of(&lease);
        let usage: OnWorkerUsage = Rc::new(|_| Ok(()));
        let attachments = image("layout.png", "png");
        let mocks = bg::Mocks::new();
        mocks.runner.resolve_text("delegated ok");
        let executor = worker_executor(&mocks, leases.clone());

        let mut params = delegated("Inspect delegated node", "task_test123:node1");
        params.attachments = Some(attachments.clone());
        params.on_usage = Some(usage.clone());
        let result = envelope(executor, params).await.unwrap();

        let requests = leases.requests.borrow();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].label.as_deref(),
            Some("delegated-worker-task_test123:node1")
        );
        assert_eq!(requests[0].worker_id.as_deref(), Some("task_test123:node1"));
        assert_eq!(
            requests[0].source_root.as_deref(),
            Some("/tmp/parent-workspace")
        );
        assert!(requests[0].force_temp_copy);

        let request = mocks.runner.call(0).request;
        assert_eq!(request.worker_mode, Some(WorkerRunMode::Delegated));
        assert_eq!(request.prompt, bg::js("Inspect delegated node"));
        assert_eq!(request.chat_id, "chat1");
        assert_eq!(request.task_run_id.as_deref(), Some("task_test123:node1"));
        assert_eq!(request.channel_type, "web");
        assert_eq!(request.conversation_id.as_deref(), Some("thread-1"));
        assert_eq!(request.user_id.as_deref(), Some("user-1"));
        assert_eq!(request.attachments, Some(attachments));
        assert!(Rc::ptr_eq(request.on_usage.as_ref().unwrap(), &usage));
        assert!(is_lease(request.workspace_lease.as_ref(), &lease));
        assert_eq!(request.supervisor_mode, Some(SupervisorMode::Off));
        assert_eq!(result.output, bg::js("delegated ok"));
        assert_eq!(
            result.worker_result.unwrap().visible_response,
            bg::js("delegated ok")
        );
        assert_eq!(lease.releases.get(), 1);
    });
}

/// The two cases that publish written files log the same lines; they take turns.
static PUBLISHING: Mutex<()> = Mutex::new(());

#[test]
fn says_how_many_deletions_a_commit_declined_to_apply() {
    let _turn = PUBLISHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    virtual_run(async {
        let removed = "Assets/Modules/Greenhouse/Scripts/Legacy/ISprinklerClock.cs";
        let lease = bg::Lease::new("lease-2", "/tmp/lease-2");
        // The measured shape: files added, nothing conflicting, and deletions declined.
        lease.commits_as(WorkspaceCommitResult {
            written: vec!["Assets/Modules/Greenhouse/Scripts/Watering/ISprinklerClock.cs".into()],
            removed: vec![removed.into()],
            ..bg::commit_result()
        });
        let mocks = bg::Mocks::new();
        mocks.runner.resolve_text("ok");
        let executor = worker_executor(&mocks, bg::Leases::of(&lease));
        let before = bg::log_lines().len();
        envelope(executor, delegated("Do the thing", "task_del:node1"))
            .await
            .unwrap();

        let lines = bg::log_lines().split_off(before);
        let said = |level: &str, part: &str| -> Vec<&Value> {
            let text = |line: &Value, key: &str| {
                line.get(key)
                    .and_then(Value::as_str)
                    .map(|v| v.to_string_lossy())
                    .unwrap_or_default()
            };
            lines
                .iter()
                .filter(|line| text(line, "level") == level && text(line, "message").contains(part))
                .collect()
        };
        let number = |line: &Value, key: &str| line.get(key).and_then(Value::as_number);
        let committed = said("info", "Workspace lease committed");
        assert!(committed.iter().any(|line| {
            number(line, "files") == Some(1.0)
                && number(line, "conflicts") == Some(0.0)
                && number(line, "deletionsDeclined") == Some(1.0)
        }));
        let warned = said("warn", "deletions were not applied");
        assert!(warned.iter().any(|line| {
            number(line, "count") == Some(1.0)
                && line.get("removed") == Some(&Value::from(vec![Value::from(removed)]))
        }));
    });
}

#[test]
fn a_run_whose_files_never_reached_the_project_is_not_a_success_and_its_lease_is_kept_codex_2026_09_11_n1()
 {
    let _turn = PUBLISHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    virtual_run(async {
        let lease = bg::Lease::new("lease-x", "/tmp/strada-workspaces/task-x");
        let mocks = bg::Mocks::new();
        mocks.runner.resolve_text("Done");
        let runs = Rc::new(Cell::new(0));
        let run = async |commit: Result<WorkspaceCommitResult, AppError>| {
            lease.commit_with(move || std::future::ready(commit.clone()));
            let executor = worker_executor(&mocks, bg::Leases::of(&lease));
            runs.set(runs.get() + 1);
            let id = format!("task_pub:{}", runs.get());
            let out = envelope(executor, delegated("Do the thing", &id))
                .await
                .unwrap();
            let status = out.worker_result.unwrap().status.as_str();
            (status, out.output.to_string_lossy())
        };
        let written = |files: &[&str]| WorkspaceCommitResult {
            written: files.iter().map(|f| (*f).to_owned()).collect(),
            ..bg::commit_result()
        };

        // The commit THREW: the bytes exist only in the lease.
        let (status, output) = run(Err(AppError::new("EIO"))).await;
        assert_eq!(status, "failed");
        assert!(output.contains("PUBLICATION FAILED"), "{output}");
        assert_eq!(lease.releases.get(), 0);

        // Files the commit could not write are the same loss, reported cleanly.
        let (status, output) = run(Ok(WorkspaceCommitResult {
            failed: vec!["Assets/B.cs".into()],
            ..written(&["Assets/A.cs"])
        }))
        .await;
        assert_eq!(status, "failed");
        assert!(output.contains("Assets/B.cs"), "{output}");
        assert_eq!(lease.releases.get(), 0);

        // A PARTIAL publication is the same loss.
        let (status, output) = run(Ok(WorkspaceCommitResult {
            conflicts: vec!["Assets/Rules.cs".into()],
            quarantined: 1.0,
            ..written(&["Assets/Other.cs"])
        }))
        .await;
        assert_eq!(status, "failed");
        assert!(output.contains("Assets/Rules.cs"), "{output}");
        assert_eq!(lease.releases.get(), 0);

        // A clean publication still succeeds and still releases.
        let (status, output) = run(Ok(written(&["Assets/A.cs"]))).await;
        assert_eq!(status, "completed");
        assert!(!output.contains("PUBLICATION FAILED"), "{output}");
        assert_eq!(lease.releases.get(), 1);

        // …and a declined DELETION is disclosed without failing the run.
        let (status, output) = run(Ok(WorkspaceCommitResult {
            removed: vec!["Assets/Old.cs".into()],
            ..written(&["Assets/A.cs"])
        }))
        .await;
        assert_eq!(status, "completed");
        assert!(output.contains("PUBLICATION NOTE"), "{output}");
        assert!(output.contains("Assets/Old.cs"), "{output}");
    });
}
