//! Construction, the late setters, routing and the lifecycle of an agent.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::VaultRegistry;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::multi::agent_types::{
    AgentBudgetEvent, AgentConfig, AgentInstance, AgentStatus, resolve_agent_key,
};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::tasks::types::{
    ClassificationResult, Task as TaskRow, get_task_conversation_key,
};
use sb_contracts::traits::{CommandGate, MonitorSink, NodeSupervisor, TaskControl};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_goals::tasks::command_detector::{Detection, detect_command};
use sb_js::JsString;
use sb_js::number::to_fixed;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_log::logger::{Meta, get_logger_safe};
use sb_log::runtime_paths::Env;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::identity::identity_state::IdentityState;
use sb_rt::{Emit, Task, TimerHandle, date_now, set_interval, start};
use sb_security::security::dm_policy::DMPolicy;
use sb_security::security::user_authorized_paths::AuthorizedStore;
use sb_sqlite::Db;

use super::burst::PendingBackgroundBatch;
use super::types::{
    AgentManagerError, AgentOrchestrator, AgentOrchestratorFactory, DelegationToolFactory,
    MemoryConfig, ToolRegistryLike,
};
use crate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use crate::agents::multi::agent_registry::AgentRegistry;
use crate::agents::multi::delegation::delegation_manager::FrameworkGetter;
use crate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;

/// What constructing an [`AgentManager`] takes.
pub struct AgentManagerOptions {
    /// One authorization store shared with the root orchestrator.
    pub authorized_paths_store: Option<Rc<RefCell<AuthorizedStore>>>,
    /// Live framework knowledge for agent orchestrators.
    pub framework_prompt_generator: Option<FrameworkGetter>,
    pub config: AgentConfig,
    pub registry: Rc<AgentRegistry>,
    pub budget_tracker: Rc<AgentBudgetTracker>,
    pub event_bus: Rc<dyn Emit<LearningEvent>>,
    pub provider_manager: Rc<dyn EngineProviderManager>,
    pub tool_registry: Rc<dyn ToolRegistryLike>,
    pub channel: Rc<dyn sb_agent::agents::orchestrator::OrchestratorChannel>,
    pub project_path: String,
    pub read_only: bool,
    pub require_confirmation: bool,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub default_language: Option<String>,
    pub stream_initial_timeout_ms: Option<f64>,
    pub stream_stall_timeout_ms: Option<f64>,
    pub streaming_enabled: Option<bool>,
    pub strada_deps: StradaDepsStatus,
    pub strada_config: Option<StradaDependencyConfig>,
    pub goal_decomposer: Option<Rc<GoalDecomposer>>,
    pub get_identity_state: Option<Rc<dyn Fn() -> IdentityState>>,
    pub re_retrieval_config: Option<ReRetrievalConfig>,
    pub embedding_provider: Option<Rc<dyn IEmbeddingProvider>>,
    pub memory_config: MemoryConfig,
    pub soul_loader: Option<Rc<SoulLoader>>,
    pub dm_policy: Option<Rc<DMPolicy>>,
    pub user_profile_store: Option<Rc<UserProfileStore>>,
    pub message_burst_window_ms: Option<f64>,
    pub max_burst_messages: Option<f64>,
    pub supervisor_brain: Option<Rc<dyn NodeSupervisor>>,
    pub goal_storage: Option<Rc<GoalStorage>>,
    pub vault_registry: Option<VaultRegistry>,
    pub vault_write_hook_budget_ms: Option<f64>,
    /// The process's one provider router.
    pub provider_router: Option<Rc<ProviderRouter>>,
    /// The run dependencies bootstrap gives the root orchestrator.
    pub shared_orchestrator_deps: SharedOrchestratorDeps,
    /// The process's task checkpoint store, shared with the root orchestrator.
    pub task_checkpoint_store: Option<Rc<TaskCheckpointStore>>,

    // What the original takes from the process.
    pub env: Env,
    pub provider_health: ProviderHealthRegistry,
    /// The database thread of the agent memories.
    pub memory_db: Db,
    /// `new Orchestrator(..)`: [`super::agent_orchestrator_factory`] unless a test stands in.
    pub create_orchestrator: AgentOrchestratorFactory,
}

/// An agent in memory, with its resources. Shared: identity is the live agent.
pub(super) struct LiveAgent {
    /// Replaced whole, as the original's `{ ...instance, field }`.
    pub instance: RefCell<AgentInstance>,
    pub orchestrator: Rc<dyn AgentOrchestrator>,
    pub memory: AgentDbMemory,
}

impl LiveAgent {
    pub(super) fn instance(&self) -> AgentInstance {
        self.instance.borrow().clone()
    }
}

/// The task queries the manager reads: active tasks per chat and, when the manager provides it,
/// across all chats.
pub trait AgentTaskView {
    fn list_active_tasks(&self, chat_id: &str) -> Result<Vec<TaskRow>, AppError>;
    /// `listAllActiveTasks?()`: `None` where there is no such method.
    fn list_all_active_tasks(&self) -> Option<Result<Vec<TaskRow>, AppError>> {
        None
    }
}

/// The view of a task manager that has both.
pub struct TaskControlView(pub Rc<dyn TaskControl>);

impl AgentTaskView for TaskControlView {
    fn list_active_tasks(&self, chat_id: &str) -> Result<Vec<TaskRow>, AppError> {
        self.0.list_active_tasks(chat_id.to_owned())
    }
    fn list_all_active_tasks(&self) -> Option<Result<Vec<TaskRow>, AppError>> {
        Some(self.0.list_all_active_tasks())
    }
}

/// `(msg, agent, orchestrator) => Promise<void> | void`.
pub type BackgroundTaskSubmitter = Rc<
    dyn Fn(
        IncomingMessage,
        AgentInstance,
        Rc<dyn AgentOrchestrator>,
    ) -> LocalFuture<'static, Result<(), AppError>>,
>;

/// A creation in flight.
pub(super) type Creation = Task<Result<Rc<LiveAgent>, AppError>>;

/// The agent manager.
pub struct AgentManager {
    pub(super) opts: AgentManagerOptions,
    /// Live agents by `channelType:chatId`.
    pub(super) agents: RefCell<LinkedHashMap<String, Rc<LiveAgent>>>,
    /// Creations in flight, by key.
    pub(super) creating: RefCell<LinkedHashMap<String, Creation>>,
    /// In-flight request counts by key: a busy agent is not evicted.
    pub(super) in_flight_requests: RefCell<LinkedHashMap<String, f64>>,
    idle_check_interval: RefCell<Option<TimerHandle>>,
    pub(super) delegation_tool_factory: RefCell<Option<DelegationToolFactory>>,
    pub(super) unified_budget_manager: RefCell<Option<Rc<UnifiedBudgetManager>>>,
    pub(super) command_handler: RefCell<Option<Rc<dyn CommandGate>>>,
    pub(super) background_task_submitter: RefCell<Option<BackgroundTaskSubmitter>>,
    pub(super) pending_background_batches:
        RefCell<LinkedHashMap<String, Rc<RefCell<PendingBackgroundBatch>>>>,
    pub(super) queue_notice_cooldowns: RefCell<LinkedHashMap<String, f64>>,
    pub(super) message_burst_window_ms: f64,
    pub(super) max_burst_messages: f64,
    pub(super) task_manager: RefCell<Option<Rc<dyn AgentTaskView>>>,
    pub(super) workspace_bus: RefCell<Option<WorkspaceBus>>,
    pub(super) monitor_lifecycle: RefCell<Option<Rc<dyn MonitorSink>>>,
    /// Background re-embed passes, chained so one runs at a time.
    pub(super) memory_re_embed_queue: RefCell<Task<()>>,
}

impl AgentManager {
    pub fn new(opts: AgentManagerOptions) -> Rc<Self> {
        let message_burst_window_ms = opts.message_burst_window_ms.unwrap_or(0.0);
        let max_burst_messages = opts.max_burst_messages.unwrap_or(1.0);
        let settled = Task::pending();
        settled.settle(());
        let manager = Rc::new(AgentManager {
            opts,
            agents: RefCell::default(),
            creating: RefCell::default(),
            in_flight_requests: RefCell::default(),
            idle_check_interval: RefCell::default(),
            delegation_tool_factory: RefCell::default(),
            unified_budget_manager: RefCell::default(),
            command_handler: RefCell::default(),
            background_task_submitter: RefCell::default(),
            pending_background_batches: RefCell::default(),
            queue_notice_cooldowns: RefCell::default(),
            message_burst_window_ms,
            max_burst_messages,
            task_manager: RefCell::default(),
            workspace_bus: RefCell::default(),
            monitor_lifecycle: RefCell::default(),
            memory_re_embed_queue: RefCell::new(settled),
        });

        // Periodic idle eviction check, at half the timeout.
        let idle = manager.opts.config.idle_timeout_ms;
        if idle > 0.0 {
            let weak = Rc::downgrade(&manager);
            let every = if idle / 2.0 > 1000.0 {
                idle / 2.0
            } else {
                1000.0
            };
            let timer = set_interval(every, move || {
                if let Some(manager) = weak.upgrade() {
                    manager.evict_idle_agents();
                }
            });
            timer.unref();
            *manager.idle_check_interval.borrow_mut() = Some(timer);
        }
        manager
    }

    /// The factory of the delegation tools each agent gets.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn delegation_factory_for_tests(&self) -> Option<DelegationToolFactory> {
        self.delegation_tool_factory.borrow().clone()
    }

    /// Sets the factory of the delegation tools each agent gets.
    pub fn set_delegation_factory(&self, factory: DelegationToolFactory) {
        *self.delegation_tool_factory.borrow_mut() = Some(factory);
    }

    pub fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        *self.unified_budget_manager.borrow_mut() = Some(manager.clone());
        // Without it an agent's run has no USD cap.
        for live in self.live_agents() {
            live.orchestrator
                .set_unified_budget_manager(manager.clone());
        }
    }

    /// Sets the command handler, so that prefix commands bypass the model.
    pub fn set_command_handler(&self, handler: Rc<dyn CommandGate>) {
        *self.command_handler.borrow_mut() = Some(handler.clone());
        for live in self.live_agents() {
            live.orchestrator.set_command_gate(Some(handler.clone()));
        }
    }

    /// Routes non-command messages into the background task system.
    pub fn set_background_task_submitter(&self, submitter: BackgroundTaskSubmitter) {
        *self.background_task_submitter.borrow_mut() = Some(submitter);
    }

    /// For tests: the submitter that was set.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn background_task_submitter(&self) -> Option<BackgroundTaskSubmitter> {
        self.background_task_submitter.borrow().clone()
    }

    pub fn set_task_manager(&self, task_manager: Rc<dyn AgentTaskView>) {
        *self.task_manager.borrow_mut() = Some(task_manager);
    }

    pub fn set_workspace_runtime(&self, bus: WorkspaceBus, lifecycle: Rc<dyn MonitorSink>) {
        *self.workspace_bus.borrow_mut() = Some(bus.clone());
        *self.monitor_lifecycle.borrow_mut() = Some(lifecycle.clone());
        for live in self.live_agents() {
            live.orchestrator.set_workspace_bus(bus.clone());
            live.orchestrator.set_monitor_lifecycle(lifecycle.clone());
        }
    }

    pub(super) fn live_agents(&self) -> Vec<Rc<LiveAgent>> {
        self.agents.borrow().values().cloned().collect()
    }

    /// Routes a message to its agent, made on the first message. The answer is a refusal, if
    /// there is one; a turn's own reply goes through the channel.
    pub async fn route_message(
        self: Rc<Self>,
        msg: IncomingMessage,
    ) -> Result<Option<JsString>, AppError> {
        // Prefix commands before the agent.
        let handler = self.command_handler.borrow().clone();
        if let Some(handler) = handler
            && !sb_js::trim(&msg.text.to_string_lossy()).is_empty()
        {
            let detected = match detect_command(&msg.text) {
                Detection::Classified(ClassificationResult::Command(parsed)) => {
                    Some((Some(parsed.command), None, parsed.args))
                }
                Detection::ObjectMember { member, args } => Some((None, Some(member), args)),
                Detection::Classified(ClassificationResult::TaskRequest(_)) => None,
            };
            if let Some((command, member, args)) = detected {
                let chat_id = msg.chat_id.clone();
                let user_id = Some(msg.user_id.clone());
                let channel_type = Some(msg.channel_type.as_str().to_owned());
                let handled = start(async move {
                    match (command, member) {
                        (Some(command), _) => {
                            handler
                                .handle(chat_id, command, args, user_id, channel_type)
                                .await
                        }
                        (None, Some(member)) => {
                            handler
                                .handle_object_member(chat_id, member, args, user_id, channel_type)
                                .await
                        }
                        (None, None) => Ok(()),
                    }
                });
                handled.await?;
                return Ok(None);
            }
        }

        let live = start(self.clone().resolve_agent(msg.clone())).await?;

        // Budget check before processing.
        let instance = live.instance();
        if self
            .opts
            .budget_tracker
            .is_agent_exceeded(&instance.id, instance.budget_cap_usd)?
        {
            self.opts
                .registry
                .update_status(&instance.id, AgentStatus::BudgetExceeded)?;
            let instance = AgentInstance {
                status: AgentStatus::BudgetExceeded,
                ..instance
            };
            *live.instance.borrow_mut() = instance.clone();
            let usage = self
                .opts
                .budget_tracker
                .get_agent_usage(&instance.id, Some(instance.budget_cap_usd))?;
            self.opts
                .event_bus
                .emit(&LearningEvent::AgentBudgetExceeded(AgentBudgetEvent {
                    lifecycle: self.build_lifecycle_event(&instance),
                    used_usd: usage.used_usd,
                    cap_usd: instance.budget_cap_usd,
                    pct: usage.pct,
                }));
            let used = to_fixed(usage.used_usd, 2).map_err(|e| AppError::new(e.to_string()))?;
            // Read after the event: a listener may have set another cap.
            let cap = live.instance.borrow().budget_cap_usd;
            let cap = to_fixed(cap, 2).map_err(|e| AppError::new(e.to_string()))?;
            return Ok(Some(JsString::from(
                format!(
                    "Agent budget exceeded (${used} / ${cap}). Please increase the budget or wait for the rolling window to reset."
                )
                .as_str(),
            )));
        }

        if instance.status == AgentStatus::Stopped {
            return Ok(Some(JsString::from(
                "Agent is stopped. Use startAgent to resume.",
            )));
        }

        let now = date_now();
        self.opts.registry.update_last_activity(&instance.id, now)?;
        let instance = AgentInstance {
            last_activity: now,
            ..instance
        };
        *live.instance.borrow_mut() = instance.clone();

        let submitter = self.background_task_submitter.borrow().clone();
        if let Some(submitter) = submitter {
            if self.message_burst_window_ms > 0.0 && self.max_burst_messages > 1.0 {
                self.buffer_background_message(msg, live);
            } else {
                let queued = self.has_active_task_for_conversation(&msg)?;
                let submitted = submitter(msg.clone(), live.instance(), live.orchestrator.clone());
                start(submitted).await?;
                let key = get_task_conversation_key(
                    &msg.chat_id,
                    msg.channel_type.as_str(),
                    msg.conversation_id.as_deref(),
                );
                let chat_id = msg.chat_id.clone();
                start(
                    self.clone()
                        .send_burst_or_queue_notice(vec![msg], queued, key, chat_id),
                )
                .await?;
                self.sync_memory_count(&live)?;
            }
            return Ok(None);
        }

        // Through the agent's orchestrator, the agent marked busy meanwhile.
        let request_key = live.instance.borrow().key.clone();
        self.begin_request(&request_key);
        let result = start(live.orchestrator.handle_message(msg)).await;
        self.end_request(&request_key);
        self.sync_memory_count(&live)?;
        result.map(|()| None)
    }

    /// Marks an agent as having a request in flight.
    fn begin_request(&self, key: &str) {
        let mut requests = self.in_flight_requests.borrow_mut();
        let next = requests.get(key).copied().unwrap_or(0.0) + 1.0;
        requests.replace(key.to_owned(), next);
    }

    fn end_request(&self, key: &str) {
        let mut requests = self.in_flight_requests.borrow_mut();
        let next = requests.get(key).copied().unwrap_or(0.0) - 1.0;
        if next <= 0.0 {
            requests.remove(key);
        } else {
            requests.replace(key.to_owned(), next);
        }
    }

    /// True when the agent has a request in flight or an active task on its orchestrator.
    pub(super) fn is_agent_busy(&self, live: &LiveAgent) -> bool {
        let key = live.instance.borrow().key.clone();
        if self
            .in_flight_requests
            .borrow()
            .get(&key)
            .copied()
            .unwrap_or(0.0)
            > 0.0
        {
            return true;
        }
        self.has_active_task_for_agent(live)
    }

    fn has_active_task_for_agent(&self, live: &LiveAgent) -> bool {
        let Some(task_manager) = self.task_manager.borrow().clone() else {
            return false;
        };
        let instance = live.instance();
        // All active tasks when available: an agent can own tasks submitted under an earlier
        // chat id than the one it was last synced to.
        let tasks = match task_manager.list_all_active_tasks() {
            Some(tasks) => tasks,
            None => task_manager.list_active_tasks(&instance.chat_id),
        };
        match tasks {
            Ok(tasks) => tasks.iter().any(|task| {
                task.agent_id.as_deref() == Some(instance.id.as_str()) || {
                    let conversation = task
                        .conversation_id
                        .as_deref()
                        .map(sb_js::trim)
                        .filter(|id| !id.is_empty())
                        .unwrap_or(&task.chat_id);
                    resolve_agent_key(&ChannelType::from(task.channel_type.as_str()), conversation)
                        == instance.key
                }
            }),
            Err(error) => {
                // Unknown means busy.
                let mut meta = Meta::new();
                meta.insert("agentId", instance.id.as_str());
                meta.insert("error", error.message);
                let _ = get_logger_safe().warn(
                    "Could not read active tasks for the eviction guard",
                    Some(meta),
                );
                true
            }
        }
    }

    /// Stops an agent: no more messages reach it.
    pub async fn stop_agent(self: Rc<Self>, id: String, force: bool) -> Result<(), AppError> {
        let Some(live) = self.find_live_agent_by_id(&id) else {
            return Ok(());
        };

        // A forced stop closes the agent's memory: refused while a task runs on it.
        if force && self.is_agent_busy(&live) {
            return Err(AgentManagerError::ActiveTask(id).into());
        }

        // Buffered messages were never submitted: the user is told which.
        let key = live.instance.borrow().key.clone();
        let batch = self.pending_background_batches.borrow().get(&key).cloned();
        if let Some(batch) = batch {
            let timer = batch.borrow_mut().timer.take();
            if let Some(timer) = timer {
                timer.clear();
            }
            self.pending_background_batches.borrow_mut().remove(&key);
            self.report_dropped_burst("stopAgent", std::slice::from_ref(&batch));
            let notice = super::burst::stopped_notice(&batch.borrow());
            if let Some((chat_id, text)) = notice {
                let channel = self.opts.channel.clone();
                let chat = chat_id.clone();
                let sent = start(async move { channel.send_text(&chat, &text).await });
                if let Err(err) = sent.await {
                    let mut meta = Meta::new();
                    meta.insert("chatId", chat_id.as_str());
                    meta.insert("error", err.message);
                    let _ = get_logger_safe()
                        .warn("Failed to send the dropped-message notice", Some(meta));
                }
            }
        }

        self.opts
            .registry
            .update_status(&id, AgentStatus::Stopped)?;
        let instance = AgentInstance {
            status: AgentStatus::Stopped,
            ..live.instance()
        };
        *live.instance.borrow_mut() = instance;

        if force {
            live.orchestrator.cleanup_sessions()?;
            // The session writes land before the memory they write to closes.
            live.orchestrator.dispose().await;
            let memory = live.memory.clone();
            let _ = start(async move { memory.shutdown().await }).await;
            let key = live.instance.borrow().key.clone();
            self.agents.borrow_mut().remove(&key);
        }

        let instance = live.instance();
        self.opts.event_bus.emit(&LearningEvent::AgentStopped(
            self.build_lifecycle_event(&instance),
        ));
        Ok(())
    }

    /// Restarts a stopped agent.
    pub async fn start_agent(self: Rc<Self>, id: String) -> Result<(), AppError> {
        let live = match self.find_live_agent_by_id(&id) {
            Some(live) => live,
            None => {
                let Some(persisted) = self.opts.registry.get_by_id(&id)? else {
                    return Ok(());
                };
                start(self.clone().load_agent(persisted)).await?
            }
        };

        self.opts.registry.update_status(&id, AgentStatus::Active)?;
        let instance = AgentInstance {
            status: AgentStatus::Active,
            ..live.instance()
        };
        *live.instance.borrow_mut() = instance.clone();

        self.opts.event_bus.emit(&LearningEvent::AgentStarted(
            self.build_lifecycle_event(&instance),
        ));
        Ok(())
    }

    /// Shuts every agent down.
    pub async fn shutdown(self: Rc<Self>) -> Result<(), AppError> {
        let interval = self.idle_check_interval.borrow_mut().take();
        if let Some(interval) = interval {
            interval.clear();
        }

        // Buffered burst messages are dropped on purpose, and named.
        let dropped: Vec<_> = self
            .pending_background_batches
            .borrow()
            .values()
            .cloned()
            .collect();
        for batch in &dropped {
            let timer = batch.borrow_mut().timer.take();
            if let Some(timer) = timer {
                timer.clear();
            }
        }
        self.pending_background_batches.borrow_mut().clear();
        self.report_dropped_burst("shutdown", &dropped);

        let mut closing = Vec::new();
        for live in self.live_agents() {
            live.orchestrator.cleanup_sessions()?;
            // The session writes land before the memory they write to closes.
            closing.push(start(async move {
                live.orchestrator.dispose().await;
                let memory = live.memory.clone();
                let _ = start(async move { memory.shutdown().await }).await;
            }));
        }

        sb_rt::all(closing).await;
        self.agents.borrow_mut().clear();
        // The memories stopped their passes; queued ones find them closed.
        let queue = self.memory_re_embed_queue.borrow().clone();
        queue.await;
        Ok(())
    }

    /// Sets an agent's budget cap.
    pub fn set_budget_cap(&self, id: &str, cap_usd: f64) -> Result<(), AppError> {
        let Some(persisted) = self.opts.registry.get_by_id(id)? else {
            return Ok(());
        };
        let updated = AgentInstance {
            budget_cap_usd: cap_usd,
            ..persisted
        };
        self.opts.registry.upsert(&updated)?;

        if let Some(live) = self.find_live_agent_by_id(id) {
            let instance = AgentInstance {
                budget_cap_usd: cap_usd,
                ..live.instance()
            };
            *live.instance.borrow_mut() = instance;
        }
        Ok(())
    }
}
