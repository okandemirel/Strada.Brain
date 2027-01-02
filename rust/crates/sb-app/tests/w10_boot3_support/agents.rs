//! The agents stage as its cases boot it: the root orchestrator and the channel are fakes, the
//! rest is real, and a case observes what each factory was handed.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::MultiAgentDelegationStageResult;
use sb_app::core::bootstrap_stages::stage_agents::{
    DelegatingOrchestrator, MultiAgentDelegationParams,
};
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::{DelegationTypeConfig, ModelTier};
use sb_contracts::core::event_bus::{LearningEvent, typed_event_bus};
use sb_contracts::tasks::orchestrator_contract::IBackgroundExecutor;
use sb_contracts::tasks::types::Task;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::tasks::chat_work_store::ChatWorkStore;
use sb_records::tasks::task_storage::TaskStorage;
use sb_security::security::user_authorized_paths::AuthorizedStore;
use sb_sqlite::Db;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_web::daemon::daemon_cli::{DaemonContext, DaemonHeartbeat};

use super::providers::{Providers, deps, providers};
use super::stage::{config, logger};
use super::w10_boot3_support::{Channel_, TempDir, resolved, tool_registry};

/// The root orchestrator: its authorization store and the tools added to it.
#[derive(Default)]
pub struct Root {
    pub store: Rc<RefCell<AuthorizedStore>>,
    pub added: RefCell<Vec<Rc<dyn ITool>>>,
}

impl DelegatingOrchestrator for Root {
    fn authorization_store(&self) -> Rc<RefCell<AuthorizedStore>> {
        self.store.clone()
    }
    fn add_tool(&self, tool: Rc<dyn ITool>) -> Result<(), AppError> {
        self.added.borrow_mut().push(tool);
        Ok(())
    }
}

/// Keeps what the task manager enqueues; nothing runs.
#[derive(Default)]
pub struct Enqueued(pub RefCell<Vec<Task>>);

impl IBackgroundExecutor for Enqueued {
    fn enqueue(
        &self,
        task: Task,
        _: sb_rt::AbortSignal,
        _: sb_contracts::tasks::orchestrator_contract::ProgressSink,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(task);
        Ok(())
    }
    fn pause_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn resume_conversation(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn is_conversation_paused(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
}

struct Idle;

impl DaemonHeartbeat for Idle {
    fn is_running(&self) -> bool {
        false
    }
    fn start(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn stop(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn get_daemon_status(
        &self,
    ) -> Result<sb_daemon::daemon::heartbeat_loop::DaemonStatus, AppError> {
        Err(AppError::new("no daemon here"))
    }
    fn get_circuit_breaker(
        &self,
        _: &sb_js::JsString,
    ) -> Option<Rc<sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker>> {
        None
    }
    fn fire_now(
        &self,
        _: &sb_js::JsString,
    ) -> Result<sb_daemon::daemon::heartbeat_loop::TriggerFireOutcome, AppError> {
        Err(AppError::new("no daemon here"))
    }
    fn propose_deployment(
        &self,
        _: Option<&sb_daemon::daemon::triggers::deploy_trigger::DeployTrigger>,
        _: sb_daemon::daemon::deployment::deployment_types::ReadinessResult,
    ) -> Result<sb_daemon::daemon::propose_deployment::DeployProposalOutcome, AppError> {
        Err(AppError::new("no daemon here"))
    }
}

pub fn daemon_storage(root: &str) -> Rc<DaemonStorage> {
    let storage = Rc::new(DaemonStorage::new(
        Db::spawn().unwrap(),
        format!("{root}/daemon.db"),
    ));
    storage.initialize().unwrap();
    storage
}

pub fn daemon_context(storage: &Rc<DaemonStorage>, config: &Config) -> Rc<RefCell<DaemonContext>> {
    let budget = Rc::new(sb_app::core::budget_storage::BudgetDaemonStorage(
        storage.clone(),
    ));
    Rc::new(RefCell::new(DaemonContext {
        heartbeat_loop: Rc::new(Idle),
        registry: Rc::new(TriggerRegistry::new()),
        budget_tracker: Rc::new(BudgetTracker::new(budget, config.daemon.budget.clone())),
        approval_queue: Rc::new(ApprovalQueue::new(storage.clone(), 30.0, None)),
        storage: storage.clone(),
        config: Rc::new(config.daemon.clone()),
        digest_reporter: None,
        notification_router: None,
        memory_manager: None,
        learning_storage: None,
        chain_resilience_config: None,
        agent_manager: None,
        agent_budget_tracker: None,
        delegation_manager: None,
        delegation_log: None,
        tier_router: None,
        consolidation_engine: None,
        deployment_executor: None,
        readiness_checker: None,
        deploy_trigger: None,
    }))
}

/// What the case's `makeConfig` sets, over the project at `root`.
pub fn agents_config(root: &str) -> Config {
    let mut config = config(root, &[]);
    config.agent.enabled = false;
    config.agent.default_budget_usd = 5.0;
    config.agent.max_concurrent = 3.0;
    config.agent.idle_timeout_ms = 60_000.0;
    config.agent.max_memory_entries = 1000.0;
    config.delegation.enabled = false;
    config.delegation.max_depth = 2.0;
    config.delegation.max_concurrent_per_parent = 2.0;
    config.delegation.tiers = vec![
        (ModelTier::Local, "o:l3".to_owned()),
        (ModelTier::Cheap, "d:d-chat".to_owned()),
        (ModelTier::Standard, "g:g-pro".to_owned()),
        (ModelTier::Premium, "c:sonnet".to_owned()),
    ];
    config.delegation.types = Vec::new();
    config.deployment.enabled = false;
    config.memory.consolidation.enabled = false;
    config.memory.consolidation.threshold = 0.85;
    config.memory.consolidation.idle_minutes = 30.0;
    config.memory.decay.exempt_domains = Vec::new();
    config.memory.unified.dimensions = 384.0;
    config.security.read_only_mode = false;
    config.security.require_edit_confirmation = true;
    config.streaming_enabled = true;
    config.tasks.concurrency_limit = 2.0;
    config.tasks.message_burst_window_ms = 5000.0;
    config.tasks.message_burst_max_messages = 4.0;
    config
}

/// One code_review delegation type, as the cases with delegation on name it.
pub fn with_delegation(config: &mut Config) {
    config.agent.enabled = true;
    config.delegation.enabled = true;
    config.delegation.types = vec![DelegationTypeConfig {
        name: "code_review".to_owned(),
        tier: ModelTier::Cheap,
        timeout_ms: 60_000.0,
        max_iterations: 10.0,
        system_prompt: None,
    }];
}

pub struct Agents {
    pub root: String,
    pub dir: TempDir,
    pub orchestrator: Rc<Root>,
    pub task_manager: Rc<TaskManager>,
    pub enqueued: Rc<Enqueued>,
    pub daemon_context: Rc<RefCell<DaemonContext>>,
    pub providers: Providers,
    pub chat_work: ChatWork,
}

/// The stage's parameters over a fresh root; `configure` changes the configuration. Must run on
/// the product's executor.
pub fn params(configure: impl FnOnce(&mut Config, &str)) -> (Agents, MultiAgentDelegationParams) {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let mut config = agents_config(&root);
    configure(&mut config, &root);
    let config = Rc::new(config);
    let storage = daemon_storage(&root);
    let context = daemon_context(&storage, &config);
    let db = Db::spawn().unwrap();
    let tasks = Rc::new(TaskStorage::new(db.clone(), format!("{root}/tasks.db")));
    tasks.initialize().unwrap();
    let enqueued: Rc<Enqueued> = Rc::default();
    let task_manager = TaskManager::new(tasks, enqueued.clone(), None);
    let chat_work: ChatWork = {
        let connection = db.open(":memory:").unwrap();
        let store = Rc::new(ChatWorkStore::new(db.clone(), connection).unwrap());
        Rc::new(move || Ok(store.clone()))
    };
    let providers = providers(&root, &["kimi"]);
    let orchestrator: Rc<Root> = Rc::default();
    let params = MultiAgentDelegationParams {
        config,
        logger: logger(&root),
        framework_prompt_generator: None,
        daemon_storage: storage,
        daemon_context: context.clone(),
        task_manager: task_manager.clone(),
        orchestrator: orchestrator.clone(),
        task_runner: Rc::new(|_| Rc::new(NoRunner)),
        learning_event_bus: Rc::new(typed_event_bus::<LearningEvent>()),
        provider_manager: providers.manager.clone(),
        tool_registry: tool_registry(),
        channel: Rc::new(Channel_::named("invented")),
        rag_pipeline: None,
        goal_decomposer: None,
        identity_manager: None,
        cached_embedding_provider: None,
        soul_loader: sb_prompt::agents::soul::soul_loader::SoulLoader::new(
            &root,
            Default::default(),
        ),
        dm_policy: Rc::new(sb_security::security::dm_policy::DMPolicy::new()),
        user_profile_store: None,
        provider_router: None,
        dashboard: None,
        strada_deps: Default::default(),
        supervisor_brain: None,
        goal_storage: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        shared_orchestrator_deps: Default::default(),
        task_checkpoint_store: None,
        code_index: None,
        chat_work: chat_work.clone(),
        env: Default::default(),
        provider_health: providers.health.clone(),
        memory_db: Db::spawn().unwrap(),
        provider_db: Db::spawn().unwrap(),
        provider_deps: deps(),
        create_agent_orchestrator: Rc::new(|_| Err(AppError::new("no agent runs here"))),
        create_delegated_orchestrator: Rc::new(|_| Err(AppError::new("no delegate runs here"))),
    };
    let agents = Agents {
        root,
        dir,
        orchestrator,
        task_manager,
        enqueued,
        daemon_context: context,
        providers,
        chat_work,
    };
    (agents, params)
}

pub struct NoRunner;

impl sb_contracts::tasks::orchestrator_contract::IOrchestrator for NoRunner {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
}

/// Stops what a boot started.
pub async fn close(result: &MultiAgentDelegationStageResult, agents: Agents) {
    if let Some(manager) = &result.agent_manager {
        manager.clone().shutdown().await.unwrap();
    }
    agents.providers.manager.shutdown();
}
