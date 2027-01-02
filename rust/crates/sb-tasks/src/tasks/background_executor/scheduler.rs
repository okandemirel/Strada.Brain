//! The queue and its slots: admission, the concurrency limit, the per-conversation lock, the
//! inactivity watchdog of each run, the timers the executor arms and shutdown.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_contracts::AppError;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::TaskOrigin;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::tasks::orchestrator_contract::{
    IBackgroundExecutor, IOrchestrator, ProgressSink,
};
use sb_contracts::tasks::types::{
    Task, TaskProgressKind, TaskProgressUpdate, get_task_conversation_key,
};
use sb_contracts::traits::MonitorSink;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_kernel::agent_core::control::budget_scope::with_run_budget;
use sb_log::logger::Level;
use sb_log::sanitize_secrets;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_rt::learning::run_provenance::{ProvenanceTask, task_provenance, with_run_provenance};
use sb_rt::{
    AbortController, AbortReason, AbortSignal, Bus, TimerHandle, date_now, set_interval,
    set_timeout, sleep, start, yield_now,
};
use sb_values::tasks::interruption::SHUTDOWN_ABORT_REASON;
use sb_verify::agents::autonomy::run_design_doc::{RunDesignDoc, with_run_design_doc};

use super::log;
use super::mission_recovery::MissionState;
use super::ports::{ExecutorTasks, HostRunners, LeaseSource, RunWallet, RunnerSource};
use super::supervision::MIN_INACTIVITY_OVER_STREAM_RATIO;
use super::task_run::DevKnowledgeNote;

const MAX_QUEUE_SIZE: usize = 100;

/// What a lease write-back into the project is told as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedInfo {
    pub task_id: String,
    pub files: usize,
    pub deleted: usize,
}

/// What [`BackgroundExecutor::set_workspace_committed_listener`] takes.
pub type CommittedListener = Rc<dyn Fn(&CommittedInfo) -> Result<(), AppError>>;
/// What [`BackgroundExecutor::set_campaign_design_docs`] takes.
pub type DesignDocs = Rc<dyn Fn(&str) -> Result<RunDesignDoc, AppError>>;
/// What [`BackgroundExecutor::set_dev_knowledge_completion_hook`] takes.
pub type DevKnowledgeHook = Rc<dyn Fn(DevKnowledgeNote) -> Result<(), AppError>>;

pub(super) struct QueueEntry {
    pub task: Task,
    pub signal: AbortSignal,
    pub on_progress: ProgressSink,
    /// The cancel signal before the watchdog was combined with it.
    pub external_signal: Option<AbortSignal>,
    /// Called once when the run returned and its settle phase begins.
    pub on_settling: Option<Rc<dyn Fn()>>,
}

pub struct BackgroundExecutorOptions {
    pub orchestrator: Rc<dyn IOrchestrator>,
    pub concurrency_limit: Option<f64>,
    /// Project root for post-delivery milestone integration.
    pub project_path: Option<String>,
    pub decomposer: Option<Rc<GoalDecomposer>>,
    pub goal_storage: Option<Rc<GoalStorage>>,
    pub daemon_event_bus: Option<Bus<DaemonEvent>>,
    pub workspace_lease_manager: Option<Rc<dyn LeaseSource>>,
    pub task_inactivity_timeout_ms: Option<f64>,
    pub stream_initial_timeout_ms: Option<f64>,
    /// The provider health the outage measurement reads.
    pub provider_health: ProviderHealthRegistry,
    /// `selectAgentRunner`; `None` is [`HostRunners`].
    pub runners: Option<Rc<dyn RunnerSource>>,
}

impl BackgroundExecutorOptions {
    pub fn new(
        orchestrator: Rc<dyn IOrchestrator>,
        provider_health: ProviderHealthRegistry,
    ) -> Self {
        Self {
            orchestrator,
            concurrency_limit: None,
            project_path: None,
            decomposer: None,
            goal_storage: None,
            daemon_event_bus: None,
            workspace_lease_manager: None,
            task_inactivity_timeout_ms: None,
            stream_initial_timeout_ms: None,
            provider_health,
            runners: None,
        }
    }
}

pub struct Inner {
    pub(super) queue: RefCell<Vec<QueueEntry>>,
    pub(super) active_conversations: RefCell<LinkedHashSet<String>>,
    pub(super) paused_conversations: RefCell<LinkedHashSet<String>>,
    pub(super) running: Cell<usize>,
    /// Abort controllers of the in-flight runs, by task id.
    pub(super) inflight: RefCell<LinkedHashMap<String, AbortController>>,
    /// Task or run id to the live workspace path.
    pub(super) inflight_workspace_paths: RefCell<LinkedHashMap<String, String>>,
    /// Run id to the abort handle of a worker envelope that holds its own lease.
    pub(super) inflight_workspace_runs: RefCell<LinkedHashMap<String, AbortController>>,
    /// Integration branches a run created that have not been merged yet.
    pub(super) integration_ledger: RefCell<LinkedHashSet<String>>,
    pub(super) task_manager: RefCell<Option<Rc<dyn ExecutorTasks>>>,
    pub(super) orchestrator: Rc<dyn IOrchestrator>,
    pub(super) concurrency_limit: f64,
    pub(super) task_inactivity_timeout_ms: f64,
    pub(super) decomposer: Option<Rc<GoalDecomposer>>,
    pub(super) goal_storage: Option<Rc<GoalStorage>>,
    pub(super) daemon_event_bus: Option<Bus<DaemonEvent>>,
    pub(super) workspace_committed_listener: RefCell<Option<CommittedListener>>,
    pub(super) workspace_lease_manager: Option<Rc<dyn LeaseSource>>,
    pub(super) workspace_bus: RefCell<Option<WorkspaceBus>>,
    pub(super) monitor_lifecycle: RefCell<Option<Rc<dyn MonitorSink>>>,
    pub(super) daemon_budget_tracker: RefCell<Option<Rc<BudgetTracker>>>,
    pub(super) campaign_design_docs: RefCell<Option<DesignDocs>>,
    pub(super) wallet: RefCell<Option<Rc<dyn RunWallet>>>,
    /// Task id to the budget reservation its run holds.
    pub(super) run_reservations: RefCell<LinkedHashMap<String, String>>,
    pub(super) project_path: Option<String>,
    pub(super) reaper: RefCell<Option<TimerHandle>>,
    pub(super) timers: RefCell<LinkedHashMap<u64, TimerHandle>>,
    pub(super) next_timer: Cell<u64>,
    pub(super) disposed: Cell<bool>,
    pub(super) provider_health: ProviderHealthRegistry,
    pub(super) runners: Rc<dyn RunnerSource>,
    pub(super) dev_knowledge_hook: RefCell<Option<DevKnowledgeHook>>,
    pub(super) mission: MissionState,
    #[cfg(any(test, feature = "test-hooks"))]
    pub(super) stubs: super::test_hooks::Stubbed,
    /// The watchdog of every run, for `abandon_timers`.
    #[cfg(any(test, feature = "test-hooks"))]
    watchdogs: RefCell<Vec<std::rc::Weak<Inactivity>>>,
}

/// The executor. Clones are the same one.
#[derive(Clone)]
pub struct BackgroundExecutor(pub(super) Rc<Inner>);

impl std::ops::Deref for BackgroundExecutor {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// The watchdog of one run.
struct Inactivity {
    timeout_ms: f64,
    controller: AbortController,
    timer: RefCell<Option<TimerHandle>>,
    settling: Cell<bool>,
}

impl Inactivity {
    fn arm(&self) {
        if self.settling.get() {
            return;
        }
        self.clear();
        let controller = self.controller.clone();
        let timeout_ms = self.timeout_ms;
        *self.timer.borrow_mut() = Some(set_timeout(timeout_ms, move || {
            controller.abort(AbortReason::Other(
                format!(
                    "Task made no progress for {}ms",
                    sb_js::number::number_to_string(timeout_ms)
                )
                .into(),
            ));
        }));
    }

    fn clear(&self) {
        if let Some(timer) = self.timer.borrow().as_ref() {
            timer.clear();
        }
    }
}

impl BackgroundExecutor {
    pub fn new(opts: BackgroundExecutorOptions) -> Self {
        let requested = opts
            .task_inactivity_timeout_ms
            .unwrap_or(super::DEFAULT_TASK_INACTIVITY_TIMEOUT_MS);
        let floor =
            opts.stream_initial_timeout_ms.unwrap_or(0.0) * MIN_INACTIVITY_OVER_STREAM_RATIO;
        let executor = BackgroundExecutor(Rc::new(Inner {
            queue: RefCell::default(),
            active_conversations: RefCell::default(),
            paused_conversations: RefCell::default(),
            running: Cell::new(0),
            inflight: RefCell::default(),
            inflight_workspace_paths: RefCell::default(),
            inflight_workspace_runs: RefCell::default(),
            integration_ledger: RefCell::default(),
            task_manager: RefCell::new(None),
            orchestrator: opts.orchestrator,
            concurrency_limit: opts.concurrency_limit.unwrap_or(3.0),
            task_inactivity_timeout_ms: sb_js::number::js_max(requested, floor),
            decomposer: opts.decomposer,
            goal_storage: opts.goal_storage,
            daemon_event_bus: opts.daemon_event_bus,
            workspace_committed_listener: RefCell::new(None),
            workspace_lease_manager: opts.workspace_lease_manager,
            workspace_bus: RefCell::new(None),
            monitor_lifecycle: RefCell::new(None),
            daemon_budget_tracker: RefCell::new(None),
            campaign_design_docs: RefCell::new(None),
            wallet: RefCell::new(None),
            run_reservations: RefCell::default(),
            project_path: opts.project_path,
            reaper: RefCell::new(None),
            timers: RefCell::default(),
            next_timer: Cell::new(0),
            disposed: Cell::new(false),
            provider_health: opts.provider_health,
            runners: opts.runners.unwrap_or_else(|| Rc::new(HostRunners)),
            dev_knowledge_hook: RefCell::new(None),
            mission: MissionState::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            stubs: Default::default(),
            #[cfg(any(test, feature = "test-hooks"))]
            watchdogs: RefCell::default(),
        }));
        // The stuck-task reaper; it never becomes the crash it guards against.
        let reaping = executor.clone();
        let reaper = set_interval(5.0 * 60_000.0, move || {
            let _ = reaping
                .reap_stuck_tasks()
                .and_then(|()| reaping.reap_lost_workspaces());
        });
        reaper.unref();
        *executor.reaper.borrow_mut() = Some(reaper);
        executor
    }

    /// An unref'd timer that [`Self::shutdown`] clears and that never fires after it. One armed
    /// for a `mission` waits while a replay by hand holds it.
    pub(super) fn schedule(
        &self,
        delay_ms: f64,
        mission: Option<String>,
        callback: Box<dyn FnOnce(&BackgroundExecutor)>,
    ) {
        if self.disposed.get() {
            return;
        }
        let id = self.next_timer.get();
        self.next_timer.set(id + 1);
        let me = self.clone();
        let timer = set_timeout(delay_ms, move || {
            me.timers.borrow_mut().remove(&id);
            if me.disposed.get() {
                return;
            }
            if let Some(mission) = &mission
                && me.manager().is_some_and(|m| m.replay_in_flight(mission))
            {
                me.schedule(30_000.0, Some(mission.clone()), callback);
                return;
            }
            callback(&me);
        });
        timer.unref();
        self.timers.borrow_mut().insert(id, timer);
    }

    /// The process ends: its timers go with it.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn abandon_timers(&self) {
        if let Some(reaper) = self.reaper.borrow_mut().take() {
            reaper.clear();
        }
        for (_, timer) in self.timers.borrow_mut().drain() {
            timer.clear();
        }
        for run in self.watchdogs.borrow_mut().drain(..) {
            if let Some(watchdog) = run.upgrade() {
                watchdog.settling.set(true);
                watchdog.clear();
            }
        }
    }

    /// Ends the cycle the executor and the manager make, so that both are dropped.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn abandon_task_manager(&self) {
        self.task_manager.borrow_mut().take();
    }

    /// One turn of the reaper, which the clock would call for.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn reap_now(&self) -> Result<(), AppError> {
        self.reap_lost_workspaces()?;
        self.reap_stuck_tasks()
    }

    pub(super) fn manager(&self) -> Option<Rc<dyn ExecutorTasks>> {
        self.task_manager.borrow().clone()
    }

    pub fn set_workspace_committed_listener(&self, listener: Option<CommittedListener>) {
        *self.workspace_committed_listener.borrow_mut() = listener;
    }

    pub(super) fn notify_workspace_committed(
        &self,
        task_id: &str,
        written: &[String],
        deleted: &[String],
    ) {
        let (files, deleted) = (written.len(), deleted.len());
        if files == 0 && deleted == 0 {
            return;
        }
        let listener = self.workspace_committed_listener.borrow().clone();
        let Some(listener) = listener else { return };
        let info = CommittedInfo {
            task_id: task_id.to_owned(),
            files,
            deleted,
        };
        if let Err(error) = listener(&info) {
            log::log(
                Level::Warn,
                "Workspace-committed listener threw",
                &[("error", error.message.into())],
            );
        }
    }

    /// The manager, which the executor cannot be made with.
    pub fn set_task_manager(&self, manager: Rc<dyn ExecutorTasks>) {
        *self.task_manager.borrow_mut() = Some(manager);
        self.schedule_keep_alive_rearm();
    }

    pub fn set_daemon_budget_tracker(&self, tracker: Rc<BudgetTracker>) {
        *self.daemon_budget_tracker.borrow_mut() = Some(tracker);
    }

    pub fn set_unified_budget_manager(&self, wallet: Rc<dyn RunWallet>) {
        *self.wallet.borrow_mut() = Some(wallet);
    }

    pub fn set_workspace_bus(&self, bus: WorkspaceBus) {
        *self.workspace_bus.borrow_mut() = Some(bus);
    }

    pub fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>) {
        *self.monitor_lifecycle.borrow_mut() = Some(lifecycle);
    }

    /// Settle in-flight work, clear the queue, release all workspace leases.
    pub async fn shutdown(self) -> Result<(), AppError> {
        let logger = sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))?;
        self.disposed.set(true);
        if let Some(reaper) = self.reaper.borrow_mut().take() {
            reaper.clear();
        }
        let timers: Vec<TimerHandle> = self.timers.borrow().values().cloned().collect();
        for timer in timers {
            timer.clear();
        }
        self.timers.borrow_mut().clear();
        let mut meta = sb_log::logger::Meta::new();
        meta.insert("queueSize", self.queue.borrow().len() as f64);
        meta.insert(
            "activeConversations",
            self.active_conversations.borrow().len() as f64,
        );
        let _ = logger.info("[BackgroundExecutor] Shutting down", Some(meta));

        // Abort the runs first and give them a bounded window to settle and commit.
        let controllers: Vec<AbortController> = self.inflight.borrow().values().cloned().collect();
        for controller in controllers {
            if !controller.signal().aborted() {
                controller.abort(AbortReason::Other(SHUTDOWN_ABORT_REASON.into()));
            }
        }
        let settle_deadline = date_now() + 10_000.0;
        while self.running.get() > 0 && date_now() < settle_deadline {
            sleep(100.0).await;
        }
        if self.running.get() > 0 {
            log::log(
                Level::Warn,
                "[BackgroundExecutor] In-flight tasks did not settle in time — their leases will be committed as-is",
                &[("running", (self.running.get() as f64).into())],
            );
        }

        self.queue.borrow_mut().clear();
        self.active_conversations.borrow_mut().clear();
        self.paused_conversations.borrow_mut().clear();

        if let Some(leases) = self.workspace_lease_manager.clone()
            && let Err(error) = start(leases.dispose()).await
        {
            log::log(
                Level::Error,
                "[BackgroundExecutor] Failed to dispose workspace leases",
                &[("error", error.message.into())],
            );
        }
        Ok(())
    }

    /// True if any tasks are running or queued.
    pub fn has_running_tasks(&self) -> bool {
        self.running.get() > 0 || !self.queue.borrow().is_empty()
    }

    /// Keeps a conversation's queued tasks back; running ones go on.
    pub fn pause_conversation(&self, conversation_key: &str) {
        self.paused_conversations
            .borrow_mut()
            .insert(conversation_key.to_owned());
    }

    pub fn resume_conversation(&self, conversation_key: &str) -> Result<(), AppError> {
        self.paused_conversations
            .borrow_mut()
            .remove(conversation_key);
        self.process_queue()
    }

    /// Add a task to the queue. A full queue fails the task and is the error.
    pub fn enqueue(
        &self,
        task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) -> Result<(), AppError> {
        if self.queue.borrow().len() >= MAX_QUEUE_SIZE {
            let message = format!("Task queue full (max {MAX_QUEUE_SIZE}). Try again later.");
            log::strict(
                Level::Error,
                "Task queue overflow",
                &[
                    ("taskId", task.id.as_str().into()),
                    ("queueSize", (self.queue.borrow().len() as f64).into()),
                ],
            )
            .map_err(|e| AppError::new(e.to_string()))?;
            if let Some(manager) = self.manager()
                && let Err(error) = manager.fail(&task.id, &JsString::from(message.as_str()))
            {
                log::log(
                    Level::Debug,
                    "Best-effort task fail",
                    &[
                        ("taskId", task.id.as_str().into()),
                        ("error", error.message.into()),
                    ],
                );
            }
            return Err(AppError::new(message));
        }
        self.queue.borrow_mut().push(QueueEntry {
            task,
            signal,
            on_progress,
            external_signal: None,
            on_settling: None,
        });
        if let Err(error) = self.process_queue() {
            log::strict(
                Level::Error,
                "processQueue failed during enqueue",
                &[("error", error.message.into())],
            )
            .map_err(|e| AppError::new(e.to_string()))?;
        }
        Ok(())
    }

    /// Start queued tasks up to the concurrency limit.
    fn process_queue(&self) -> Result<(), AppError> {
        sb_log::get_logger().map_err(|e| AppError::new(e.to_string()))?;
        while (self.running.get() as f64) < self.concurrency_limit {
            let Some(next) = self.find_next_runnable_index()? else {
                return Ok(());
            };
            let entry = self.queue.borrow_mut().remove(next);
            let conversation_key = get_task_conversation_key(
                &entry.task.chat_id,
                &entry.task.channel_type,
                entry.task.conversation_id.as_deref(),
            );
            if entry.signal.aborted() {
                continue;
            }
            self.start_entry(entry, conversation_key);
        }
        Ok(())
    }

    fn start_entry(&self, entry: QueueEntry, conversation_key: String) {
        self.active_conversations
            .borrow_mut()
            .insert(conversation_key.clone());
        self.running.set(self.running.get() + 1);

        // The cancel signal combined with a per-task inactivity watchdog: a run is aborted only
        // after it produced no progress for the window; every progress update restarts it.
        let controller = AbortController::new();
        self.inflight
            .borrow_mut()
            .insert(entry.task.id.clone(), controller.clone());
        let on_abort = controller.clone();
        let external = entry.signal.clone();
        let abort_listener = external.add_listener(move |_| {
            on_abort.abort(AbortReason::Aborted);
            Ok(())
        });
        let inactivity = Rc::new(Inactivity {
            timeout_ms: self.task_inactivity_timeout_ms,
            controller: controller.clone(),
            timer: RefCell::new(None),
            settling: Cell::new(false),
        });
        inactivity.arm();
        #[cfg(any(test, feature = "test-hooks"))]
        self.watchdogs.borrow_mut().push(Rc::downgrade(&inactivity));
        let progress: ProgressSink = {
            let inactivity = inactivity.clone();
            let on_progress = entry.on_progress.clone();
            Rc::new(move |update: TaskProgressUpdate| {
                inactivity.arm();
                // Heartbeats only restart the window; they never reach the user.
                if matches!(&update, TaskProgressUpdate::Signal(s) if s.kind == TaskProgressKind::Heartbeat)
                {
                    return Ok(());
                }
                on_progress(update)
            })
        };
        let settling = inactivity.clone();
        let timed = QueueEntry {
            signal: controller.signal().clone(),
            on_progress: progress,
            external_signal: Some(external.clone()),
            on_settling: Some(Rc::new(move || {
                settling.settling.set(true);
                settling.clear();
                settling.timer.borrow_mut().take();
            })),
            task: entry.task,
        };

        let task_id = timed.task.id.clone();
        let task = &timed.task;
        let provenance = task_provenance(ProvenanceTask {
            id: &task.id,
            campaign_id: task.campaign_id.as_deref(),
            agent_id: task.agent_id.as_deref(),
            origin: task.origin.map(TaskOrigin::as_str),
        });
        let me = self.clone();
        let run = with_run_provenance(Some(provenance), || {
            let doc = me.design_doc_for(&timed.task);
            let executor = me.clone();
            with_run_budget(None, || {
                start(with_run_design_doc(doc, executor.execute_task(timed)))
            })
        });
        let me = self.clone();
        start(async move {
            if let Err(error) = run.await {
                log::log(
                    Level::Error,
                    "Unhandled error in executeTask",
                    &[
                        ("taskId", task_id.as_str().into()),
                        ("error", error.message.clone().into()),
                    ],
                );
                if let Some(manager) = me.manager()
                    && let Err(error) = sanitize_secrets(error.message.as_str())
                        .map_err(|e| AppError::new(e.to_string()))
                        .and_then(|message| manager.fail(&task_id, &message))
                {
                    log::log(
                        Level::Debug,
                        "Task fail cleanup",
                        &[
                            ("taskId", task_id.as_str().into()),
                            ("error", error.message.into()),
                        ],
                    );
                }
            }
            yield_now().await;
            inactivity.clear();
            external.remove_listener(abort_listener);
            me.inflight.borrow_mut().remove(&task_id);
            // A reaped run that never reached the watchdog settle leaves no stale mark.
            me.mission.reaped_inflight.borrow_mut().remove(&task_id);
            me.inflight_workspace_paths.borrow_mut().remove(&task_id);
            me.active_conversations
                .borrow_mut()
                .remove(&conversation_key);
            me.running.set(me.running.get() - 1);
            if let Err(error) = me.process_queue() {
                log::log(
                    Level::Error,
                    "processQueue failed in finally callback",
                    &[("error", error.message.into())],
                );
            }
        });
    }

    pub(super) fn find_next_runnable_index(&self) -> Result<Option<usize>, AppError> {
        let defer_daemon = match self.manager() {
            Some(manager) => manager.has_active_foreground_tasks()?,
            None => false,
        };
        let mut first_daemon = None;
        for (index, entry) in self.queue.borrow().iter().enumerate() {
            if entry.signal.aborted() {
                return Ok(Some(index));
            }
            let key = get_task_conversation_key(
                &entry.task.chat_id,
                &entry.task.channel_type,
                entry.task.conversation_id.as_deref(),
            );
            if self.paused_conversations.borrow().contains(&key) {
                continue;
            }
            if !self.active_conversations.borrow().contains(&key) {
                if entry.task.origin != Some(TaskOrigin::Daemon) {
                    return Ok(Some(index));
                }
                if !defer_daemon && first_daemon.is_none() {
                    first_daemon = Some(index);
                }
            }
        }
        Ok(first_daemon)
    }
}

impl IBackgroundExecutor for BackgroundExecutor {
    fn enqueue(
        &self,
        task: Task,
        signal: AbortSignal,
        on_progress: ProgressSink,
    ) -> Result<(), AppError> {
        BackgroundExecutor::enqueue(self, task, signal, on_progress)
    }
    fn pause_conversation(&self, conversation_key: &str) -> Result<(), AppError> {
        BackgroundExecutor::pause_conversation(self, conversation_key);
        Ok(())
    }
    fn resume_conversation(&self, conversation_key: &str) -> Result<(), AppError> {
        BackgroundExecutor::resume_conversation(self, conversation_key)
    }
    // The contract declares it; nothing calls it.
    fn is_conversation_paused(&self, conversation_key: &str) -> Result<bool, AppError> {
        Ok(self
            .paused_conversations
            .borrow()
            .contains(conversation_key))
    }
}
