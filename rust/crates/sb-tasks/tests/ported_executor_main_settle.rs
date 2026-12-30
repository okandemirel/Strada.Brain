//! `src/tasks/background-executor.test.ts`, from `workspacePolicy "none"` to the end, but for
//! the two cases that need the monitor bridge.

#![allow(clippy::unwrap_used)]

mod bg;
mod executor_fakes;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use bg::{
    Lease, Leases, Mocks, Run, completed, direct, enqueue, goal_tree, js, run_result, task_with,
    test_task, wait_for,
};
use executor_fakes::{Fake, virtual_run};
use sb_agent::agents::liveness_hub::notify_task_liveness;
use sb_agent::agents::orchestrator::SupervisorAdmissionReason;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::{BudgetSlice, ChildBudget};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunMode, WorkerUsageEvent};
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::WorkspaceEvent;
use sb_contracts::tasks::orchestrator_contract::{IOrchestrator, ProgressSink};
use sb_contracts::tasks::types::{SupervisorMode, Task, TaskStatus, TaskWorkspacePolicy};
use sb_contracts::traits::MonitorSink;
use sb_engine::agent_core::runner::agent_runner::TerminalStatus;
use sb_js::JsString;
use sb_kernel::agent_core::control::budget::create_budget;
use sb_replay::TempDir;
use sb_rt::{AbortController, AbortReason, AbortSignal};
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, ExecutorTasks, RunWallet, WorkerRunParams,
};
use sb_verify::agents::autonomy::run_design_doc::{RunDesignDoc, current_run_design_doc};

/// The worker the raw envelope calls go to.
fn envelope_orchestrator(mocks: &Mocks) -> Rc<dyn IOrchestrator> {
    mocks.options_without_admission().orchestrator
}

fn params(prompt: &str, chat: &str, run_id: &str, signal: AbortSignal) -> WorkerRunParams {
    WorkerRunParams {
        mode: WorkerRunMode::Delegated,
        prompt: js(prompt),
        signal,
        on_progress: Rc::new(|_| {}) as ProgressSink,
        chat_id: chat.into(),
        task_run_id: run_id.into(),
        channel_type: "cli".into(),
        conversation_id: None,
        user_id: None,
        assigned_provider: None,
        assigned_model: None,
        attachments: None,
        user_content: None,
        on_usage: None,
        workspace_lease: None,
        workspace_source_root: None,
        workspace_policy: None,
        supervisor_mode: Some(SupervisorMode::Off),
        goal_context: None,
        monitor_scope: None,
        child_budget: None,
    }
}

// ─── workspacePolicy "none" means no lease at any level ─────────────────────

#[test]
fn the_envelopes_fallback_lease_is_skipped_for_a_policy_none_run() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.resolve(completed("ok"));
        let lease = Lease::new("lease-1", "/nonexistent-w8/unused");
        let leases = Leases::of(&lease);
        let mut options = mocks.options_without_admission();
        options.workspace_lease_manager = Some(leases.clone());
        let executor = BackgroundExecutor::new(options);

        let mut p = params(
            "Fix the real tree",
            "cli-local",
            "task_fix:node1",
            AbortController::new().signal().clone(),
        );
        p.workspace_policy = Some(TaskWorkspacePolicy::None);
        executor
            .run_worker_envelope(envelope_orchestrator(&mocks), p)
            .await
            .unwrap();

        assert_eq!(leases.requests.borrow().len(), 0);
        assert_eq!(mocks.runner.count(), 1);
        assert!(mocks.runner.call(0).request.workspace_lease.is_none());
    });
}

#[test]
fn the_envelope_hands_a_supervisor_nodes_budget_slice_to_its_run() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.resolve(completed("ok"));
        let executor = BackgroundExecutor::new(mocks.options_without_admission());
        let parent = create_budget(1000.0, 1.0, None);
        let child = ChildBudget {
            slice: BudgetSlice {
                output_tokens: 1000.0,
                cost_usd: 0.25,
            },
            parent: parent.clone(),
        };

        let mut p = params(
            "Sub-goal",
            "cli-local",
            "task_x:node1",
            AbortController::new().signal().clone(),
        );
        p.workspace_policy = Some(TaskWorkspacePolicy::None);
        p.child_budget = Some(child);
        executor
            .run_worker_envelope(envelope_orchestrator(&mocks), p)
            .await
            .unwrap();

        let run = mocks.runner.call(0);
        let got = run.request.child_budget.as_ref().unwrap();
        assert_eq!(got.slice.output_tokens, 1000.0);
        assert_eq!(got.slice.cost_usd, 0.25);
        assert!(Rc::ptr_eq(&got.parent, &parent));
    });
}

#[test]
fn the_envelope_still_leases_a_run_without_the_policy() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.resolve(completed("ok"));
        let lease = Lease::new("lease-1", "/nonexistent-w8/unused");
        let leases = Leases::of(&lease);
        let mut options = mocks.options_without_admission();
        options.workspace_lease_manager = Some(leases.clone());
        let executor = BackgroundExecutor::new(options);
        let p = params(
            "Sub-goal",
            "cli-local",
            "task_x:node1",
            AbortController::new().signal().clone(),
        );
        executor
            .run_worker_envelope(envelope_orchestrator(&mocks), p)
            .await
            .unwrap();
        assert_eq!(leases.requests.borrow().len(), 1);
    });
}

#[test]
fn a_direct_worker_for_a_policy_none_task_never_acquires_a_lease_and_the_admission_carries_the_policy()
 {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks
            .admit
            .resolve(direct(SupervisorAdmissionReason::Unavailable));
        let lease = Lease::new("lease-1", "/nonexistent-w8/unused");
        let leases = Leases::of(&lease);
        let prompt = "The REAL project tree does not compile. Fix it directly on this tree; it is long enough to decompose.";
        let task = task_with(|t| {
            t.workspace_policy = Some(TaskWorkspacePolicy::None);
            t.prompt = js(prompt);
        });
        let mut options = mocks.options();
        let planner = bg::Planner::new();
        planner.wants(prompt);
        options.decomposer = Some(planner.decomposer.clone());
        options.workspace_lease_manager = Some(leases.clone());
        let manager = bg::manager();
        let executor = bg::executor_with(options, &manager);

        let _run = enqueue(&executor, task.clone());
        wait_for("complete", || manager.count("complete") > 0).await;

        assert_eq!(manager.ids("complete"), std::slice::from_ref(&task.id));
        assert_eq!(manager.texts("complete"), ["task done"]);
        assert_eq!(leases.requests.borrow().len(), 0);
        assert_eq!(
            mocks.admit.call(0).workspace_policy.map(|p| p.as_str()),
            Some("none")
        );
        let run = mocks.runner.call(0);
        assert_eq!(run.request.prompt, task.prompt);
        assert!(run.request.workspace_lease.is_none());
    });
}

// ─── Run budget reservations ────────────────────────────────────────────────

/// `createReservingManager()`.
#[derive(Default)]
struct Reserving {
    seq: Cell<usize>,
    reserves: RefCell<Vec<(f64, BudgetSource, Option<String>)>>,
    releases: RefCell<Vec<String>>,
    costs: RefCell<Vec<(f64, BudgetSource, Option<String>)>>,
    exceeded_asked: RefCell<Vec<Option<String>>>,
    reserve_throws: Cell<bool>,
    /// `reserveIfAffordable` removed.
    legacy: Cell<bool>,
}

impl RunWallet for Reserving {
    fn can_reserve(&self) -> bool {
        !self.legacy.get()
    }
    fn reserve_if_affordable(
        &self,
        estimate: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        self.reserves
            .borrow_mut()
            .push((estimate, source, source_id.map(str::to_owned)));
        if self.reserve_throws.get() {
            return Err(AppError::new("storage locked"));
        }
        self.seq.set(self.seq.get() + 1);
        Ok(Some(format!("res_{}", self.seq.get())))
    }
    fn release(&self, id: &str) -> Result<(), AppError> {
        self.releases.borrow_mut().push(id.to_owned());
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        Ok(0.25)
    }
    fn is_global_exceeded(&self, ignore: Option<&str>) -> Result<bool, AppError> {
        self.exceeded_asked
            .borrow_mut()
            .push(ignore.map(str::to_owned));
        Ok(false)
    }
    fn answers_can_spend(&self) -> bool {
        false
    }
    fn can_spend(&self, _: f64, _: BudgetSource, _: Option<&str>) -> Result<bool, AppError> {
        Err(AppError::new("canSpend is not a function"))
    }
    fn record_cost(
        &self,
        cost: f64,
        source: BudgetSource,
        metadata: &CostMetadata,
    ) -> Result<(), AppError> {
        self.costs
            .borrow_mut()
            .push((cost, source, metadata.reservation_id.clone()));
        Ok(())
    }
}

/// `harness(orchestrator, keepAlive)`.
fn reserving(mocks: &Mocks, keep_alive: bool) -> (BackgroundExecutor, Rc<Reserving>, Rc<Fake>) {
    let mut options = mocks.options();
    options.concurrency_limit = Some(1.0);
    let executor = BackgroundExecutor::new(options);
    let wallet = Rc::new(Reserving::default());
    executor.set_unified_budget_manager(wallet.clone());
    executor.stub_methods(|m| m.mission_keep_alive = Some(Rc::new(move |_: &JsString| keep_alive)));
    let manager = bg::manager();
    executor.set_task_manager(manager.clone());
    (executor, wallet, manager)
}

#[test]
fn c_a_run_reserves_at_start_charges_every_booked_cost_and_releases_on_completion() {
    virtual_run(async {
        let mocks = Mocks::new();
        let (executor, wallet, manager) = reserving(&mocks, false);
        let reserved_before_usage = Rc::new(Cell::new(None));
        {
            let seen = reserved_before_usage.clone();
            let wallet = wallet.clone();
            mocks.runner.answer_with(move |run: Run| {
                seen.set(Some(wallet.reserves.borrow().len()));
                if let Some(on_usage) = &run.request.on_usage {
                    on_usage(usage("claude", 100_000.0, 50_000.0));
                }
                std::future::ready(Ok(completed("task done")))
            });
        }
        let _run = enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_res_ok".into();
                t.origin = Some(TaskOrigin::Daemon);
            }),
        );
        wait_for("complete", || manager.count("complete") > 0).await;

        assert_eq!(reserved_before_usage.get(), Some(1));
        assert_eq!(
            *wallet.reserves.borrow(),
            [(0.25, BudgetSource::Daemon, None)]
        );
        let costs = wallet.costs.borrow().clone();
        assert_eq!(costs.len(), 1);
        assert_eq!(costs[0].1, BudgetSource::Daemon);
        assert_eq!(costs[0].2.as_deref(), Some("res_1"));
        wait_for("release", || !wallet.releases.borrow().is_empty()).await;
        assert_eq!(*wallet.releases.borrow(), ["res_1"]);
    });
}

fn usage(provider: &str, input: f64, output: f64) -> WorkerUsageEvent {
    WorkerUsageEvent {
        provider: provider.into(),
        model: None,
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    }
}

/// A task with `estimatedCostUsd`: the field lives with the manager's answer.
struct Estimating(Rc<Fake>);

impl ExecutorTasks for Estimating {
    fn estimated_cost_usd(&self, task_id: &str) -> Option<f64> {
        (task_id == "task_res_est").then_some(1.5)
    }
    fn update_status(&self, id: &str, status: TaskStatus) -> Result<(), AppError> {
        self.0.update_status(id, status)
    }
    fn complete(&self, id: &str, result: &JsString) -> Result<(), AppError> {
        self.0.complete(id, result)
    }
    fn fail(&self, id: &str, error: &JsString) -> Result<(), AppError> {
        self.0.fail(id, error)
    }
    fn block(&self, id: &str, reason: &JsString) -> Result<(), AppError> {
        self.0.block(id, reason)
    }
    fn append_task_notice(&self, id: &str, notice: &JsString) -> Result<(), AppError> {
        self.0.append_task_notice(id, notice)
    }
    fn retry_goal_root(&self, root: &str) -> Result<Option<Task>, AppError> {
        self.0.retry_goal_root(root)
    }
    fn replan_goal_root(&self, root: &str, reasons: &[JsString]) -> Result<Option<Task>, AppError> {
        self.0.replan_goal_root(root, reasons)
    }
    fn retry_task(&self, id: &str) -> Result<Option<Task>, AppError> {
        self.0.retry_task(id)
    }
    fn list_tasks(&self, chat: &str, limit: f64) -> Result<Vec<Task>, AppError> {
        ExecutorTasks::list_tasks(&*self.0, chat, limit)
    }
    fn get_status(&self, id: &str) -> Result<Option<Task>, AppError> {
        ExecutorTasks::get_status(&*self.0, id)
    }
}

#[test]
fn c_a_tasks_own_estimate_wins_over_the_configured_default_and_an_agent_task_reserves_on_the_agent()
{
    virtual_run(async {
        let mocks = Mocks::new();
        let (executor, wallet, manager) = reserving(&mocks, false);
        executor.set_task_manager(Rc::new(Estimating(manager.clone())));
        let _run = enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_res_est".into();
                t.agent_id = Some("agent_9".into());
            }),
        );
        wait_for("complete", || manager.count("complete") > 0).await;
        assert_eq!(
            *wallet.reserves.borrow(),
            [(1.5, BudgetSource::Agent, Some("agent_9".to_owned()))]
        );
        wait_for("release", || !wallet.releases.borrow().is_empty()).await;
        assert_eq!(*wallet.releases.borrow(), ["res_1"]);
    });
}

#[test]
fn c_released_when_the_run_fails_thrown_the_keep_alive_gate_ignores_the_runs_own_reservation() {
    virtual_run(async {
        let mocks = Mocks::new();
        mocks.runner.reject("provider exploded");
        let mut options = mocks.options();
        options.concurrency_limit = Some(1.0);
        let executor = BackgroundExecutor::new(options);
        let wallet = Rc::new(Reserving::default());
        executor.set_unified_budget_manager(wallet.clone());
        let manager = bg::manager();
        executor.set_task_manager(manager.clone());

        let _run = enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_res_fail".into();
                t.origin = Some(TaskOrigin::User);
            }),
        );
        wait_for("release", || !wallet.releases.borrow().is_empty()).await;
        // The real keep-alive ran and asked the wallet on the run's own behalf.
        assert!(
            wallet
                .exceeded_asked
                .borrow()
                .contains(&Some("res_1".to_owned()))
        );
        bg::settle().await;
        assert_eq!(*wallet.releases.borrow(), ["res_1"]);
    });
}

#[test]
fn c_released_when_the_worker_comes_back_blocked() {
    virtual_run(async {
        let mocks = Mocks::new();
        let mut blocked = run_result(TerminalStatus::Blocked, "");
        blocked.reason = Some("blocked:provider_unavailable".into());
        mocks.runner.resolve(blocked);
        let (executor, wallet, _manager) = reserving(&mocks, true);
        let _run = enqueue(&executor, task_with(|t| t.id = "task_res_blocked".into()));
        wait_for("release", || !wallet.releases.borrow().is_empty()).await;
        bg::settle().await;
        assert_eq!(wallet.reserves.borrow().len(), 1);
        assert_eq!(*wallet.releases.borrow(), ["res_1"]);
    });
}

#[test]
fn c_a_cancelled_run_releases_immediately_before_the_runner_unwinds() {
    virtual_run(async {
        let mocks = Mocks::new();
        let settle: sb_rt::Task<bool> = sb_rt::Task::pending();
        {
            let settle = settle.clone();
            // Unwind only when the test says so: the release must not wait for it.
            mocks.runner.answer_with(move |_| {
                let settle = settle.clone();
                async move {
                    settle.await;
                    Err(AppError::new("aborted"))
                }
            });
        }
        let (executor, wallet, _manager) = reserving(&mocks, false);
        let external = enqueue(&executor, task_with(|t| t.id = "task_res_cancel".into()));
        wait_for("the run", || mocks.runner.count() == 1).await;
        assert_eq!(wallet.reserves.borrow().len(), 1);
        assert!(wallet.releases.borrow().is_empty());

        external
            .controller
            .abort(AbortReason::Other("This operation was aborted".into()));
        assert_eq!(*wallet.releases.borrow(), ["res_1"]);

        // The late unwind reaches the finally, which finds nothing left to release.
        settle.settle(true);
        sb_rt::sleep(50.0).await;
        assert_eq!(*wallet.releases.borrow(), ["res_1"]);
    });
}

#[test]
fn number_4_legacy_unchecked_reservation_cannot_authorize_dispatch() {
    virtual_run(async {
        let mocks = Mocks::new();
        let (executor, wallet, manager) = reserving(&mocks, false);
        wallet.legacy.set(true);
        let _run = enqueue(&executor, test_task());
        bg::settle().await;
        assert!(manager.count("block") > 0);
        assert_eq!(mocks.runner.count(), 0);
    });
}

#[test]
fn number_4_successful_reservation_dispatches_and_completes_the_task() {
    virtual_run(async {
        let mocks = Mocks::new();
        let (executor, _wallet, manager) = reserving(&mocks, false);
        let _run = enqueue(&executor, test_task());
        bg::settle().await;
        assert_eq!(mocks.runner.count(), 1);
        assert!(manager.count("complete") > 0);
    });
}

#[test]
fn number_4_reservation_persistence_errors_park_the_task_without_dispatch() {
    virtual_run(async {
        let mocks = Mocks::new();
        let (executor, wallet, manager) = reserving(&mocks, false);
        wallet.reserve_throws.set(true);
        let _run = enqueue(
            &executor,
            task_with(|t| t.id = "task_res_unreserved".into()),
        );
        bg::settle().await;
        assert!(manager.count("block") > 0);
        assert_eq!(mocks.runner.count(), 0);
        assert_eq!(manager.count("complete"), 0);
        assert!(wallet.releases.borrow().is_empty());
    });
}

// ─── A start the wallet refused is a budget wait ────────────────────────────

/// Under the global limit: the wall is the agent's own allowance.
#[derive(Default)]
struct Capped {
    affordable: Cell<bool>,
    reserves: RefCell<Vec<(f64, BudgetSource, Option<String>)>>,
}

impl RunWallet for Capped {
    fn reserve_if_affordable(
        &self,
        estimate: f64,
        source: BudgetSource,
        source_id: Option<&str>,
    ) -> Result<Option<String>, AppError> {
        self.reserves
            .borrow_mut()
            .push((estimate, source, source_id.map(str::to_owned)));
        Ok(self.affordable.get().then(|| "res_ok".to_owned()))
    }
    fn release(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn get_task_reservation_usd(&self) -> Result<f64, AppError> {
        Ok(0.25)
    }
    fn is_global_exceeded(&self, _: Option<&str>) -> Result<bool, AppError> {
        Ok(false)
    }
    fn can_spend(&self, _: f64, _: BudgetSource, _: Option<&str>) -> Result<bool, AppError> {
        Ok(self.affordable.get())
    }
    fn record_cost(&self, _: f64, _: BudgetSource, _: &CostMetadata) -> Result<(), AppError> {
        Ok(())
    }
}

/// `monitorLifecycle`: every call by name.
#[derive(Default)]
struct Monitor(RefCell<Vec<(&'static str, String, Option<bool>)>>);

impl MonitorSink for Monitor {
    fn request_start(&self, c: String, _: String, _: Option<String>) -> Result<(), AppError> {
        self.0.borrow_mut().push(("requestStart", c, None));
        Ok(())
    }
    fn join_episode(&self, c: String, _: String, _: Option<String>) -> Result<(), AppError> {
        self.0.borrow_mut().push(("joinEpisode", c, None));
        Ok(())
    }
    fn goal_decomposed(
        &self,
        _: String,
        _: sb_contracts::goals::types::GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn goal_restructured(
        &self,
        _: String,
        _: sb_contracts::goals::types::GoalTree,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn request_end(&self, c: String, f: Option<bool>, _: Option<String>) -> Result<(), AppError> {
        self.0.borrow_mut().push(("requestEnd", c, f));
        Ok(())
    }
    fn join_episode_end(
        &self,
        c: String,
        f: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(("joinEpisodeEnd", c, f));
        Ok(())
    }
    fn step_batch(
        &self,
        _: String,
        _: f64,
        _: String,
        _: Option<String>,
        _: Option<bool>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

/// `/Auto-retry \d+\/\d+/`.
fn counts_a_retry(text: &str) -> bool {
    let source: Vec<u16> = r"Auto-retry \d+\/\d+".encode_utf16().collect();
    sb_js::jsre::RegExp::new(&source, "")
        .unwrap()
        .test(js(text).units())
}

#[test]
fn parks_on_the_budget_window_without_spending_a_failure_retry_and_closes_what_the_run_opened() {
    virtual_run(async {
        let chat = "chat-budget-refused";
        let wallet = Rc::new(Capped::default());
        let mocks = Mocks::new();
        let mut options = mocks.options();
        options.concurrency_limit = Some(1.0);
        let executor = BackgroundExecutor::new(options);
        executor.set_unified_budget_manager(wallet.clone());
        let monitor = Rc::new(Monitor::default());
        executor.set_monitor_lifecycle(monitor.clone());
        let manager = bg::manager();
        manager.handle(|h| h.retry_task = Some(Rc::new(|_, _| Ok(None))));
        executor.set_task_manager(manager.clone());

        let task = task_with(|t| {
            t.id = "task_refused".into();
            t.chat_id = chat.into();
            t.origin = Some(TaskOrigin::User);
            t.agent_id = Some("agent_capped".into());
        });
        let _run = enqueue(&executor, task);
        bg::settle().await;

        assert_eq!(
            wallet.reserves.borrow().first(),
            Some(&(0.25, BudgetSource::Agent, Some("agent_capped".to_owned())))
        );
        let blocks = manager.texts("block");
        // Not charged to the failure budget…
        assert!(blocks.iter().all(|b| !counts_a_retry(b)), "{blocks:?}");
        // …but parked as the wait it is, in the text the boot re-arm reads.
        let last = blocks.last().unwrap();
        assert!(
            last.contains("Mission parked on the budget window"),
            "{last}"
        );
        assert!(
            last.contains("(the budget window re-opens on its own)"),
            "{last}"
        );
        // The run never started, and what it opened is closed.
        assert!(
            monitor
                .0
                .borrow()
                .contains(&("requestEnd", chat.to_owned(), Some(true)))
        );
        notify_task_liveness(chat);
        assert_eq!(manager.count("touch"), 0);

        // A failure retry fires at 30 s; a budget wait does not.
        sb_rt::sleep(5.0 * 60_000.0).await;
        bg::settle().await;
        assert_eq!(manager.count("retry_task"), 0);
        // The hourly re-check asks admission's question: the agent is still capped.
        sb_rt::sleep(60.0 * 60_000.0).await;
        bg::settle().await;
        assert_eq!(manager.count("retry_task"), 0);
        assert!(
            manager
                .texts("append_task_notice")
                .iter()
                .all(|n| !n.contains("Persistently failing"))
        );

        // The allowance drains: the mission goes back in.
        wallet.affordable.set(true);
        sb_rt::sleep(60.0 * 60_000.0).await;
        bg::settle().await;
        assert!(
            manager
                .ids("retry_task")
                .contains(&"task_refused".to_owned())
        );
    });
}

// ─── Goal narrative attribution ─────────────────────────────────────────────

/// `emit(task, tree)`: the one frame `emitGoalNarrative(task, tree, "node-7")` puts on the bus.
fn emit(
    task: &Task,
    tree: &sb_contracts::goals::types::GoalTree,
) -> sb_contracts::dashboard::workspace_events::ProgressNarrative {
    let bus = WorkspaceBus::new(|_| {}, sb_rt::date_now);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let listener: sb_rt::BusListener<WorkspaceEvent> = {
        let seen = seen.clone();
        Rc::new(move |e| {
            seen.borrow_mut().push(e.clone());
            sb_rt::Handled::Done(Ok(()))
        })
    };
    bus.on("progress:narrative", &listener);
    let executor = executor_fakes::without_manager();
    executor.set_workspace_bus(bus);
    executor
        .emit_goal_narrative_for_tests(task, tree, Some("node-7"))
        .unwrap();
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    match &seen[0] {
        WorkspaceEvent::ProgressNarrative(n) => n.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn stamps_the_conversation_scope_the_board_was_emitted_under() {
    virtual_run(async {
        let tree = goal_tree();
        let task = task_with(|t| {
            t.chat_id = "chat-1".into();
            t.conversation_id = Some("profile-A".into());
            t.goal_tree = Some(tree.clone());
        });
        let payload = emit(&task, &tree);
        assert_eq!(payload.conversation_id.as_deref(), Some("profile-A"));
        assert_eq!(payload.node_id.as_deref(), Some("node-7"));
        assert!(!payload.narrative.is_empty());
    });
}

#[test]
fn uses_the_chat_id_when_the_task_names_no_conversation_and_the_monitor_scope_when_it_joins_a_parent_episode()
 {
    virtual_run(async {
        let tree = goal_tree();
        let plain = task_with(|t| t.chat_id = "chat-1".into());
        assert_eq!(
            emit(&plain, &tree).conversation_id.as_deref(),
            Some("chat-1")
        );
        let joined = task_with(|t| {
            t.chat_id = "chat-1".into();
            t.conversation_id = Some("profile-A".into());
            t.monitor_scope = Some("parent-scope".into());
        });
        assert_eq!(
            emit(&joined, &tree).conversation_id.as_deref(),
            Some("parent-scope")
        );
    });
}

// ─── The settle phase is not part of the run ────────────────────────────────

fn settling(lease: &Rc<Lease>, inactivity: Option<f64>) -> (Mocks, BackgroundExecutor, Rc<Fake>) {
    let mocks = Mocks::new();
    mocks
        .admit
        .resolve(direct(SupervisorAdmissionReason::Unavailable));
    let mut options = mocks.options();
    options.workspace_lease_manager = Some(Leases::of(lease));
    options.task_inactivity_timeout_ms = inactivity;
    let manager = bg::manager();
    let executor = bg::executor_with(options, &manager);
    (mocks, executor, manager)
}

fn wrote(
    path: &str,
) -> sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult {
    let mut result = bg::commit_result();
    result.written = vec![path.to_owned()];
    result
}

#[test]
fn records_the_completion_when_publication_outlasts_the_inactivity_window_tsk_5() {
    virtual_run(async {
        let lease = Lease::new("lease-slow", "/nonexistent-w8/lease-slow");
        lease.commit_with(|| async {
            sb_rt::sleep(400.0).await;
            Ok(wrote("Assets/A.cs"))
        });
        let (_mocks, executor, manager) = settling(&lease, Some(120.0));
        let tree = goal_tree();
        let task = task_with(|t| t.goal_tree = Some(tree));
        let _run = enqueue(&executor, task.clone());

        wait_for("complete", || manager.count("complete") > 0).await;
        assert_eq!(manager.ids("complete"), std::slice::from_ref(&task.id));
        assert_eq!(manager.texts("complete"), ["task done"]);
        assert_eq!(lease.commits.get(), 1);
        assert_eq!(manager.count("block"), 0);
        assert_eq!(manager.count("fail"), 0);
    });
}

#[test]
fn the_lost_workspace_reaper_does_not_reap_a_run_whose_lease_it_just_released_tsk_4() {
    virtual_run(async {
        let dir = TempDir::new().unwrap();
        let leased = dir.join("settle-lease");
        std::fs::create_dir(&leased).unwrap();
        let lease = Lease::new("lease-reaped", &leased);
        lease.commits_as(wrote("Assets/A.cs"));
        let (_mocks, executor, manager) = settling(&lease, None);
        {
            let executor = executor.clone();
            let leased = leased.clone();
            lease.release_with(move || {
                std::fs::remove_dir_all(&leased).unwrap();
                // A reaper tick after the directory is gone and before the terminal.
                executor.reap_lost_workspaces_for_tests()
            });
        }
        let tree = goal_tree();
        let task = task_with(|t| t.goal_tree = Some(tree));
        let _run = enqueue(&executor, task.clone());

        wait_for("complete", || manager.count("complete") > 0).await;
        assert_eq!(manager.ids("complete"), std::slice::from_ref(&task.id));
        assert_eq!(manager.texts("complete"), ["task done"]);
        assert_eq!(lease.releases.get(), 1);
        assert_eq!(manager.count("fail"), 0);
    });
}

// ─── The lost-workspace reaper stops a supervisor node ──────────────────────

/// A worker that answers on the abort as the V2 runner does: a benign user-cancel that keeps
/// "completed".
fn answers_on_abort(mocks: &Mocks, text: &str, touched: &[&str]) {
    let text = text.to_owned();
    let touched: Vec<String> = touched.iter().map(|t| (*t).to_owned()).collect();
    mocks.runner.answer_with(move |run: Run| {
        let aborted: sb_rt::Task<bool> = sb_rt::Task::pending();
        let signal = run.signal();
        let settle = aborted.clone();
        signal.add_listener(move |_| {
            settle.settle(true);
            Ok(())
        });
        let mut result = completed(&text);
        result.reason = Some("user-cancel".into());
        result.touched_files = touched.clone();
        async move {
            aborted.await;
            Ok(result)
        }
    });
}

struct Node {
    dir: TempDir,
    mocks: Mocks,
    executor: BackgroundExecutor,
    manager: Rc<Fake>,
    lease: Rc<Lease>,
}

fn node_world(text: &str, touched: &[&str]) -> Node {
    let dir = TempDir::new().unwrap();
    let leased = dir.join("node-lease");
    std::fs::create_dir(&leased).unwrap();
    let mocks = Mocks::new();
    answers_on_abort(&mocks, text, touched);
    let lease = Lease::new("lease-node", &leased);
    let mut options = mocks.options_without_admission();
    options.workspace_lease_manager = Some(Leases::of(&lease));
    let manager = bg::manager();
    let executor = bg::executor_with(options, &manager);
    Node {
        dir,
        mocks,
        executor,
        manager,
        lease,
    }
}

#[test]
fn aborts_the_node_whose_own_worktree_vanished_settles_it_failed_and_fails_no_task_by_the_nodes_run_id()
 {
    virtual_run(async {
        let world = node_world("Task completed.", &["Assets/LevelSelect.cs"]);
        let supervisor = AbortController::new();
        let p = params(
            "Build the level select screen",
            "chat-node",
            "task_x:node_y",
            supervisor.signal().clone(),
        );
        let run = sb_rt::start(
            world
                .executor
                .clone()
                .run_worker_envelope(envelope_orchestrator(&world.mocks), p),
        );
        wait_for("the run", || world.mocks.runner.count() == 1).await;

        std::fs::remove_dir_all(world.lease.path.borrow().as_str()).unwrap();
        world.executor.reap_lost_workspaces_for_tests().unwrap();

        let done = run.clone();
        let settled = sb_rt::race(vec![
            sb_rt::start(async move {
                let _ = done.await;
                true
            }),
            sb_rt::start(async {
                sb_rt::sleep(1_000.0).await;
                false
            }),
        ])
        .await
        .value;
        assert!(settled, "still running");
        let node = world.mocks.runner.call(0).signal();
        assert!(node.aborted());
        let reason = match node.reason().unwrap() {
            AbortReason::Other(text) => text.to_string(),
            other => panic!("{other:?}"),
        };
        assert!(reason.contains("workspace directory is gone"), "{reason}");
        let out = run.await.unwrap();
        let worker = out.worker_result.unwrap();
        assert_eq!(worker.status.as_str(), "failed");
        assert!(
            worker
                .reason
                .unwrap()
                .to_string_lossy()
                .contains("workspace directory is gone")
        );
        assert!(
            out.output
                .to_string_lossy()
                .contains("workspace directory is gone")
        );
        assert!(!supervisor.signal().aborted());
        assert_eq!(world.manager.count("fail"), 0);
        drop(world.dir);
    });
}

#[test]
fn leaves_a_node_its_supervisor_cancelled_to_the_supervisor_even_when_the_reaper_also_fires() {
    virtual_run(async {
        let world = node_world("", &[]);
        let supervisor = AbortController::new();
        let p = params(
            "Build the level select screen",
            "chat-node",
            "task_x:node_z",
            supervisor.signal().clone(),
        );
        let run = sb_rt::start(
            world
                .executor
                .clone()
                .run_worker_envelope(envelope_orchestrator(&world.mocks), p),
        );
        wait_for("the run", || world.mocks.runner.count() == 1).await;

        supervisor.abort(AbortReason::Other("first success satisfied".into()));
        std::fs::remove_dir_all(world.lease.path.borrow().as_str()).unwrap();
        world.executor.reap_lost_workspaces_for_tests().unwrap();

        let out = run.await.unwrap();
        let worker = out.worker_result.unwrap();
        assert_eq!(worker.status.as_str(), "completed");
        assert_eq!(worker.reason.unwrap().to_string_lossy(), "user-cancel");
        assert!(!out.output.to_string_lossy().contains("RUN STOPPED"));
        drop(world.dir);
    });
}

// ─── Shutdown clears its timers ─────────────────────────────────────────────

#[test]
fn leaves_no_timer_behind_after_shutdown() {
    virtual_run(async {
        let mocks = Mocks::new();
        assert_eq!(sb_rt::pending_timer_count(), 0);
        let executor = mocks.executor(&bg::manager());
        assert!(sb_rt::pending_timer_count() > 0);
        executor.shutdown().await.unwrap();
        assert_eq!(sb_rt::pending_timer_count(), 0);
    });
}

// ─── A campaign task's runs are held to its GDD ─────────────────────────────

/// Which document each call saw.
type Seen = Rc<RefCell<Vec<(String, Option<RunDesignDoc>)>>>;

fn gdd() -> RunDesignDoc {
    RunDesignDoc {
        text: Some("# This game's GDD".into()),
        path: None,
    }
}

#[test]
fn runs_the_campaign_task_inside_its_gdd_and_a_task_submitted_from_inside_it_inside_none() {
    virtual_run(async {
        let seen: Seen = Rc::default();
        let mocks = Mocks::new();
        let mut options = mocks.options();
        options.concurrency_limit = Some(2.0);
        let manager = bg::manager();
        let executor = bg::executor_with(options, &manager);
        {
            let seen = seen.clone();
            mocks.admit.answer_with(move |p| {
                let id = p.task_run_id.unwrap_or_default();
                seen.borrow_mut()
                    .push((format!("admission {id}"), current_run_design_doc()));
                std::future::ready(Ok(direct(SupervisorAdmissionReason::LowComplexity)))
            });
        }
        {
            let seen = seen.clone();
            let executor = executor.clone();
            mocks.runner.answer_with(move |run: Run| {
                let id = run.request.task_run_id.clone().unwrap_or_default();
                seen.borrow_mut()
                    .push((format!("run {id}"), current_run_design_doc()));
                if id == "task_campaign" {
                    // Started from inside the campaign task's own run, as a retry is.
                    let _plain = enqueue(
                        &executor,
                        task_with(|t| {
                            t.id = "task_plain".into();
                            t.chat_id = "chat2".into();
                        }),
                    );
                }
                std::future::ready(Ok(completed("done")))
            });
        }
        executor.set_campaign_design_docs(Rc::new(|id: &str| {
            Ok(if id == "cmp_1" {
                gdd()
            } else {
                RunDesignDoc::default()
            })
        }));

        let _run = enqueue(
            &executor,
            task_with(|t| {
                t.id = "task_campaign".into();
                t.campaign_id = Some("cmp_1".into());
            }),
        );
        wait_for("both", || manager.count("complete") == 2).await;

        let mut seen = seen.borrow().clone();
        seen.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            seen,
            [
                ("admission task_campaign".to_owned(), Some(gdd())),
                ("admission task_plain".to_owned(), None),
                ("run task_campaign".to_owned(), Some(gdd())),
                ("run task_plain".to_owned(), None),
            ]
        );
    });
}

#[test]
fn a_campaign_it_cannot_look_up_leaves_the_run_to_find_its_document() {
    virtual_run(async {
        let docs: Rc<RefCell<Vec<Option<RunDesignDoc>>>> = Rc::default();
        let mocks = Mocks::new();
        {
            let docs = docs.clone();
            mocks.runner.answer_with(move |_| {
                docs.borrow_mut().push(current_run_design_doc());
                std::future::ready(Ok(completed("done")))
            });
        }
        let manager = bg::manager();
        let executor = bg::executor_with(mocks.options_without_admission(), &manager);
        executor.set_campaign_design_docs(Rc::new(|_: &str| {
            Err(AppError::new("campaigns.db is closed"))
        }));
        let _run = enqueue(
            &executor,
            task_with(|t| t.campaign_id = Some("cmp_1".into())),
        );
        wait_for("complete", || manager.count("complete") == 1).await;
        assert_eq!(*docs.borrow(), [None]);
    });
}

// ─── Whose conversation a run is ────────────────────────────────────────────

fn marks_run(edit: fn(&mut Task), unattended: Option<bool>) {
    virtual_run(async move {
        let seen: Rc<RefCell<Option<sb_rt::learning::run_provenance::RunProvenance>>> =
            Rc::default();
        let mocks = Mocks::new();
        {
            let seen = seen.clone();
            mocks.runner.answer_with(move |_| {
                *seen.borrow_mut() = sb_rt::learning::run_provenance::run_provenance();
                std::future::ready(Ok(completed("task done")))
            });
        }
        let executor = mocks.executor(&bg::manager());
        let _run = enqueue(&executor, task_with(edit));
        wait_for("the run", || seen.borrow().is_some()).await;
        let seen = seen.borrow().clone().unwrap();
        assert_eq!(seen.run_id.as_deref(), Some("task_test123"));
        assert_eq!(seen.unattended, unattended);
    });
}

#[test]
fn marks_a_chat_messages_run() {
    marks_run(|_| {}, None);
}

#[test]
fn marks_a_campaigns_run() {
    marks_run(|t| t.campaign_id = Some("campaign_1".into()), Some(true));
}

#[test]
fn marks_an_agents_run() {
    marks_run(|t| t.agent_id = Some("agent_1".into()), Some(true));
}

#[test]
fn marks_the_daemons_run() {
    marks_run(|t| t.origin = Some(TaskOrigin::Daemon), Some(true));
}
