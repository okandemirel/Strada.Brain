//! `createShutdownHandler` of `core/bootstrap-wiring.ts`: one order, one time limit.
//!
//! The collaborators are given as steps: what `await step()` awaits in the original. A step
//! that answers at once costs the one tick `await` of a plain value costs, and each step one
//! more, by which `await runStep(..)` goes on.

use std::cell::RefCell;
use std::rc::Rc;

use sb_instance::core::shutdown_exit_code::SHUTDOWN_TIMEOUT_MS;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::logger::{Logger, Meta, NotInitialized, get_logger};
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::{Task, TimerHandle, race, set_timeout, start, yield_now};

use super::super::shutdown_handlers::{Failure, ShutdownStep};

/// What a step answered: at once, or by a promise that has already started.
pub enum StepRun {
    Done(Result<(), String>),
    Pending(Task<Result<(), String>>),
    /// A promise that never rejects.
    Settling(Task<()>),
}

impl StepRun {
    async fn answer(self) -> Result<(), String> {
        match self {
            StepRun::Done(result) => {
                yield_now().await;
                result
            }
            StepRun::Pending(task) => task.await,
            StepRun::Settling(task) => {
                task.await;
                Ok(())
            }
        }
    }
}

pub type Step = Box<dyn Fn() -> StepRun>;
/// `server.stop()`.
pub type StopServer = Box<dyn Fn() -> Task<Result<(), String>>>;
/// `taskManager.failActiveTasksOnShutdown`.
pub type FailTasks = Box<dyn Fn(&JsString) -> Result<(), String>>;

/// A step that runs to completion at the call.
pub fn sync_step(run: impl Fn() -> Result<(), String> + 'static) -> Step {
    Box::new(move || StepRun::Done(run()))
}

/// A step that starts an async function.
pub fn async_step<F>(run: impl Fn() -> F + 'static) -> Step
where
    F: Future<Output = Result<(), String>> + 'static,
{
    Box::new(move || StepRun::Pending(start(run())))
}

/// A step that hands on a promise which its collaborator started.
pub fn promise_step(run: impl Fn() -> Result<Task<()>, String> + 'static) -> Step {
    Box::new(move || match run() {
        Ok(promise) => StepRun::Settling(promise),
        Err(error) => StepRun::Done(Err(error)),
    })
}

/// An unfinished task of storage.
pub struct IncompleteTask {
    pub id: String,
    pub status: String,
}

/// What shutdown needs of the task storage.
pub trait ShutdownTaskStorage {
    fn load_incomplete(&self) -> Result<Vec<IncompleteTask>, String>;
    fn update_error(&self, id: &str, reason: &JsString) -> Result<(), String>;
    fn close(&self) -> Result<(), String>;
}

impl ShutdownTaskStorage for TaskStorage {
    fn load_incomplete(&self) -> Result<Vec<IncompleteTask>, String> {
        let tasks = TaskStorage::load_incomplete(self, None).map_err(|e| e.to_string())?;
        Ok(tasks
            .iter()
            .map(|task| IncompleteTask {
                id: task.id.to_string(),
                status: task.status.as_str().to_owned(),
            })
            .collect())
    }

    fn update_error(&self, id: &str, reason: &JsString) -> Result<(), String> {
        TaskStorage::update_error(self, id, reason).map_err(|e| e.to_string())
    }

    fn close(&self) -> Result<(), String> {
        TaskStorage::close(self).map_err(|e| e.to_string())
    }
}

/// The members of `ShutdownOptions`, in the order they are used.
pub struct ShutdownOptions {
    pub cleanup_interval: Option<TimerHandle>,
    pub message_router: Option<Step>,
    pub progress_reporter: Option<Step>,
    pub auto_updater: Option<Step>,
    pub soul_loader: Option<Step>,
    pub digest_reporter: Option<Step>,
    pub notification_router: Option<Step>,
    pub delegation_manager: Option<Step>,
    pub agent_manager: Option<Step>,
    pub heartbeat_loop: Option<Step>,
    pub chain_manager: Option<Step>,
    pub real_tree_guardian: Option<Step>,
    pub campaign_manager: Option<Step>,
    pub background_executor: Option<Step>,
    /// `taskManager.failActiveTasksOnShutdown(reason)`.
    pub task_manager: Option<FailTasks>,
    pub task_storage: Option<Rc<dyn ShutdownTaskStorage>>,
    /// The workspace bridges and listeners, stopped together.
    pub stoppable_servers: Vec<StopServer>,
    /// Whether the original was handed a list of servers at all.
    pub has_stoppable_servers: bool,
    pub event_bus: Option<Step>,
    pub learning_queue: Option<Step>,
    pub learning_pipeline: Option<Step>,
    pub metrics_storage: Option<Step>,
    pub goal_storage: Option<Step>,
    pub provider_manager: Option<Step>,
    pub tool_registry: Option<Step>,
    pub mcp_connections: Option<Step>,
    pub model_intelligence: Option<Step>,
    pub dynamic_profiles_flush_interval: Option<TimerHandle>,
    pub dynamic_profiles: Option<Step>,
    pub dynamic_profile_persistence: Option<Step>,
    pub dashboard: Option<Step>,
    pub orchestrator: Option<Step>,
    pub rag_pipeline: Option<Step>,
    pub memory_manager: Option<Step>,
    pub cached_embedding_provider: Option<Step>,
    pub framework_sync_pipeline: Option<Step>,
    pub framework_store: Option<Step>,
    pub vault_registry: Option<Step>,
    pub canvas_storage: Option<Step>,
    pub uptime_interval: Option<TimerHandle>,
    /// `recordShutdown(); close()`.
    pub identity_manager: Option<Step>,
    pub checkpoint_store: Option<Step>,
    pub learning_storage: Option<Step>,
    /// `providerHealthRegistry.save(path)`, when both are given.
    pub provider_health: Option<Step>,
    pub daemon_storage: Option<Step>,
    pub channel: Step,
}

impl ShutdownOptions {
    /// Nothing but the channel, which every shutdown has.
    pub fn new(channel: Step) -> Self {
        Self {
            cleanup_interval: None,
            message_router: None,
            progress_reporter: None,
            auto_updater: None,
            soul_loader: None,
            digest_reporter: None,
            notification_router: None,
            delegation_manager: None,
            agent_manager: None,
            heartbeat_loop: None,
            chain_manager: None,
            real_tree_guardian: None,
            campaign_manager: None,
            background_executor: None,
            task_manager: None,
            task_storage: None,
            stoppable_servers: Vec::new(),
            has_stoppable_servers: false,
            event_bus: None,
            learning_queue: None,
            learning_pipeline: None,
            metrics_storage: None,
            goal_storage: None,
            provider_manager: None,
            tool_registry: None,
            mcp_connections: None,
            model_intelligence: None,
            dynamic_profiles_flush_interval: None,
            dynamic_profiles: None,
            dynamic_profile_persistence: None,
            dashboard: None,
            orchestrator: None,
            rag_pipeline: None,
            memory_manager: None,
            cached_embedding_provider: None,
            framework_sync_pipeline: None,
            framework_store: None,
            vault_registry: None,
            canvas_storage: None,
            uptime_interval: None,
            identity_manager: None,
            checkpoint_store: None,
            learning_storage: None,
            provider_health: None,
            daemon_storage: None,
            channel,
        }
    }
}

const SHUTDOWN_TASK_REASON: &str =
    "Task interrupted by system shutdown. Resume is available after restart.";
const TIMEOUT_MESSAGE: &str = "Shutdown timeout exceeded";

fn meta(entries: &[(&str, Value)]) -> Option<Meta> {
    Some(
        entries
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect(),
    )
}

/// Runs one disposal step in isolation: what it throws is logged and passed over.
async fn run_step(logger: &Logger, name: &str, run: StepRun) {
    finish_step(logger, name, run.answer()).await;
}

async fn finish_step(logger: &Logger, name: &str, run: impl Future<Output = Result<(), String>>) {
    if let Err(error) = run.await {
        let _ = logger.warn(
            "Shutdown step failed (continuing)",
            meta(&[
                ("step", Value::from(name)),
                ("error", Value::from(error.as_str())),
            ]),
        );
    }
    // The promise of `runStep` itself.
    yield_now().await;
}

async fn optional_step(logger: &Logger, name: &str, step: Option<&Step>) {
    if let Some(step) = step {
        run_step(logger, name, step()).await;
    }
}

fn fail_incomplete_tasks_in_storage(
    logger: &Logger,
    storage: &dyn ShutdownTaskStorage,
    reason: &JsString,
) -> Result<(), String> {
    let active = storage.load_incomplete()?;
    if active.is_empty() {
        return Ok(());
    }
    let _ = logger.info(
        "Persisting shutdown failure state for active tasks",
        meta(&[("count", Value::from(active.len() as f64))]),
    );
    for task in &active {
        storage.update_error(&task.id, reason)?;
        let _ = logger.warn(
            "Task marked as failed in storage on shutdown",
            meta(&[
                ("taskId", Value::from(task.id.as_str())),
                ("previousStatus", Value::from(task.status.as_str())),
            ]),
        );
    }
    Ok(())
}

async fn graceful_shutdown(logger: &'static Logger, o: Rc<ShutdownOptions>) -> Result<(), String> {
    let _ = logger.info("Shutting down Strada Brain...", None);
    let reason = JsString::from(SHUTDOWN_TASK_REASON);

    let cleanup = o.cleanup_interval.clone();
    run_step(
        logger,
        "cleanupInterval",
        StepRun::Done({
            if let Some(timer) = cleanup {
                timer.clear();
            }
            Ok(())
        }),
    )
    .await;

    optional_step(logger, "messageRouter", o.message_router.as_ref()).await;
    optional_step(logger, "progressReporter", o.progress_reporter.as_ref()).await;
    optional_step(logger, "autoUpdater", o.auto_updater.as_ref()).await;
    optional_step(logger, "soulLoader", o.soul_loader.as_ref()).await;
    optional_step(logger, "digestReporter", o.digest_reporter.as_ref()).await;
    optional_step(logger, "notificationRouter", o.notification_router.as_ref()).await;
    optional_step(logger, "delegationManager", o.delegation_manager.as_ref()).await;
    optional_step(logger, "agentManager", o.agent_manager.as_ref()).await;
    optional_step(logger, "heartbeatLoop", o.heartbeat_loop.as_ref()).await;
    optional_step(logger, "chainManager", o.chain_manager.as_ref()).await;
    // Producers of new task work stop before the executor shuts down and the in-flight tasks
    // are failed.
    optional_step(logger, "realTreeGuardian", o.real_tree_guardian.as_ref()).await;
    optional_step(logger, "campaignManager", o.campaign_manager.as_ref()).await;
    optional_step(logger, "backgroundExecutor", o.background_executor.as_ref()).await;

    if let Some(fail) = &o.task_manager {
        run_step(logger, "taskManager", StepRun::Done(fail(&reason))).await;
    } else if let Some(storage) = &o.task_storage {
        let failed = fail_incomplete_tasks_in_storage(logger, storage.as_ref(), &reason);
        run_step(logger, "failIncompleteTasks", StepRun::Done(failed)).await;
    }

    if o.has_stoppable_servers {
        let stopping = o.stoppable_servers.iter().map(|stop| stop()).collect();
        finish_step(logger, "stoppableServers", all_of(stopping)).await;
    }

    // Drain the event bus and the learning queue before the pipeline stops.
    optional_step(logger, "eventBus", o.event_bus.as_ref()).await;
    optional_step(logger, "learningQueue", o.learning_queue.as_ref()).await;
    optional_step(logger, "learningPipeline", o.learning_pipeline.as_ref()).await;
    optional_step(logger, "metricsStorage", o.metrics_storage.as_ref()).await;
    optional_step(logger, "goalStorage", o.goal_storage.as_ref()).await;
    if let Some(storage) = &o.task_storage {
        run_step(logger, "taskStorage", StepRun::Done(storage.close())).await;
    }
    optional_step(logger, "providerManager", o.provider_manager.as_ref()).await;
    let registry = o
        .tool_registry
        .as_ref()
        .map_or(StepRun::Done(Ok(())), |s| s());
    run_step(logger, "toolRegistry", registry).await;
    optional_step(logger, "mcpConnections", o.mcp_connections.as_ref()).await;
    optional_step(logger, "modelIntelligence", o.model_intelligence.as_ref()).await;

    // The dynamic profiles: stop the flush timer, persist the last state, close the handle.
    if let Some(timer) = &o.dynamic_profiles_flush_interval {
        timer.clear();
    }
    optional_step(logger, "dynamicProfiles", o.dynamic_profiles.as_ref()).await;
    optional_step(
        logger,
        "dynamicProfilePersistence",
        o.dynamic_profile_persistence.as_ref(),
    )
    .await;
    optional_step(logger, "dashboard", o.dashboard.as_ref()).await;
    optional_step(logger, "orchestrator", o.orchestrator.as_ref()).await;
    optional_step(logger, "ragPipeline", o.rag_pipeline.as_ref()).await;
    optional_step(logger, "memoryManager", o.memory_manager.as_ref()).await;
    // After RAG and memory have stopped using it.
    optional_step(
        logger,
        "cachedEmbeddingProvider",
        o.cached_embedding_provider.as_ref(),
    )
    .await;
    optional_step(
        logger,
        "frameworkSyncPipeline",
        o.framework_sync_pipeline.as_ref(),
    )
    .await;
    optional_step(logger, "frameworkStore", o.framework_store.as_ref()).await;
    optional_step(logger, "vaultRegistry", o.vault_registry.as_ref()).await;
    optional_step(logger, "canvasStorage", o.canvas_storage.as_ref()).await;
    if let Some(timer) = &o.uptime_interval {
        timer.clear();
        run_step(logger, "uptimeInterval", StepRun::Done(Ok(()))).await;
    }
    optional_step(logger, "identityManager", o.identity_manager.as_ref()).await;
    optional_step(logger, "checkpointStore", o.checkpoint_store.as_ref()).await;
    optional_step(logger, "learningStorage", o.learning_storage.as_ref()).await;
    optional_step(logger, "providerHealthRegistry", o.provider_health.as_ref()).await;
    // Last of the stores: it is kept open for the daemon's lifetime.
    optional_step(logger, "daemonStorage", o.daemon_storage.as_ref()).await;
    run_step(logger, "channel", (o.channel)()).await;
    let _ = logger.info("Strada Brain stopped.", None);
    Ok(())
}

/// `Promise.all` of stops that have started: the first rejection is the answer, the rest go on.
async fn all_of(tasks: Vec<Task<Result<(), String>>>) -> Result<(), String> {
    sb_rt::try_all(tasks).await.map(|_| ())
}

async fn run(
    logger: &'static Logger,
    options: Rc<ShutdownOptions>,
    exit: Rc<dyn Fn(i32)>,
) -> Result<(), Failure> {
    let work = start(graceful_shutdown(logger, options));
    let limit: Task<Result<(), String>> = Task::pending();
    let expired = limit.clone();
    let timer = set_timeout(SHUTDOWN_TIMEOUT_MS, move || {
        expired.settle(Err(TIMEOUT_MESSAGE.to_owned()));
    });
    let won = race(vec![work, limit]).await;
    let result = match won.value {
        Ok(()) => Ok(()),
        Err(error) if error == TIMEOUT_MESSAGE => {
            let _ = logger.error(
                format!(
                    "Forced shutdown: graceful shutdown took longer than {}s; pending I/O may be interrupted",
                    SHUTDOWN_TIMEOUT_MS / 1000.0
                ),
                None,
            );
            exit(1);
            Err(Failure::Error {
                message: error,
                stack: None,
            })
        }
        Err(error) => Err(Failure::Error {
            message: error,
            stack: None,
        }),
    };
    // Cleared so that the losing branch cannot keep the process alive.
    timer.clear();
    result
}

/// The `shutdown` the bootstrap hands out: the first call runs it, every call answers with that
/// run. `exit` is `process.exit`, which a run past the time limit calls.
pub fn create_shutdown_handler(
    options: ShutdownOptions,
    exit: Rc<dyn Fn(i32)>,
) -> Result<ShutdownStep, NotInitialized> {
    let logger = get_logger()?;
    let options = Rc::new(options);
    let running: RefCell<Option<Task<Result<(), Failure>>>> = RefCell::default();
    Ok(Rc::new(move || {
        if let Some(task) = running.borrow().clone() {
            return task;
        }
        let task = start(run(logger, options.clone(), exit.clone()));
        *running.borrow_mut() = Some(task.clone());
        task
    }))
}
