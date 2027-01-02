//! `bootstrap-stages/stage-agents.ts`: multi-agent delegation, memory consolidation and
//! deployment.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::Orchestrator;
use sb_agent::agents::orchestrator::WorkerToolMetadata;
use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, billed_chat,
};
use sb_budget::budget::budget_types::BudgetSource;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, UserContent, UserMessage,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::{DelegationTypeConfig, ModelTier};
use sb_contracts::memory::unified::unified_memory_interface::EmbeddingFn;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_daemon::daemon::deployment::deployment_executor::{
    DeploymentExecutor, DeploymentExecutorOptions,
};
use sb_daemon::daemon::deployment::logger::DeployLogger;
use sb_daemon::daemon::deployment::logger::Logged;
use sb_daemon::daemon::deployment::readiness_checker::ReadinessChecker;
use sb_daemon::daemon::heartbeat_loop::{
    ConsolidationCycle, ConsolidationEngine, DeployTrigger as LoopDeployTrigger, HeartbeatLoop,
};
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_approval_bridge::register_deploy_approval_bridge;
use sb_daemon::daemon::triggers::deploy_trigger::{
    DeployTrigger, DeploymentRunner, ReadinessSource,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::Meta;
use sb_log::logger::{Level, Logger};
use sb_log::runtime_paths::Env;
use sb_memory::memory::unified::agentdb_memory::ConsolidationInternals;
use sb_memory::memory::unified::consolidation_engine::{
    ConsolidationEmitter, ConsolidationEngineOptions, ConsolidationError, ConsolidationLogger,
    MemoryConsolidationEngine, SummarizeFn, SummarizeResult,
};
use sb_memory::memory::unified::consolidation_types::{ConsolidationConfig, ConsolidationResult};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::{
    AgentManager, AgentManagerOptions, AgentOrchestrator, AgentOrchestratorFactory, MemoryConfig,
    SharedOrchestratorDeps, ToolRegistryLike,
};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, FrameworkGetter, LeaseSource, OrchestratorFactory,
};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, Delegator, create_delegation_tools, is_root_delegation_parent_id,
    root_delegation_parent_id,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::create_swarm_tool;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_orchestrate::agents::providers::selection::delegation_model_choice::tier_pinned;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Bus, start, yield_now};
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::{Db, Handle};
use sb_tasks::tasks::task_manager::{SubmitOptions, TaskManager};
use sb_turn::agents::orchestrator_write_gate::{ChatWork, note_waiting_person};
use sb_turn::agents::providers::selection::chosen_provider::chosen_tier_provider;
use sb_values::common::cost_model::{CacheableTokenUsage, estimate_cost_with_cache};
use sb_web::daemon::daemon_cli::{DaemonConsolidation, DaemonContext};
use sb_web::dashboard::server_types::{DashboardDelegationLog, DashboardDelegationManager};

use crate::core::bootstrap_memory::{BootEmbedder, BootMemory, agent_db_embedding_config};
use crate::core::bootstrap_providers::ordered;
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    DeploymentReadinessCheckerContract, DeploymentStageDeps, DeploymentStageResult,
    MemoryConsolidationStageDeps, MemoryConsolidationStageResult, MultiAgentDelegationStageDeps,
    MultiAgentDelegationStageResult, SharedIdentity, StageConsolidation,
};
use crate::core::bootstrap_stages::stage_runtime::task_runtime::CommandChannel;
use crate::core::provider_config::collect_provider_credentials;
use sb_retrieval::rag::embeddings::embedding_resolver::collect_api_keys;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

/// The tool registry as the agent and delegation managers read it.
pub struct RegistryView {
    registry: Rc<sb_toolset::core::tool_registry::ToolRegistry>,
    metadata: Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>,
}

impl RegistryView {
    pub fn new(registry: Rc<sb_toolset::core::tool_registry::ToolRegistry>) -> Self {
        let metadata = Rc::new(RefCell::new(LinkedHashMap::new()));
        let live = Rc::clone(&metadata);
        registry.on_metadata(Rc::new(move |entries| {
            let mut map = live.borrow_mut();
            map.clear();
            for (name, tool) in entries {
                map.insert(
                    name.clone(),
                    WorkerToolMetadata {
                        read_only: Some(tool.read_only),
                        control_plane_only: tool.control_plane_only,
                        requires_bridge: tool.requires_bridge,
                        available: tool.available,
                        availability_reason: tool.availability_reason.clone(),
                    },
                );
            }
        }));
        Self { registry, metadata }
    }
}

impl ToolRegistryLike for RegistryView {
    fn get_all_tools(&self) -> Vec<Rc<dyn ITool>> {
        self.registry.get_all_tools()
    }

    fn get_metadata_map(&self) -> Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>> {
        Rc::clone(&self.metadata)
    }
}

/// The delegation log as the dashboard reads it.
struct LogView(Rc<DelegationLog>);

impl DashboardDelegationLog for LogView {
    fn get_history(&self, limit: Option<f64>) -> Result<Vec<Value>, AppError> {
        let entries = self.0.get_history(limit)?;
        Ok(entries
            .into_iter()
            .map(|entry| {
                let mut out = Object::new();
                out.insert("id", entry.id);
                out.insert("parentAgentId", entry.parent_agent_id.as_str());
                out.insert("subAgentId", entry.sub_agent_id.as_str());
                out.insert("type", entry.r#type.as_str());
                out.insert("model", entry.model.as_str());
                out.insert("tier", entry.tier.as_str());
                out.insert("depth", entry.depth);
                if let Some(duration) = entry.duration_ms {
                    out.insert("durationMs", duration);
                }
                if let Some(cost) = entry.cost_usd {
                    out.insert("costUsd", cost);
                }
                out.insert("status", entry.status.as_str());
                if let Some(summary) = entry.result_summary {
                    out.insert("resultSummary", Value::String(summary));
                }
                if let Some(from) = entry.escalated_from {
                    out.insert("escalatedFrom", from.as_str());
                }
                out.insert("startedAt", entry.started_at);
                if let Some(completed) = entry.completed_at {
                    out.insert("completedAt", completed);
                }
                Value::Object(out)
            })
            .collect())
    }

    fn get_stats(&self) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .get_stats()?
            .into_iter()
            .map(|stats| {
                let mut out = Object::new();
                out.insert("type", stats.r#type.as_str());
                out.insert("count", stats.count);
                out.insert("avgDurationMs", stats.avg_duration_ms);
                out.insert("avgCostUsd", stats.avg_cost_usd);
                out.insert("successRate", stats.success_rate);
                out.insert("tierBreakdown", Value::Object(stats.tier_breakdown));
                Value::Object(out)
            })
            .collect())
    }
}

/// The delegation manager as the dashboard reads it.
struct ManagerView(Rc<DelegationManager>);

impl DashboardDelegationManager for ManagerView {
    fn get_active_delegations(
        &self,
        parent_agent_id: Option<&str>,
    ) -> Result<Vec<Value>, AppError> {
        Ok(self
            .0
            .get_active_delegations(parent_agent_id)
            .into_iter()
            .map(|(sub_agent_id, kind, started_at)| {
                let mut out = Object::new();
                out.insert("subAgentId", sub_agent_id.as_str());
                out.insert("type", kind.as_str());
                out.insert("startedAt", started_at);
                Value::Object(out)
            })
            .collect())
    }
}

/// The orchestrator an agent's tasks run on.
pub type TaskRunner = Rc<dyn Fn(Rc<dyn AgentOrchestrator>) -> Rc<dyn IOrchestrator>>;
type ToolsOf = Rc<dyn Fn(&DelegationParent, f64) -> Vec<Rc<dyn ITool>>>;
pub type OnDegraded = Rc<dyn Fn(&str)>;

/// The root orchestrator as the delegation stage wires it.
pub trait DelegatingOrchestrator {
    fn authorization_store(
        &self,
    ) -> Rc<RefCell<sb_security::security::user_authorized_paths::AuthorizedStore>>;
    fn add_tool(&self, tool: Rc<dyn ITool>) -> Result<(), AppError>;
}

pub struct MultiAgentDelegationParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    /// A getter: the framework knowledge is built in a deferred step.
    pub framework_prompt_generator: Option<FrameworkGetter>,
    pub daemon_storage: Rc<DaemonStorage>,
    pub daemon_context: Rc<RefCell<DaemonContext>>,
    pub task_manager: Rc<TaskManager>,
    pub orchestrator: Rc<dyn DelegatingOrchestrator>,
    /// The orchestrator an agent runs on, as a background task takes it.
    pub task_runner: TaskRunner,
    pub learning_event_bus: Rc<dyn sb_rt::Emit<sb_contracts::core::event_bus::LearningEvent>>,
    pub provider_manager: Rc<ProviderManager>,
    pub tool_registry: Rc<sb_toolset::core::tool_registry::ToolRegistry>,
    pub channel: Rc<dyn HubMember>,
    pub rag_pipeline: Option<Rc<dyn sb_contracts::rag::traits::IRAGPipeline>>,
    pub goal_decomposer: Option<Rc<sb_goals::goals::goal_decomposer::GoalDecomposer>>,
    pub identity_manager: Option<SharedIdentity>,
    pub cached_embedding_provider: Option<Rc<dyn BootEmbedder>>,
    pub soul_loader: Rc<sb_prompt::agents::soul::soul_loader::SoulLoader>,
    pub dm_policy: Rc<DMPolicy>,
    pub user_profile_store:
        Option<Rc<sb_memory::memory::unified::user_profile_store::UserProfileStore>>,
    pub provider_router:
        Option<Rc<sb_kernel::agent_core::routing::provider_router::ProviderRouter>>,
    pub dashboard: Option<Rc<sb_web::dashboard::server::DashboardServer>>,
    pub strada_deps: sb_config::config::strada_deps::StradaDepsStatus,
    pub supervisor_brain: Option<Rc<dyn sb_contracts::traits::NodeSupervisor>>,
    pub goal_storage: Option<Rc<sb_goals::goals::goal_storage::GoalStorage>>,
    pub vault_registry: Option<sb_agent::agents::orchestrator::VaultRegistry>,
    pub vault_write_hook_budget_ms: Option<f64>,
    pub shared_orchestrator_deps: SharedOrchestratorDeps,
    pub task_checkpoint_store: Option<Rc<sb_records::checkpoint_store::TaskCheckpointStore>>,
    pub code_index: Option<sb_workspace::agents::multi::lease_code_index::CodeIndex>,
    pub chat_work: ChatWork,

    // What the original takes from the process.
    pub env: Env,
    pub provider_health: ProviderHealthRegistry,
    pub memory_db: Db,
    pub provider_db: Db,
    pub provider_deps: ProviderDeps,
    pub create_agent_orchestrator: AgentOrchestratorFactory,
    pub create_delegated_orchestrator: OrchestratorFactory,
}

pub async fn initialize_multi_agent_delegation_stage(
    params: MultiAgentDelegationParams,
    deps: &MultiAgentDelegationStageDeps,
) -> Result<MultiAgentDelegationStageResult, AppError> {
    let config = params.config.clone();
    let logger = params.logger;
    if !config.agent.enabled {
        return Ok(MultiAgentDelegationStageResult::default());
    }
    yield_now().await;
    yield_now().await;
    yield_now().await;

    let storage = params.daemon_storage.clone();
    let database = |storage: &DaemonStorage| -> Result<(Db, Handle), AppError> {
        let handle = storage
            .get_database()
            .map_err(|error| AppError::new(error.to_string()))?;
        Ok((storage.db().clone(), handle))
    };
    let (db, handle) = database(&storage)?;
    let agent_registry = match &deps.create_agent_registry {
        Some(create) => create(db, handle),
        None => Rc::new(AgentRegistry::new(db, handle)),
    };
    agent_registry.initialize()?;

    let agent_budget_tracker = match &deps.create_agent_budget_tracker {
        Some(create) => create(storage.clone()),
        None => Rc::new(AgentBudgetTracker::new(storage.clone())),
    };
    agent_budget_tracker.initialize()?;

    // One authorization store for every orchestrator in the process.
    let authorized_paths_store = params.orchestrator.authorization_store();
    let channel: Rc<dyn sb_agent::agents::orchestrator::OrchestratorChannel> =
        Rc::new(CommandChannel(params.channel.clone()));
    let embedding = params.cached_embedding_provider.clone().map(|embedder| {
        agent_db_embedding_config(
            Some(embedder),
            config.memory.unified.dimensions,
            Some(logger),
        )
    });
    let registry_view: Rc<dyn ToolRegistryLike> =
        Rc::new(RegistryView::new(params.tool_registry.clone()));
    let identity = params.identity_manager.clone();
    let agent_manager_options = AgentManagerOptions {
        authorized_paths_store: Some(authorized_paths_store.clone()),
        framework_prompt_generator: params.framework_prompt_generator.clone(),
        config: config.agent.clone(),
        registry: agent_registry.clone(),
        budget_tracker: agent_budget_tracker.clone(),
        event_bus: params.learning_event_bus.clone(),
        provider_manager: params.provider_manager.clone(),
        tool_registry: registry_view.clone(),
        channel,
        project_path: config.unity_project_path.clone(),
        read_only: config.security.read_only_mode,
        require_confirmation: config.security.require_edit_confirmation,
        rag_pipeline: params.rag_pipeline.clone(),
        default_language: Some(config.language.as_str().to_owned()),
        stream_initial_timeout_ms: Some(config.llm_stream_initial_timeout_ms),
        stream_stall_timeout_ms: Some(config.llm_stream_stall_timeout_ms),
        streaming_enabled: Some(config.streaming_enabled),
        strada_deps: params.strada_deps.clone(),
        strada_config: Some(config.strada.clone()),
        goal_decomposer: params.goal_decomposer.clone(),
        get_identity_state: identity
            .map(|identity| Rc::new(move || identity.borrow().get_state()) as Rc<dyn Fn() -> _>),
        re_retrieval_config: Some(config.re_retrieval.clone()),
        embedding_provider: params
            .cached_embedding_provider
            .clone()
            .map(|e| e as Rc<dyn sb_contracts::rag::traits::IEmbeddingProvider>),
        memory_config: MemoryConfig {
            dimensions: config.memory.unified.dimensions,
            db_base_path: config.memory.db_path.clone(),
            // The root memory's embedder, for the agent memories.
            embedding,
        },
        soul_loader: Some(params.soul_loader.clone()),
        dm_policy: Some(params.dm_policy.clone()),
        user_profile_store: params.user_profile_store.clone(),
        message_burst_window_ms: Some(config.tasks.message_burst_window_ms),
        max_burst_messages: Some(config.tasks.message_burst_max_messages),
        supervisor_brain: params.supervisor_brain.clone(),
        goal_storage: params.goal_storage.clone(),
        vault_registry: params.vault_registry.clone(),
        vault_write_hook_budget_ms: params.vault_write_hook_budget_ms,
        provider_router: params.provider_router.clone(),
        shared_orchestrator_deps: params.shared_orchestrator_deps.clone(),
        task_checkpoint_store: params.task_checkpoint_store.clone(),
        env: params.env.clone(),
        provider_health: params.provider_health.clone(),
        memory_db: params.memory_db.clone(),
        create_orchestrator: params.create_agent_orchestrator.clone(),
    };
    let agent_manager = match &deps.create_agent_manager {
        Some(create) => create(agent_manager_options),
        None => AgentManager::new(agent_manager_options),
    };
    {
        let tasks = params.task_manager.clone();
        let runner = params.task_runner.clone();
        let chat_work = params.chat_work.clone();
        agent_manager.set_background_task_submitter(Rc::new(move |msg, agent, live| {
            // All of it happens at the call: the submitter awaits nothing.
            let submitted = (|| {
                let options = SubmitOptions {
                    attachments: msg.attachments.clone(),
                    conversation_id: msg.conversation_id.clone(),
                    user_id: Some(msg.user_id.clone()),
                    orchestrator: Some(runner(live)),
                    // The allowance this work spends.
                    agent_id: Some(agent.id.clone()),
                    ..SubmitOptions::default()
                };
                let task = tasks
                    .submit(&msg.chat_id, msg.channel_type.as_str(), &msg.text, options)
                    .map_err(sb_tasks::Error::into_app)?;
                note_waiting_person(
                    &chat_work,
                    &task.id,
                    task.origin.map(|origin| origin.as_str()),
                    task.campaign_id.as_deref(),
                    Some(&msg.user_id),
                )
            })();
            Box::pin(std::future::ready(submitted))
        }));
    }
    agent_manager.set_task_manager(Rc::new(
        sb_orchestrate::agents::multi::agent_manager::TaskControlView(params.task_manager.clone()),
    ));
    {
        let mut context = params.daemon_context.borrow_mut();
        context.agent_manager = Some(agent_manager.clone());
        context.agent_budget_tracker = Some(agent_budget_tracker.clone());
    }

    let _ = logger.info(
        "Multi-agent system initialized",
        meta([
            ("maxConcurrent", config.agent.max_concurrent.into()),
            ("defaultBudget", config.agent.default_budget_usd.into()),
            ("idleTimeoutMs", config.agent.idle_timeout_ms.into()),
        ]),
    );

    let mut delegation_manager = None;
    if config.delegation.enabled {
        for _ in 0..4 {
            yield_now().await;
        }
        let (db, handle) = database(&storage)?;
        let delegation_log = match &deps.create_delegation_log {
            Some(create) => create(db, handle)?,
            None => DelegationLog::new(db, handle)?,
        };
        let (db, handle) = database(&storage)?;
        let tiers = &config.delegation.tiers;
        let tier_router = match &deps.create_tier_router {
            Some(create) => create(tiers, db, handle)?,
            None => Rc::new(TierRouter::new(tiers, Some((db, handle)))?),
        };
        let delegation_types: Rc<Vec<DelegationTypeConfig>> = Rc::new(
            if config.delegation.types.is_empty() {
                deps.default_delegation_types.clone().unwrap_or_else(|| {
                    sb_contracts::agents::multi::delegation::delegation_types::DEFAULT_DELEGATION_TYPES
                        .clone()
                })
            } else {
                config.delegation.types.clone()
            },
        );
        let lease_manager = sb_workspace::core::bootstrap_stages::workspace_lease_setup::workspace_lease_manager_or_none(
            &config.unity_project_path,
            &|message: &str, fields| {
                let _ = logger.warn(message, Some(fields));
            },
            "Workspace isolation disabled for delegation manager",
            params.code_index.clone(),
        );
        let cap_registry = agent_registry.clone();
        let cap_manager = agent_manager.clone();
        let mut delegation_config = config.delegation.clone();
        delegation_config.enabled = true;
        delegation_config.types = (*delegation_types).clone();
        // The Ollama base URL lives beside the other base URLs, not among them.
        let mut base_urls = config.provider_base_urls.clone().unwrap_or_default();
        if let Some(url) = config.ollama_base_url.clone().filter(|u| !u.is_empty()) {
            match base_urls.iter_mut().find(|(name, _)| name == "ollama") {
                Some(entry) => entry.1 = url,
                None => base_urls.push(("ollama".to_owned(), url)),
            }
        }
        let options = DelegationManagerOptions {
            authorized_paths_store: Some(authorized_paths_store),
            framework_prompt_generator: params.framework_prompt_generator.clone(),
            config: delegation_config,
            tier_router: tier_router.clone(),
            delegation_log: delegation_log.clone(),
            event_bus: params.learning_event_bus.clone(),
            budget_tracker: agent_budget_tracker.clone(),
            project_path: config.unity_project_path.clone(),
            read_only: config.security.read_only_mode,
            default_language: Some(config.language.as_str().to_owned()),
            stream_initial_timeout_ms: Some(config.llm_stream_initial_timeout_ms),
            stream_stall_timeout_ms: Some(config.llm_stream_stall_timeout_ms),
            streaming_enabled: Some(config.streaming_enabled),
            strada_deps: params.strada_deps.clone(),
            strada_config: Some(config.strada.clone()),
            parent_tools: registry_view.get_all_tools(),
            tool_metadata_by_name: registry_view.get_metadata_map(),
            shared_orchestrator_deps: params.shared_orchestrator_deps.clone(),
            api_keys: collect_api_keys(&config)
                .into_iter()
                .filter_map(|(name, key)| key.map(|key| (name.to_owned(), key)))
                .collect(),
            provider_credentials: Some(ordered(&collect_provider_credentials(&config))),
            provider_base_urls: Some(base_urls),
            provider_models: config.provider_models.clone(),
            provider_response_timeout_ms: Some(config.llm_provider_first_response_timeout_ms),
            preferences_db_path: Some(config.memory.db_path.clone()),
            verified_local_providers: if params.provider_manager.is_available("ollama") {
                vec!["ollama".to_owned()]
            } else {
                Vec::new()
            },
            // The operator's chain governs sub-agents too.
            provider_chain: config
                .provider_chain
                .as_deref()
                .filter(|chain| !chain.is_empty())
                .map(|chain| {
                    chain
                        .split(',')
                        .map(sb_js::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            chain_is_exhaustive: config.provider_chain_strict,
            workspace_lease_manager: lease_manager
                .map(|manager| Rc::new(manager) as Rc<dyn LeaseSource>),
            provider_router: params.provider_router.clone(),
            vault_registry: params.vault_registry.clone(),
            vault_write_hook_budget_ms: params.vault_write_hook_budget_ms,
            rag_pipeline: params.rag_pipeline.clone(),
            model_intelligence: None,
            // The live cap of the parent, so a runtime change counts; the root's per-chat
            // parents run under the default agent cap.
            get_agent_budget_cap: Some(Rc::new(move |agent_id: &str| {
                match cap_registry.get_by_id(agent_id)? {
                    Some(agent) => Ok(Some(agent.budget_cap_usd)),
                    None => is_root_delegation_parent_id(agent_id)
                        .then(|| cap_manager.get_default_agent_cap_usd())
                        .transpose(),
                }
            })),
            env: params.env.clone(),
            provider_deps: params.provider_deps.clone(),
            provider_db: params.provider_db.clone(),
            provider_health: params.provider_health.clone(),
            create_orchestrator: params.create_delegated_orchestrator.clone(),
        };
        let manager = match &deps.create_delegation_manager {
            Some(create) => create(options),
            None => DelegationManager::new(options),
        };
        delegation_manager = Some(manager.clone());

        yield_now().await;
        let max_depth = config.delegation.max_depth;
        let max_concurrent = config.delegation.max_concurrent_per_parent;
        let delegator: Rc<dyn Delegator> = manager.clone();
        let tools_of: ToolsOf = {
            let types = delegation_types.clone();
            let delegator = delegator.clone();
            let create = deps.create_delegation_tools.clone();
            Rc::new(move |parent, depth| match &create {
                Some(create) => create(&types, &delegator, parent, depth, max_depth),
                None => create_delegation_tools(&types, &delegator, parent, depth, max_depth)
                    .into_iter()
                    .map(|tool| tool as Rc<dyn ITool>)
                    .collect(),
            })
        };
        {
            let types = delegation_types.clone();
            let delegator = delegator.clone();
            let tools_of = tools_of.clone();
            agent_manager.set_delegation_factory(Rc::new(
                move |parent_agent_id: &str, depth: f64| {
                    let parent = DelegationParent::Id(parent_agent_id.to_owned());
                    let mut tools = tools_of(&parent, depth);
                    // Fan-out: one call runs a list of independent subtasks.
                    tools.extend(
                        create_swarm_tool(
                            &types,
                            &delegator,
                            &parent,
                            depth,
                            max_depth,
                            Some(max_concurrent),
                        )
                        .into_iter()
                        .map(|tool| tool as Rc<dyn ITool>),
                    );
                    Ok(tools)
                },
            ));
        }

        // The root orchestrator's delegations are booked per chat.
        let root = DelegationParent::PerCall(Rc::new(root_delegation_parent_id));
        for tool in tools_of(&root, 0.0) {
            params.orchestrator.add_tool(tool)?;
        }
        for tool in create_swarm_tool(
            &delegation_types,
            &delegator,
            &root,
            0.0,
            max_depth,
            Some(max_concurrent),
        ) {
            params.orchestrator.add_tool(tool)?;
        }

        if let Some(router) = &params.provider_router {
            router.set_tier_router(tier_router.clone());
        }

        {
            let mut context = params.daemon_context.borrow_mut();
            context.delegation_manager = Some(manager.clone());
            context.delegation_log = Some(delegation_log.clone());
            context.tier_router = Some(tier_router);
        }
        if let Some(dashboard) = &params.dashboard {
            dashboard.register_delegation_services(
                Rc::new(LogView(delegation_log)),
                Rc::new(ManagerView(manager)),
            );
        }

        let _ = logger.info(
            "Task delegation enabled",
            meta([
                ("types", (delegation_types.len() as f64).into()),
                ("maxDepth", max_depth.into()),
            ]),
        );
    }

    Ok(MultiAgentDelegationStageResult {
        agent_manager: Some(agent_manager),
        agent_budget_tracker: Some(agent_budget_tracker),
        delegation_manager,
    })
}

impl DelegatingOrchestrator for Orchestrator {
    fn authorization_store(
        &self,
    ) -> Rc<RefCell<sb_security::security::user_authorized_paths::AuthorizedStore>> {
        Orchestrator::authorization_store(self)
    }

    fn add_tool(&self, tool: Rc<dyn ITool>) -> Result<(), AppError> {
        Orchestrator::add_tool(self, tool, None).map_err(|error| error.into_app_error())
    }
}

// ─── Memory consolidation ────────────────────────────────────────────────────

/// A memory manager as the consolidation stage asks it.
pub trait ConsolidationMemory {
    /// `None` for a memory that is not an `AgentDBAdapter`.
    fn consolidation_internals(&self) -> Option<ConsolidationInternals>;
}

impl ConsolidationMemory for BootMemory {
    fn consolidation_internals(&self) -> Option<ConsolidationInternals> {
        self.agentdb
            .as_ref()
            .map(|db| db.get_agentdb_memory().get_consolidation_internals())
    }
}

/// Where the heartbeat loop takes the engine.
pub trait ConsolidationLoop {
    fn set_consolidation_engine(&self, engine: Rc<dyn ConsolidationEngine>, idle_minutes: f64);
}

impl ConsolidationLoop for HeartbeatLoop {
    fn set_consolidation_engine(&self, engine: Rc<dyn ConsolidationEngine>, idle_minutes: f64) {
        HeartbeatLoop::set_consolidation_engine(self, engine, idle_minutes);
    }
}

pub struct MemoryConsolidationParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub memory_manager: Option<Rc<dyn ConsolidationMemory>>,
    /// The database thread of the memory.
    pub db: Db,
    pub cached_embedding_provider: Option<Rc<dyn BootEmbedder>>,
    pub provider_manager: Rc<ProviderManager>,
    pub learning_event_bus:
        Option<Rc<dyn sb_rt::Emit<sb_contracts::core::event_bus::LearningEvent>>>,
    pub heartbeat_loop: Rc<dyn ConsolidationLoop>,
    pub daemon_context: Rc<RefCell<DaemonContext>>,
    /// Resolves `memory.consolidation.modelTier` to a "provider:model" spec.
    pub tier_router: Option<Rc<TierRouter>>,
    /// Receives a startup notice the operator must act on.
    pub on_degraded: Option<OnDegraded>,
    pub env: Env,
}

/// The engine as the daemon context and the heartbeat loop take it.
pub struct Engine(pub Rc<MemoryConsolidationEngine>);

fn thrown(error: ConsolidationError) -> AppError {
    AppError::new(error.to_string())
}

fn cycle_object(result: &ConsolidationResult) -> Value {
    let mut out = Object::new();
    out.insert("status", result.status.as_str());
    out.insert("processed", result.processed);
    out.insert("remaining", result.remaining);
    out.insert("clustersFound", result.clusters_found);
    out.insert("costUsd", result.cost_usd);
    Value::Object(out)
}

impl DaemonConsolidation for Engine {
    fn get_stats(&self) -> Result<Value, AppError> {
        let stats = self.0.get_stats().map_err(thrown)?;
        let mut tiers = Object::new();
        for (tier, counts) in &stats.per_tier {
            let mut entry = Object::new();
            entry.insert("clustered", counts.clustered);
            entry.insert("pending", counts.pending);
            entry.insert("total", counts.total);
            tiers.insert(tier.as_str(), Value::Object(entry));
        }
        let mut out = Object::new();
        out.insert("perTier", Value::Object(tiers));
        out.insert("lifetimeSavings", stats.lifetime_savings);
        out.insert("totalRuns", stats.total_runs);
        out.insert("totalCostUsd", stats.total_cost_usd);
        Ok(Value::Object(out))
    }

    fn preview(&self) -> LocalFuture<'static, Result<Object, AppError>> {
        let engine = self.0.clone();
        Box::pin(async move {
            let preview = engine.preview().await.map_err(thrown)?;
            let clusters = preview
                .clusters
                .iter()
                .map(|cluster| {
                    let mut entry = Object::new();
                    entry.insert("seedId", cluster.seed_id.as_str());
                    entry.insert(
                        "memberIds",
                        Value::Array(
                            cluster
                                .member_ids
                                .iter()
                                .map(|id| id.as_str().into())
                                .collect(),
                        ),
                    );
                    entry.insert("avgSimilarity", cluster.avg_similarity);
                    entry.insert("tier", cluster.tier.as_str());
                    Value::Object(entry)
                })
                .collect();
            let mut out = Object::new();
            out.insert("clusters", Value::Array(clusters));
            out.insert(
                "estimatedCostPerCluster",
                preview.estimated_cost_per_cluster,
            );
            out.insert("totalEstimatedCost", preview.total_estimated_cost);
            Ok(out)
        })
    }

    fn run_cycle(&self) -> LocalFuture<'static, Result<Value, AppError>> {
        let signal = sb_rt::AbortController::new().signal().clone();
        let cycle = start(self.0.clone().run_cycle(signal));
        Box::pin(async move { Ok(cycle_object(&cycle.await.map_err(thrown)?)) })
    }

    fn undo(&self, log_id: sb_js::JsString) -> LocalFuture<'static, Result<(), AppError>> {
        let engine = self.0.clone();
        // The id is SQLite text, where half of a character is bound as U+FFFD.
        let log_id = log_id.to_string_lossy();
        Box::pin(async move { engine.undo(log_id).await.map_err(thrown) })
    }
}

struct LoopCycles(Rc<MemoryConsolidationEngine>);

impl ConsolidationEngine for LoopCycles {
    fn run_cycle(
        &self,
        signal: sb_rt::AbortSignal,
    ) -> LocalFuture<'static, Result<ConsolidationCycle, AppError>> {
        let cycle = start(self.0.clone().run_cycle(signal));
        Box::pin(async move {
            let result = cycle.await.map_err(thrown)?;
            Ok(ConsolidationCycle {
                status: result.status.as_str().to_owned(),
                processed: result.processed,
                remaining: result.remaining,
                clusters_found: result.clusters_found,
                cost_usd: result.cost_usd,
            })
        })
    }
}

impl StageConsolidation for Engine {
    fn find_histogram_merges(&self) -> Result<Vec<String>, AppError> {
        Ok(self
            .0
            .find_histogram_merges()
            .map_err(thrown)?
            .into_iter()
            .map(|merge| merge.log_id)
            .collect())
    }

    fn cycles(self: Rc<Self>) -> Rc<dyn ConsolidationEngine> {
        Rc::new(LoopCycles(self.0.clone()))
    }
}

/// The engine's events on the learning bus.
struct Emitter(Option<Rc<dyn sb_rt::Emit<sb_contracts::core::event_bus::LearningEvent>>>);

impl ConsolidationEmitter for Emitter {
    fn emit(&self, event: &str, payload: Object) {
        use sb_contracts::core::event_bus::{
            ConsolidationCompletedEvent, ConsolidationInterruptedEvent, ConsolidationStartedEvent,
            LearningEvent,
        };
        let Some(bus) = &self.0 else {
            return;
        };
        let number = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_number)
                .unwrap_or(f64::NAN)
        };
        let agent_id = payload
            .get("agentId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string_lossy());
        let timestamp = number("timestamp");
        let event = match event {
            "consolidation:started" => {
                LearningEvent::ConsolidationStarted(ConsolidationStartedEvent {
                    timestamp,
                    agent_id,
                })
            }
            "consolidation:completed" => {
                LearningEvent::ConsolidationCompleted(ConsolidationCompletedEvent {
                    processed: number("processed"),
                    clusters_found: number("clustersFound"),
                    cost_usd: number("costUsd"),
                    timestamp,
                    agent_id,
                })
            }
            "consolidation:interrupted" => {
                LearningEvent::ConsolidationInterrupted(ConsolidationInterruptedEvent {
                    processed: number("processed"),
                    remaining: number("remaining"),
                    timestamp,
                    agent_id,
                })
            }
            _ => return,
        };
        bus.emit(&event);
    }
}

struct EngineLogger(&'static Logger);

impl ConsolidationLogger for EngineLogger {
    fn log(&self, level: Level, message: &str, fields: Object) {
        let keys: Vec<(String, Value)> = fields
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect();
        let fields: Meta = keys.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let fields = Some(fields);
        let _ = match level {
            Level::Error => self.0.error(message, fields),
            Level::Warn => self.0.warn(message, fields),
            Level::Info => self.0.info(message, fields),
            _ => self.0.debug(message, fields),
        };
    }
}

pub async fn initialize_memory_consolidation_stage(
    params: MemoryConsolidationParams,
    deps: &MemoryConsolidationStageDeps,
) -> MemoryConsolidationStageResult {
    let config = params.config.clone();
    let logger = params.logger;
    let settings = &config.memory.consolidation;
    let Some(memory) = params.memory_manager.clone().filter(|_| settings.enabled) else {
        return MemoryConsolidationStageResult::default();
    };
    match consolidation(&params, deps, memory).await {
        Ok(consolidation_engine) => MemoryConsolidationStageResult {
            consolidation_engine,
        },
        Err(error) => {
            let _ = logger.warn(
                "Memory consolidation initialization failed",
                meta([("error", error.message.as_str().into())]),
            );
            MemoryConsolidationStageResult::default()
        }
    }
}

async fn consolidation(
    params: &MemoryConsolidationParams,
    deps: &MemoryConsolidationStageDeps,
    memory: Rc<dyn ConsolidationMemory>,
) -> Result<Option<Rc<dyn DaemonConsolidation>>, AppError> {
    let config = params.config.clone();
    let logger = params.logger;
    let settings = &config.memory.consolidation;
    // `await isAgentDbAdapter(...)`, which imports the adapter first.
    yield_now().await;
    yield_now().await;
    let Some(internals) = memory.consolidation_internals() else {
        let _ = logger.debug(
            "Memory consolidation skipped: memory manager is not AgentDBAdapter",
            None,
        );
        return Ok(None);
    };
    let (Some(sqlite_db), Some(hnsw_store)) = (internals.sqlite_db, internals.hnsw_store.clone())
    else {
        let _ = logger.warn(
            "Memory consolidation skipped: SQLite DB or HNSW store not available",
            None,
        );
        return Ok(None);
    };

    // Without a provider nothing is merged; the engine is still wired so undo works.
    let embedder = params.cached_embedding_provider.clone();
    if embedder.is_none() {
        let _ = logger.warn(
            "Memory consolidation will not merge anything: no embedding provider, and hash-fallback vectors do not measure meaning",
            None,
        );
    }
    let generate_embedding: EmbeddingFn = Rc::new(move |text: JsString| {
        let embedder = embedder.clone();
        Box::pin(async move {
            let Some(embedder) = embedder else {
                return Err(AppError::new(
                    "Memory consolidation needs an embedding provider to embed a summary",
                ));
            };
            let batch = embedder.embed(vec![text]).await?;
            Ok(batch.embeddings.into_iter().next().unwrap_or_default())
        })
    });

    // The model tier names a model: the live delegation router, else the operator's pins.
    let tier = ModelTier::parse(&settings.model_tier);
    let providers = params.provider_manager.clone();
    let router = params.tier_router.clone();
    let env = params.env.clone();
    let delegation = config.delegation.clone();
    let summarize_with_llm: SummarizeFn = Rc::new(move |texts: Vec<JsString>| {
        let providers = providers.clone();
        let router = router.clone();
        let env = env.clone();
        let delegation = delegation.clone();
        Box::pin(async move {
            let spec = tier
                .and_then(|tier| {
                    router
                        .as_ref()
                        .and_then(|r| r.resolve_provider_spec(tier))
                        .or_else(|| {
                            delegation
                                .tiers
                                .iter()
                                .find(|(t, _)| *t == tier)
                                .map(|(_, spec)| spec.clone())
                        })
                })
                .unwrap_or_default();
            let spec = sb_js::trim(&spec).to_owned();
            let pinned = tier.is_some_and(|tier| tier_pinned(tier, router.as_deref(), None, &env));
            let provider =
                chosen_tier_provider(providers.as_ref(), &spec, pinned, WorkloadType::Analysis)?;
            let mut prompt: Vec<u16> = "Summarize the following related memory entries into a single concise entry that preserves key information:\n\n"
                .encode_utf16()
                .collect();
            for (index, text) in texts.iter().enumerate() {
                if index > 0 {
                    prompt.extend("\n\n".encode_utf16());
                }
                prompt.extend(format!("[{}] ", index + 1).encode_utf16());
                prompt.extend_from_slice(text.units());
            }
            let response = billed_chat(
                provider.clone(),
                ProviderCallBilling::Ownerless(OwnerlessBilling {
                    purpose: "memory-consolidation".to_owned(),
                    ownerless: BudgetSource::Daemon,
                    campaign_id: None,
                    served: None,
                }),
                "You are a memory consolidation engine. Produce a concise summary preserving key facts."
                    .into(),
                vec![ConversationMessage::User(UserMessage {
                    content: UserContent::Text(JsString::from_units(prompt)),
                })],
                Vec::new(),
                None,
            )
            .await?;
            // The price is what the consolidation log records; the ledger is booked above.
            let served_provider = response
                .served_by
                .as_ref()
                .map_or_else(|| provider.name(), |by| by.provider.clone());
            let served_model = response.served_by.as_ref().and_then(|by| by.model.clone());
            let cost = response.usage.as_ref().map_or(0.0, |usage| {
                estimate_cost_with_cache(
                    &CacheableTokenUsage {
                        input_tokens: usage.input_tokens,
                        output_tokens: usage.output_tokens,
                        cache_creation_input_tokens: usage.cache_creation_input_tokens,
                        cache_read_input_tokens: usage.cache_read_input_tokens,
                        model: served_model.clone(),
                    },
                    &served_provider,
                )
            });
            Ok(SummarizeResult {
                summary: response.text,
                cost,
                model: served_model.unwrap_or(served_provider),
            })
        })
    });

    let options = ConsolidationEngineOptions {
        db: params.db.clone(),
        sqlite_db,
        entries: internals.entries.clone(),
        hnsw_store,
        // The memory's own write mutex and text index: the engine mirrors its changes.
        hnsw_write_mutex: Some(internals.hnsw_write_mutex.clone()),
        text_index: Some(internals.text_index.clone()),
        config: ConsolidationConfig {
            enabled: settings.enabled,
            idle_minutes: settings.idle_minutes,
            threshold: settings.threshold,
            batch_size: settings.batch_size,
            min_cluster_size: settings.min_cluster_size,
            max_depth: settings.max_depth,
            model_tier: settings.model_tier.clone(),
            min_age_ms: 3_600_000.0,
        },
        generate_embedding,
        summarize_with_llm,
        event_emitter: Rc::new(Emitter(params.learning_event_bus.clone())),
        logger: Rc::new(EngineLogger(logger)),
        exempt_domains: config.memory.decay.exempt_domains.clone(),
    };
    let engine: Rc<dyn StageConsolidation> = match &deps.create_memory_consolidation_engine {
        Some(create) => create(options)?,
        None => {
            yield_now().await;
            Rc::new(Engine(
                MemoryConsolidationEngine::new(options).map_err(thrown)?,
            ))
        }
    };
    // `await consolidationEngine`.
    yield_now().await;

    params
        .heartbeat_loop
        .set_consolidation_engine(engine.clone().cycles(), settings.idle_minutes);
    params.daemon_context.borrow_mut().consolidation_engine = Some(engine.clone());

    // Merges made before the provenance gate are offered for undo, not undone. A failed
    // lookup must not undo the wiring above.
    let log_ids = match engine.find_histogram_merges() {
        Ok(ids) => ids,
        Err(error) => {
            let _ = logger.warn(
                "Memory consolidation: could not check for merges made on histogram vectors",
                meta([("error", error.message.as_str().into())]),
            );
            Vec::new()
        }
    };
    if !log_ids.is_empty() {
        let count = log_ids.len();
        let _ = logger.warn(
            "Memory consolidation: earlier merges were made on character-histogram vectors, not meaning — the originals are kept, hidden from recall",
            meta([
                ("count", (count as f64).into()),
                (
                    "logIds",
                    Value::Array(log_ids.iter().map(|id| id.as_str().into()).collect()),
                ),
            ]),
        );
        let shown = log_ids[..count.min(5)].join(", ");
        let more = if count > 5 {
            format!(" and {} more (all in the log)", count - 5)
        } else {
            String::new()
        };
        if let Some(on_degraded) = &params.on_degraded {
            let were = if count == 1 { " was" } else { "s were" };
            on_degraded(&format!(
                "Memory consolidation: {count} earlier merge{were} made on character-histogram vectors, not meaning. The original memories are kept but hidden from recall. Restore them with `strada daemon memory:consolidation-undo <logId>`, newest first: {shown}{more}."
            ));
        }
    }

    let _ = logger.info(
        "Memory consolidation engine initialized",
        meta([
            ("idleMinutes", settings.idle_minutes.into()),
            ("threshold", settings.threshold.into()),
        ]),
    );
    Ok(Some(engine as Rc<dyn DaemonConsolidation>))
}

// ─── Deployment ──────────────────────────────────────────────────────────────

/// What the deploy stage wires into the heartbeat loop.
pub trait DeployLoop {
    fn set_deploy_trigger(&self, trigger: Rc<dyn LoopDeployTrigger>);
    fn on_task_settled(&self, task_id: &str) -> Result<(), AppError>;
}

impl DeployLoop for HeartbeatLoop {
    fn set_deploy_trigger(&self, trigger: Rc<dyn LoopDeployTrigger>) {
        HeartbeatLoop::set_deploy_trigger(self, trigger);
    }

    fn on_task_settled(&self, task_id: &str) -> Result<(), AppError> {
        HeartbeatLoop::on_task_settled(self, task_id)
    }
}

/// The winston logger as the deployment classes take it.
struct StageDeployLogger(&'static Logger);

impl DeployLogger for StageDeployLogger {
    fn debug(&self, message: &str, meta: Option<Meta>) -> Logged {
        DeployLogger::debug(self.0, message, meta)
    }

    fn info(&self, message: &str, meta: Option<Meta>) -> Logged {
        DeployLogger::info(self.0, message, meta)
    }

    fn warn(&self, message: &str, meta: Option<Meta>) -> Logged {
        DeployLogger::warn(self.0, message, meta)
    }

    fn error(&self, message: &str, meta: Option<Meta>) -> Logged {
        DeployLogger::error(self.0, message, meta)
    }

    fn warn_units(&self, message: JsString) -> Logged {
        DeployLogger::warn_units(self.0, message)
    }
}

impl DeploymentReadinessCheckerContract for ReadinessChecker {
    fn validate_script_path(&self, script_path: &str) -> Result<(), AppError> {
        ReadinessChecker::validate_script_path(self, script_path)
            .map(|_| ())
            .map_err(|error| AppError::new(error.to_string()))
    }

    fn source(self: Rc<Self>) -> Rc<dyn ReadinessSource> {
        self
    }
}

pub struct DeploymentParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub daemon_storage: Rc<DaemonStorage>,
    pub approval_queue: Rc<ApprovalQueue>,
    pub trigger_registry: Rc<TriggerRegistry>,
    pub heartbeat_loop: Rc<dyn DeployLoop>,
    pub daemon_event_bus: Bus<sb_contracts::daemon::daemon_events::DaemonEvent>,
    pub task_manager: Rc<TaskManager>,
    pub daemon_context: Rc<RefCell<DaemonContext>>,
    /// Spawns the deploy commands.
    pub host: Rc<dyn sb_proc::host::Host>,
    pub env: Env,
}

pub async fn initialize_deployment_stage(
    params: DeploymentParams,
    deps: &DeploymentStageDeps,
) -> DeploymentStageResult {
    if !params.config.deployment.enabled {
        return DeploymentStageResult::default();
    }
    let logger = params.logger;
    match deployment(params, deps).await {
        Ok(result) => result,
        Err(error) => {
            let _ = logger.warn(
                "Deployment initialization failed",
                meta([("error", error.message.as_str().into())]),
            );
            DeploymentStageResult::default()
        }
    }
}

async fn deployment(
    params: DeploymentParams,
    deps: &DeploymentStageDeps,
) -> Result<DeploymentStageResult, AppError> {
    for _ in 0..5 {
        yield_now().await;
    }
    let config = params.config.clone();
    let logger = params.logger;
    let deploy_logger: Rc<dyn DeployLogger> = Rc::new(StageDeployLogger(logger));
    let env = Rc::new(params.env.clone());
    let project_root = config.unity_project_path.as_str();
    let deployment_config = config.deployment.clone();

    let readiness_checker: Rc<dyn DeploymentReadinessCheckerContract> =
        match &deps.create_readiness_checker {
            Some(create) => create(deployment_config.clone(), project_root)?,
            None => Rc::new(ReadinessChecker::new(
                deployment_config.clone(),
                project_root,
                deploy_logger.clone(),
                params.host.clone(),
                env.clone(),
            )),
        };
    let backoff = &config.daemon.backoff;
    let breaker = match &deps.create_deploy_circuit_breaker {
        Some(create) => create(
            backoff.failure_threshold,
            backoff.base_cooldown_ms,
            backoff.max_cooldown_ms,
        ),
        None => Rc::new(CircuitBreaker::new(
            backoff.failure_threshold,
            backoff.base_cooldown_ms,
            backoff.max_cooldown_ms,
        )),
    };
    // The deploy status reads the breaker through the executor's stats.
    let observed = breaker.clone();
    let executor_options = DeploymentExecutorOptions {
        circuit_state: Some(Box::new(move || observed.get_state())),
    };
    let handle = params
        .daemon_storage
        .get_database()
        .map_err(|error| AppError::new(error.to_string()))?;
    let db = params.daemon_storage.db().clone();
    let executor = match &deps.create_deployment_executor {
        Some(create) => create(
            deployment_config.clone(),
            project_root,
            db,
            handle,
            executor_options,
        )?,
        None => Rc::new(
            DeploymentExecutor::new(
                deployment_config.clone(),
                project_root,
                deploy_logger.clone(),
                db,
                handle,
                executor_options,
                params.host.clone(),
                env,
            )
            .map_err(|error| AppError::new(error.to_string()))?,
        ),
    };
    let source = readiness_checker.clone().source();
    let runner: Rc<dyn DeploymentRunner> = executor.clone();
    let trigger = match &deps.create_deploy_trigger {
        Some(create) => create(
            source,
            params.approval_queue.clone(),
            breaker,
            runner,
            deployment_config.clone(),
        ),
        None => DeployTrigger::new(
            source,
            params.approval_queue.clone(),
            breaker,
            runner,
            deployment_config.clone(),
            deploy_logger.clone(),
        ),
    };

    params
        .trigger_registry
        .register(Rc::new(trigger.clone()))
        .map_err(|error| AppError::new(error.to_string()))?;
    params
        .heartbeat_loop
        .set_deploy_trigger(Rc::new(trigger.clone()));
    let bus = Rc::new(params.daemon_event_bus.clone());
    match &deps.register_deploy_approval_bridge {
        Some(register) => register(bus, params.approval_queue.clone(), trigger.clone()),
        None => {
            // The unsubscriber is not kept.
            let _ = register_deploy_approval_bridge(
                bus,
                params.approval_queue.clone(),
                Rc::new(trigger.clone()),
                deploy_logger,
            );
        }
    }
    for event in ["task:completed", "task:failed"] {
        let heartbeat = params.heartbeat_loop.clone();
        params.task_manager.on(event, move |settled| {
            heartbeat.on_task_settled(settled.task_id())
        });
    }

    {
        let mut context = params.daemon_context.borrow_mut();
        context.deployment_executor = Some(executor.clone());
        context.readiness_checker = Some(readiness_checker.clone());
        context.deploy_trigger = Some(trigger.clone());
    }

    // All three scripts: the last two run only after a deploy.
    let scripts = [
        ("DEPLOY_SCRIPT_PATH", &deployment_config.script_path),
        (
            "DEPLOY_POST_SCRIPT_PATH",
            &deployment_config.post_script_path,
        ),
        (
            "DEPLOY_ROLLBACK_SCRIPT_PATH",
            &deployment_config.rollback_script_path,
        ),
    ];
    for (setting, script_path) in scripts {
        let Some(script_path) = script_path.as_deref().filter(|p| !p.is_empty()) else {
            continue;
        };
        if let Err(error) = readiness_checker.validate_script_path(script_path) {
            let _ = logger.warn(
                "Deployment script path validation failed at startup (will be re-validated at execution time)",
                meta([
                    ("setting", setting.into()),
                    ("scriptPath", script_path.into()),
                    ("reason", error.message.as_str().into()),
                ]),
            );
        }
    }

    let _ = logger.info(
        "Deployment subsystem initialized",
        meta([
            (
                "testCommand",
                deployment_config.test_command.as_str().into(),
            ),
            (
                "targetBranch",
                deployment_config.target_branch.as_str().into(),
            ),
            (
                "scriptPath",
                deployment_config
                    .script_path
                    .as_deref()
                    .unwrap_or("(not set)")
                    .into(),
            ),
        ]),
    );

    Ok(DeploymentStageResult {
        deployment_executor: Some(executor),
        readiness_checker: Some(readiness_checker),
        deploy_trigger: Some(trigger),
    })
}
