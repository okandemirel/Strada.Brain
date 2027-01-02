//! What the ported cases of the agent manager share: the real registry, ledger and agent
//! memories in a temporary folder, and a stand-in orchestrator that keeps what it was told.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{
    FrameworkKnowledge, Orchestrator, OrchestratorOptions, WorkerToolMetadata,
};
use sb_budget::budget::unified_budget_manager::{
    BudgetEvent, BudgetEventBus, BudgetProcessOptions, UnifiedBudgetManager,
};
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::multi::agent_types::{AgentConfig, AgentInstance};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::tasks::types::{Task as TaskRow, TaskStatus, TaskUsageEvent};
use sb_contracts::traits::{CommandGate, MonitorSink};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_orchestrate::agents::multi::agent_budget_tracker::{AgentBudgetTracker, CostOptions};
use sb_orchestrate::agents::multi::agent_manager::{
    AgentManager, AgentManagerOptions, AgentOrchestrator, AgentTaskView, BackgroundTaskSubmitter,
    MemoryConfig, SharedOrchestratorDeps, ToolRegistryLike,
};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Task, start};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

/// What the stand-ins of one case were told, in order.
#[derive(Default)]
pub struct Seen {
    /// The options each stand-in was built from.
    pub built: RefCell<Vec<OrchestratorOptions>>,
    pub stands: RefCell<Vec<Rc<Stand>>>,
    /// The usage each handled message reports.
    pub usage: RefCell<Option<TaskUsageEvent>>,
    /// `sendText(chatId, text)`.
    pub sent: RefCell<Vec<(String, String)>>,
    pub events: RefCell<Vec<(&'static str, String)>>,
}

impl Seen {
    pub fn stand(&self, at: usize) -> Rc<Stand> {
        self.stands.borrow()[at].clone()
    }
    pub fn last(&self) -> Rc<Stand> {
        self.stands.borrow().last().cloned().unwrap()
    }
    pub fn count(&self, name: &str) -> usize {
        self.events.borrow().iter().filter(|e| e.0 == name).count()
    }
}

pub struct Stand {
    seen: std::rc::Weak<Seen>,
    n: usize,
    pub calls: RefCell<Vec<&'static str>>,
    pub messages: RefCell<Vec<IncomingMessage>>,
    /// Holds the next message until settled.
    pub hold_message: RefCell<Option<Task<()>>>,
    /// Holds the session writes of `dispose` until settled.
    pub hold_dispose: RefCell<Option<Task<()>>>,
    pub bus: RefCell<Option<WorkspaceBus>>,
    pub monitor: RefCell<Option<Rc<dyn MonitorSink>>>,
    pub checkpoints: RefCell<Option<Rc<TaskCheckpointStore>>>,
    pub generator: RefCell<Option<Rc<dyn FrameworkKnowledge>>>,
}

impl Stand {
    fn said(&self, call: &'static str) {
        self.calls.borrow_mut().push(call);
    }
    pub fn times(&self, call: &str) -> usize {
        self.calls.borrow().iter().filter(|c| **c == call).count()
    }
}

impl AgentOrchestrator for Stand {
    fn set_unified_budget_manager(&self, _: Rc<UnifiedBudgetManager>) {
        self.said("setUnifiedBudgetManager");
    }
    fn set_workspace_bus(&self, bus: WorkspaceBus) {
        *self.bus.borrow_mut() = Some(bus);
    }
    fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>) {
        *self.monitor.borrow_mut() = Some(lifecycle);
    }
    fn set_goal_storage(&self, _: Rc<GoalStorage>) {
        self.said("setGoalStorage");
    }
    fn set_task_checkpoint_store(&self, store: Rc<TaskCheckpointStore>) {
        *self.checkpoints.borrow_mut() = Some(store);
    }
    fn set_command_gate(&self, _: Option<Rc<dyn CommandGate>>) {
        self.said("setCommandGate");
    }
    fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        *self.generator.borrow_mut() = Some(generator);
        Ok(())
    }
    fn add_tool(&self, _: Rc<dyn ITool>) -> Result<(), AppError> {
        self.said("addTool");
        Ok(())
    }
    fn handle_message(&self, msg: IncomingMessage) -> LocalFuture<'static, Result<(), AppError>> {
        self.said("handleMessage");
        self.messages.borrow_mut().push(msg);
        let gate = self.hold_message.borrow_mut().take();
        let seen = self.seen.upgrade().unwrap();
        let usage = seen.usage.borrow().clone();
        let on_usage = seen.built.borrow()[self.n].on_usage.clone();
        Box::pin(async move {
            if let (Some(usage), Some(on_usage)) = (usage, on_usage) {
                on_usage(usage)?;
            }
            if let Some(gate) = gate {
                gate.await;
            }
            Ok(())
        })
    }
    fn cleanup_sessions(&self) -> Result<(), AppError> {
        self.said("cleanupSessions");
        Ok(())
    }
    fn dispose(&self) -> Task<()> {
        self.said("dispose");
        match self.hold_dispose.borrow().clone() {
            Some(gate) => start(async move { gate.await }),
            None => {
                let done = Task::pending();
                done.settle(());
                done
            }
        }
    }
    fn engine(&self) -> Option<Rc<Orchestrator>> {
        None
    }
}

struct NoTools;

impl ToolRegistryLike for NoTools {
    fn get_all_tools(&self) -> Vec<Rc<dyn ITool>> {
        Vec::new()
    }
    fn get_metadata_map(&self) -> Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>> {
        Rc::default()
    }
}

pub struct Chat(pub Rc<Seen>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chat {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0
            .sent
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for Chat {}

struct Events(Rc<Seen>);

impl sb_rt::Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        let (name, id) = match event {
            LearningEvent::AgentCreated(e) => ("agent:created", &e.agent_id),
            LearningEvent::AgentStarted(e) => ("agent:started", &e.agent_id),
            LearningEvent::AgentStopped(e) => ("agent:stopped", &e.agent_id),
            LearningEvent::AgentEvicted(e) => ("agent:evicted", &e.agent_id),
            LearningEvent::AgentBudgetExceeded(e) => {
                ("agent:budget_exceeded", &e.lifecycle.agent_id)
            }
            _ => panic!("an event the manager does not send"),
        };
        self.0.events.borrow_mut().push((name, id.clone()));
    }
}

#[path = "../../../sb-budget/tests/common/daemon_storage.rs"]
#[allow(dead_code, unused_imports, clippy::unwrap_used, clippy::expect_used)]
pub mod budget_store;

pub struct NoProviders;

impl PickedProviders for NoProviders {}

impl RoutingProviders for NoProviders {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Err(AppError::new("no provider"))
    }
}

impl EngineProviderManager for NoProviders {}

pub struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

/// One case's stores.
pub struct Fx {
    pub dir: tempfile::TempDir,
    pub seen: Rc<Seen>,
    pub registry: Rc<AgentRegistry>,
    pub tracker: Rc<AgentBudgetTracker>,
    pub storage: Rc<DaemonStorage>,
    pub memory_db: sb_sqlite::Db,
    managers: RefCell<Vec<Rc<AgentManager>>>,
    seq: Cell<u32>,
}

impl Fx {
    pub fn new() -> Rc<Self> {
        let dir = tempfile::TempDir::new().unwrap();
        let base = dir.path().to_string_lossy().into_owned();
        let storage = Rc::new(
            DaemonStorage::new(sb_sqlite::Db::spawn().unwrap(), format!("{base}/daemon.db"))
                .with_strada_home(format!("{base}/home")),
        );
        storage.initialize().unwrap();
        let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
        tracker.initialize().unwrap();
        let registry_db = sb_sqlite::Db::spawn().unwrap();
        let handle = registry_db.open(":memory:").unwrap();
        let registry = Rc::new(AgentRegistry::new(registry_db, handle));
        registry.initialize().unwrap();
        Rc::new(Fx {
            dir,
            seen: Rc::default(),
            registry,
            tracker,
            storage,
            memory_db: sb_sqlite::Db::spawn().unwrap(),
            managers: RefCell::default(),
            seq: Cell::new(0),
        })
    }

    pub fn base(&self) -> String {
        self.dir.path().to_string_lossy().into_owned()
    }

    /// The suite's options: a limit of 10, a timeout of 60 s.
    pub fn options(&self) -> AgentManagerOptions {
        let seen = self.seen.clone();
        AgentManagerOptions {
            authorized_paths_store: None,
            framework_prompt_generator: None,
            config: AgentConfig {
                enabled: true,
                default_budget_usd: 5.0,
                max_concurrent: 10.0,
                idle_timeout_ms: 60_000.0,
                max_memory_entries: 1000.0,
            },
            registry: self.registry.clone(),
            budget_tracker: self.tracker.clone(),
            event_bus: Rc::new(Events(self.seen.clone())),
            provider_manager: Rc::new(NoProviders),
            tool_registry: Rc::new(NoTools),
            channel: Rc::new(Chat(self.seen.clone())),
            project_path: "/fake/project".to_owned(),
            read_only: false,
            require_confirmation: false,
            rag_pipeline: None,
            default_language: None,
            stream_initial_timeout_ms: None,
            stream_stall_timeout_ms: None,
            streaming_enabled: Some(false),
            strada_deps: Default::default(),
            strada_config: None,
            goal_decomposer: None,
            get_identity_state: None,
            re_retrieval_config: None,
            embedding_provider: None,
            memory_config: MemoryConfig {
                dimensions: 768.0,
                db_base_path: self.base(),
                embedding: None,
            },
            soul_loader: None,
            dm_policy: None,
            user_profile_store: None,
            message_burst_window_ms: None,
            max_burst_messages: None,
            supervisor_brain: None,
            goal_storage: None,
            vault_registry: None,
            vault_write_hook_budget_ms: None,
            provider_router: None,
            shared_orchestrator_deps: SharedOrchestratorDeps::default(),
            task_checkpoint_store: None,
            env: sb_log::runtime_paths::Env::from(sb_replay::tool_failure_env()),
            provider_health: ProviderHealthRegistry::new(Default::default(), Default::default()),
            memory_db: self.memory_db.clone(),
            create_orchestrator: Rc::new(move |options: OrchestratorOptions| {
                let n = seen.built.borrow().len();
                seen.built.borrow_mut().push(options);
                let stand = Rc::new(Stand {
                    seen: Rc::downgrade(&seen),
                    n,
                    calls: RefCell::default(),
                    messages: RefCell::default(),
                    hold_message: RefCell::default(),
                    hold_dispose: RefCell::default(),
                    bus: RefCell::default(),
                    monitor: RefCell::default(),
                    checkpoints: RefCell::default(),
                    generator: RefCell::default(),
                });
                seen.stands.borrow_mut().push(stand.clone());
                Ok(stand as Rc<dyn AgentOrchestrator>)
            }),
        }
    }

    /// A manager over `options`, shut down when the case ends.
    pub fn manager_with(&self, change: impl FnOnce(&mut AgentManagerOptions)) -> Rc<AgentManager> {
        let mut options = self.options();
        change(&mut options);
        let manager = AgentManager::new(options);
        self.managers.borrow_mut().push(manager.clone());
        manager
    }

    pub fn manager(&self) -> Rc<AgentManager> {
        self.manager_with(|_| {})
    }

    pub fn msg(&self, chat: &str, text: &str) -> IncomingMessage {
        self.seq.set(self.seq.get() + 1);
        IncomingMessage {
            channel_type: ChannelType::from("web"),
            chat_id: chat.to_owned(),
            conversation_id: None,
            monitor_scope: None,
            user_id: "user-1".to_owned(),
            text: JsString::from(text),
            attachments: None,
            reply_to: None,
            reply_token: None,
            timestamp: 0.0,
        }
    }

    /// The ledger's file through the budget crate's store.
    pub fn budget_store(&self) -> Rc<budget_store::DaemonStorage> {
        Rc::new(budget_store::DaemonStorage::open(&format!(
            "{}/daemon.db",
            self.base()
        )))
    }

    pub fn unified(&self) -> Rc<UnifiedBudgetManager> {
        self.storage.migrate_budget_source().unwrap();
        Rc::new(UnifiedBudgetManager::new(
            self.budget_store(),
            Rc::new(Quiet),
            Some(Rc::new(|_: &str| None)),
            BudgetProcessOptions::default(),
        ))
    }

    pub fn row(&self, at: usize) -> AgentInstance {
        self.registry.get_all().unwrap()[at].clone()
    }
}

/// `routeMessage`: what it refused with.
pub async fn route(manager: &Rc<AgentManager>, msg: IncomingMessage) -> Option<String> {
    start(manager.clone().route_message(msg))
        .await
        .unwrap()
        .map(|text| text.to_string_lossy())
}

/// Runs a case under a virtual clock and shuts its managers down.
pub fn run<F: Future<Output = ()> + 'static>(case: impl FnOnce(Rc<Fx>) -> F + 'static) {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        let fx = Fx::new();
        case(fx.clone()).await;
        let managers = fx.managers.borrow().clone();
        for manager in managers {
            start(manager.shutdown()).await.unwrap();
        }
    })
    .unwrap();
}

/// What the background submitter was handed.
pub type Submission = (IncomingMessage, AgentInstance, Rc<dyn AgentOrchestrator>);

pub fn submitted() -> (BackgroundTaskSubmitter, Rc<RefCell<Vec<Submission>>>) {
    let calls: Rc<RefCell<Vec<Submission>>> = Rc::default();
    let kept = calls.clone();
    let submitter: BackgroundTaskSubmitter = Rc::new(move |msg, agent, orchestrator| {
        kept.borrow_mut().push((msg, agent, orchestrator));
        Box::pin(std::future::ready(Ok(())))
    });
    (submitter, calls)
}

/// `(chatId, conversationId, agentId)` of an active task on the web channel.
pub type TaskSpec = (&'static str, Option<&'static str>, Option<String>);

/// The task queries of a case.
#[derive(Default)]
pub struct Tasks {
    pub rows: RefCell<Vec<TaskSpec>>,
    pub list_all: bool,
}

impl Tasks {
    fn listed(&self, chat: Option<&str>) -> Vec<TaskRow> {
        self.rows
            .borrow()
            .iter()
            .filter(|t| chat.is_none_or(|c| t.0 == c))
            .map(|(chat_id, conversation, agent_id)| TaskRow {
                estimated_cost_usd: None,
                id: "task_1".to_owned(),
                chat_id: (*chat_id).to_owned(),
                channel_type: "web".to_owned(),
                conversation_id: conversation.map(str::to_owned),
                monitor_scope: None,
                user_id: None,
                goal_root_id: None,
                agent_id: agent_id.clone(),
                campaign_id: None,
                title: JsString::from("t"),
                status: TaskStatus::Executing,
                prompt: JsString::from("p"),
                result: None,
                verification: None,
                error: None,
                progress: Vec::new(),
                created_at: 0.0,
                updated_at: 0.0,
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
            })
            .collect()
    }
}

impl AgentTaskView for Tasks {
    fn list_active_tasks(&self, chat_id: &str) -> Result<Vec<TaskRow>, AppError> {
        Ok(self.listed(Some(chat_id)))
    }
    fn list_all_active_tasks(&self) -> Option<Result<Vec<TaskRow>, AppError>> {
        self.list_all.then(|| Ok(self.listed(None)))
    }
}

/// The memory of the n-th orchestrator built.
pub fn memory_of(fx: &Fx, n: usize) -> Rc<dyn IMemoryManager> {
    fx.seen.built.borrow()[n].memory_manager.clone().unwrap()
}

/// Whether that memory still takes an entry.
pub async fn takes_entries(memory: &Rc<dyn IMemoryManager>) -> bool {
    let note = JsString::from("a probe of the memory");
    matches!(memory.store_conversation("", &note, None).await, Ok(Ok(_)))
}

struct NoCandidates;

impl ProviderManagerRef for NoCandidates {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(Vec::new())
    }
}

pub fn router(_: &Fx) -> ProviderRouter {
    ProviderRouter::new(
        Rc::new(NoCandidates),
        RoutingPreset::Balanced,
        ProviderRouterOptions::default(),
    )
}

pub fn checkpoints(fx: &Fx) -> TaskCheckpointStore {
    TaskCheckpointStore::new(
        sb_sqlite::Db::spawn().unwrap(),
        format!("{}/checkpoints.db", fx.base()),
    )
}

pub fn cost(model: &str) -> CostOptions {
    CostOptions {
        model: Some(model.to_owned()),
        tokens_in: None,
        tokens_out: None,
        trigger_name: None,
        reservation_id: None,
    }
}

/// The log, to the ring buffer only.
pub fn logged() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("sb-del2-log-{}", std::process::id()));
        sb_log::logger::create_logger_with_console(
            "info",
            &dir.join("del2.log").to_string_lossy(),
            Box::new(std::io::sink()),
        )
        .unwrap();
    });
}

pub struct NoMonitor;

impl MonitorSink for NoMonitor {
    fn request_start(
        &self,
        _: String,
        _: sb_js::JsString,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn join_episode(
        &self,
        _: String,
        _: sb_js::JsString,
        _: Option<String>,
    ) -> Result<(), AppError> {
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
    fn request_end(&self, _: String, _: Option<bool>, _: Option<String>) -> Result<(), AppError> {
        Ok(())
    }
    fn join_episode_end(
        &self,
        _: String,
        _: Option<bool>,
        _: Option<String>,
    ) -> Result<(), AppError> {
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
