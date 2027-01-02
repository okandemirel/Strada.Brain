//! `src/core/bootstrap-stages.test.ts`: delegation, memory consolidation, deployment and the
//! dashboard's post-boot registrations.

#![allow(clippy::unwrap_used, clippy::float_cmp)]

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_itg1_bootstrap_stages_support/dashboard.rs"]
mod dashboard;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use agents::{close, params, with_delegation};
use sb_app::core::bootstrap_memory::{BootEmbedder, EmbeddingIdentitySource};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, DashboardPostBootStageDeps, DeploymentReadinessCheckerContract,
    DeploymentStageDeps, EmbeddingState, MemoryConsolidationStageDeps,
    MultiAgentDelegationStageDeps, StageConsolidation,
};
use sb_app::core::bootstrap_stages::stage_agents::{
    ConsolidationLoop, ConsolidationMemory, DeployLoop, DeploymentParams,
    MemoryConsolidationParams, initialize_deployment_stage, initialize_memory_consolidation_stage,
    initialize_multi_agent_delegation_stage,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    DashboardPostBootParams, register_dashboard_post_boot_stage,
};
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::{AgentId, AgentInstance, AgentStatus};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, ChannelType, IncomingMessage,
};
use sb_contracts::config::subsystem_config_types::ModelTier;
use sb_contracts::daemon::daemon_types::ITrigger;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_daemon::daemon::deployment::deployment_executor::DeploymentExecutor;
use sb_daemon::daemon::deployment::deployment_types::{DeployError, ReadinessResult};
use sb_daemon::daemon::deployment::logger::{DeployLogger, Logged};
use sb_daemon::daemon::heartbeat_loop::{
    ConsolidationCycle, ConsolidationEngine, DeployTrigger as LoopDeployTrigger,
};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_trigger::{DeployTrigger, ReadinessSource};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_log::Level;
use sb_memory::memory::unified::agentdb_memory::ConsolidationInternals;
use sb_memory::memory::unified::consolidation_engine::ConsolidationEngineOptions;
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::{AgentManager, AgentOrchestrator};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_orchestrate::agents::multi::delegation::delegation_log::{DelegationLog, DelegationStart};
use sb_orchestrate::agents::multi::delegation::delegation_manager::DelegationManager;
use sb_orchestrate::agents::multi::delegation::delegation_tool::create_delegation_tools;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::tasks::task_storage::TaskStorage;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_toolset::core::tool_registry::PartialToolMetadata;
use sb_values::common::capability_contract::{BootReport, GoldenPath};
use sb_web::daemon::daemon_cli::{DaemonConsolidation, DaemonContext, DaemonReadiness};
use support::{global_logger, logged, messages};
use w10_boot3_support::{TempDir, resolved, run};

fn same<A: ?Sized, B: ?Sized>(a: &Rc<A>, b: &Rc<B>) -> bool {
    Rc::as_ptr(a).cast::<u8>() == Rc::as_ptr(b).cast::<u8>()
}

type Made<T> = Rc<RefCell<Option<Rc<T>>>>;

fn kept<T>(made: &Made<T>) -> Rc<T> {
    made.borrow().clone().unwrap()
}

// ── delegation ─────────────────────────────────────────────────────────────

struct Named(&'static str);

#[async_trait::async_trait(?Send)]
impl IToolBase for Named {
    fn name(&self) -> String {
        self.0.to_owned()
    }
    fn description(&self) -> String {
        "invented".to_owned()
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Err(AppError::new("never run"))
    }
}

impl ITool for Named {}

fn metadata(read_only: bool) -> PartialToolMetadata {
    PartialToolMetadata {
        name: None,
        description: None,
        category: None,
        dangerous: None,
        requires_confirmation: None,
        read_only: Some(read_only),
        read_only_inferred: None,
        dependencies: None,
        control_plane_only: None,
        requires_bridge: None,
        installed: None,
        available: None,
        availability_reason: None,
    }
}

/// The orchestrator a submitted message carries; nothing is asked of it.
struct Live;

impl AgentOrchestrator for Live {
    fn set_unified_budget_manager(
        &self,
        _: Rc<sb_budget::budget::unified_budget_manager::UnifiedBudgetManager>,
    ) {
    }
    fn set_workspace_bus(&self, _: sb_contracts::dashboard::workspace_bus::WorkspaceBus) {}
    fn set_monitor_lifecycle(&self, _: Rc<dyn sb_contracts::traits::MonitorSink>) {}
    fn set_goal_storage(&self, _: Rc<sb_goals::goals::goal_storage::GoalStorage>) {}
    fn set_task_checkpoint_store(&self, _: Rc<sb_records::checkpoint_store::TaskCheckpointStore>) {}
    fn set_command_gate(&self, _: Option<Rc<dyn sb_contracts::traits::CommandGate>>) {}
    fn set_framework_prompt_generator(
        &self,
        _: Rc<dyn sb_agent::agents::orchestrator::FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn add_tool(&self, _: Rc<dyn ITool>) -> Result<(), AppError> {
        Ok(())
    }
    fn handle_message(
        &self,
        _: IncomingMessage,
    ) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
    fn cleanup_sessions(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn dispose(&self) -> sb_rt::Task<()> {
        let done = sb_rt::Task::pending();
        done.settle(());
        done
    }
    fn engine(&self) -> Option<Rc<sb_agent::agents::orchestrator::Orchestrator>> {
        None
    }
}

#[derive(Default)]
struct DelegationSeen {
    registry: Made<AgentRegistry>,
    tracker: Made<AgentBudgetTracker>,
    manager: Made<AgentManager>,
    log: Made<DelegationLog>,
    tiers: Made<TierRouter>,
    delegation: Made<DelegationManager>,
    tools: RefCell<Vec<Rc<dyn ITool>>>,
}

#[test]
fn initializes_multi_agent_delegation_and_wires_daemon_context_and_dashboard_state() {
    run(async {
        global_logger();
        let (agents, mut params) = params(|config, _| {
            with_delegation(config);
            config.delegation.types = Vec::new();
            config.memory.unified.dimensions = 1536.0;
        });
        let vaults = VaultRegistry::new();
        let metrics = Rc::new(MetricsCollector::new());
        let router = Rc::new(ProviderRouter::new(
            agents.providers.manager.clone(),
            sb_contracts::agent_core::routing::routing_types::RoutingPreset::Balanced,
            Default::default(),
        ));
        let dashboard = dashboard::dashboard(&agents.root);
        params
            .tool_registry
            .register(Rc::new(Named("tool-1")), Some(metadata(false)))
            .unwrap();
        let registry = params.tool_registry.clone();
        let runner: Rc<dyn sb_contracts::tasks::orchestrator_contract::IOrchestrator> =
            Rc::new(agents::NoRunner);
        let ran_on: Rc<RefCell<Vec<Rc<dyn AgentOrchestrator>>>> = Rc::default();
        params.task_runner = Rc::new({
            let (runner, ran_on) = (runner.clone(), ran_on.clone());
            move |live| {
                ran_on.borrow_mut().push(live);
                runner.clone()
            }
        });
        params.vault_registry = Some(vaults.clone());
        params.vault_write_hook_budget_ms = Some(123.0);
        params.shared_orchestrator_deps.metrics = Some(metrics.clone());
        params.provider_router = Some(router.clone());
        params.dashboard = Some(dashboard.clone());

        let seen: Rc<DelegationSeen> = Rc::default();
        type Vaulted = (bool, Option<f64>);
        let manager_given: Rc<RefCell<Option<Vaulted>>> = Rc::default();
        type Delegated = (bool, Option<f64>, bool, Vec<(String, Option<bool>)>);
        let delegation_given: Rc<RefCell<Option<Delegated>>> = Rc::default();
        let live_map = Rc::new(RefCell::new(None));
        let same_vaults = |given: &Option<VaultRegistry>, ours: &VaultRegistry| {
            given.as_ref().is_some_and(|given| {
                Rc::ptr_eq(
                    &given.pending_registrations(),
                    &ours.pending_registrations(),
                )
            })
        };
        let deps = MultiAgentDelegationStageDeps {
            create_agent_registry: Some(Box::new({
                let seen = seen.clone();
                move |db, handle| {
                    let made = Rc::new(AgentRegistry::new(db, handle));
                    *seen.registry.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_agent_budget_tracker: Some(Box::new({
                let seen = seen.clone();
                move |storage| {
                    let made = Rc::new(AgentBudgetTracker::new(storage));
                    *seen.tracker.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_agent_manager: Some(Box::new({
                let (seen, given, vaults) = (seen.clone(), manager_given.clone(), vaults.clone());
                move |options| {
                    *given.borrow_mut() = Some((
                        same_vaults(&options.vault_registry, &vaults),
                        options.vault_write_hook_budget_ms,
                    ));
                    let made = AgentManager::new(options);
                    *seen.manager.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_delegation_log: Some(Box::new({
                let seen = seen.clone();
                move |db, handle| {
                    let made = DelegationLog::new(db, handle)?;
                    *seen.log.borrow_mut() = Some(made.clone());
                    Ok(made)
                }
            })),
            create_tier_router: Some(Box::new({
                let seen = seen.clone();
                move |tiers, db, handle| {
                    let made = Rc::new(TierRouter::new(tiers, Some((db, handle)))?);
                    *seen.tiers.borrow_mut() = Some(made.clone());
                    Ok(made)
                }
            })),
            create_delegation_manager: Some(Box::new({
                let (seen, given, vaults, metrics, live_map) = (
                    seen.clone(),
                    delegation_given.clone(),
                    vaults.clone(),
                    metrics.clone(),
                    live_map.clone(),
                );
                move |options| {
                    let shared = options
                        .shared_orchestrator_deps
                        .metrics
                        .as_ref()
                        .is_some_and(|given| Rc::ptr_eq(given, &metrics));
                    let tools = options
                        .tool_metadata_by_name
                        .borrow()
                        .iter()
                        .map(|(name, tool)| (name.clone(), tool.read_only))
                        .collect();
                    *live_map.borrow_mut() = Some(options.tool_metadata_by_name.clone());
                    *given.borrow_mut() = Some((
                        same_vaults(&options.vault_registry, &vaults),
                        options.vault_write_hook_budget_ms,
                        shared,
                        tools,
                    ));
                    let made = DelegationManager::new(options);
                    *seen.delegation.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_delegation_tools: Some(Rc::new({
                let seen = seen.clone();
                move |types, delegator, parent, depth, max_depth| {
                    let made: Vec<Rc<dyn ITool>> =
                        create_delegation_tools(types, delegator, parent, depth, max_depth)
                            .into_iter()
                            .map(|tool| tool as Rc<dyn ITool>)
                            .collect();
                    seen.tools.borrow_mut().extend(made.iter().cloned());
                    made
                }
            })),
            default_delegation_types: Some(vec![
                sb_contracts::config::subsystem_config_types::DelegationTypeConfig {
                    name: "delegate_task".to_owned(),
                    tier: ModelTier::Cheap,
                    timeout_ms: 60_000.0,
                    max_iterations: 10.0,
                    system_prompt: None,
                },
            ]),
        };
        let result = initialize_multi_agent_delegation_stage(params, &deps)
            .await
            .unwrap();

        let manager = kept(&seen.manager);
        let tracker = kept(&seen.tracker);
        let delegation = kept(&seen.delegation);
        let log = kept(&seen.log);
        let tiers = kept(&seen.tiers);
        // Initialized by the stage: both answer.
        assert!(kept(&seen.registry).get_by_id("nobody").unwrap().is_none());
        tracker.get_all_agent_usages().unwrap();

        assert_eq!(*manager_given.borrow(), Some((true, Some(123.0))));
        let tool_1 = ("tool-1".to_owned(), Some(false));
        let given = delegation_given.borrow().clone().unwrap();
        assert_eq!((given.0, given.1, given.2), (true, Some(123.0), true));
        assert!(given.3.contains(&tool_1), "{:?}", given.3);
        // The registry's own map: what is registered later is in it.
        registry
            .register(Rc::new(Named("tool-2")), Some(metadata(true)))
            .unwrap();
        let map = live_map.borrow().clone().unwrap();
        assert!(map.borrow().contains_key("tool-2"));

        let agent = AgentInstance {
            id: AgentId::from("agent-123".to_owned()),
            key: "web:chat-123".to_owned(),
            channel_type: ChannelType::Web,
            chat_id: "chat-123".to_owned(),
            status: AgentStatus::Active,
            created_at: 0.0,
            last_activity: 0.0,
            budget_cap_usd: 5.0,
            memory_entry_count: 0.0,
        };
        let live: Rc<dyn AgentOrchestrator> = Rc::new(Live);
        let attachments = vec![Attachment {
            name: "shot.png".to_owned().into(),
            r#type: sb_contracts::channels::channel_messages_interface::AttachmentType::Image,
            url: None,
            data: None,
            mime_type: None,
            size: None,
        }];
        let submit = manager.background_task_submitter().unwrap();
        submit(
            IncomingMessage {
                channel_type: ChannelType::from("web"),
                chat_id: "chat-123".to_owned(),
                conversation_id: Some("conv-123".to_owned()),
                monitor_scope: None,
                user_id: "user-123".to_owned(),
                text: "Fix the broken flow".into(),
                attachments: Some(attachments.clone()),
                reply_to: None,
                reply_token: None,
                timestamp: 1_774_612_800_000.0,
            },
            agent,
            live.clone(),
        )
        .await
        .unwrap();
        let submitted = agents.enqueued.0.borrow().clone();
        assert_eq!(submitted.len(), 1);
        let task = &submitted[0];
        assert_eq!(task.chat_id, "chat-123");
        assert_eq!(task.channel_type, "web");
        assert_eq!(task.prompt, JsString::from("Fix the broken flow"));
        assert_eq!(task.agent_id.as_deref(), Some("agent-123"));
        assert_eq!(task.attachments, Some(attachments));
        assert_eq!(task.conversation_id.as_deref(), Some("conv-123"));
        assert_eq!(task.user_id.as_deref(), Some("user-123"));
        assert!(same(task.orchestrator.as_ref().unwrap(), &runner));
        assert!(same(&ran_on.borrow()[0], &live));

        // The agents' delegation factory builds the delegation tools and the fan-out.
        let factory = manager.delegation_factory_for_tests().unwrap();
        let before = seen.tools.borrow().len();
        let of_agent = factory("agent-123", 0.0).unwrap();
        assert!(seen.tools.borrow().len() > before);
        assert!(same(&of_agent[0], &seen.tools.borrow()[before]));
        // The root was given the created tools.
        let added = agents.orchestrator.added.borrow().clone();
        assert!(added.iter().any(|tool| same(tool, &seen.tools.borrow()[0])));
        // The provider router resolves through the stage's tier router.
        assert_eq!(
            router.resolve_for_tier(ModelTier::Cheap).unwrap(),
            Some(("d".to_owned(), "d-chat".to_owned()))
        );
        assert_eq!(
            router.get_escalation_tier(ModelTier::Cheap),
            Some(ModelTier::Standard)
        );
        assert_eq!(router.get_escalation_tier(ModelTier::Premium), None);
        assert_eq!(
            router.get_type_effective_tier("code_review", ModelTier::Cheap),
            ModelTier::Cheap
        );
        tiers
            .set_override("code_review", ModelTier::Premium)
            .unwrap();
        assert_eq!(
            router.get_type_effective_tier("code_review", ModelTier::Cheap),
            ModelTier::Premium
        );
        // A router no tier router was given answers without one.
        let bare = ProviderRouter::new(
            agents.providers.manager.clone(),
            sb_contracts::agent_core::routing::routing_types::RoutingPreset::Balanced,
            Default::default(),
        );
        assert_eq!(bare.resolve_for_tier(ModelTier::Cheap).unwrap(), None);
        assert_eq!(bare.get_escalation_tier(ModelTier::Cheap), None);
        assert_eq!(
            bare.get_type_effective_tier("code_review", ModelTier::Cheap),
            ModelTier::Cheap
        );
        // The dashboard reads the stage's own log and manager.
        let (shown_log, shown_manager) = dashboard.wired_delegation_for_tests().unwrap();
        assert!(shown_log.get_history(None).unwrap().is_empty());
        log.start(&DelegationStart {
            parent_agent_id: "agent-123".to_owned(),
            sub_agent_id: "sub-1".to_owned(),
            r#type: "delegate_task".to_owned(),
            model: "d-chat".to_owned(),
            tier: "cheap".to_owned(),
            depth: 0.0,
        })
        .unwrap();
        let history = shown_log.get_history(None).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].get("subAgentId"), Some(&Value::from("sub-1")));
        assert!(
            shown_manager
                .get_active_delegations(None)
                .unwrap()
                .is_empty()
        );
        {
            let context = agents.daemon_context.borrow();
            assert!(same(context.agent_manager.as_ref().unwrap(), &manager));
            assert!(same(
                context.agent_budget_tracker.as_ref().unwrap(),
                &tracker
            ));
            assert!(same(
                context.delegation_manager.as_ref().unwrap(),
                &delegation
            ));
            assert!(same(context.delegation_log.as_ref().unwrap(), &log));
            assert!(same(context.tier_router.as_ref().unwrap(), &tiers));
        }
        assert!(Rc::ptr_eq(result.agent_manager.as_ref().unwrap(), &manager));
        assert!(Rc::ptr_eq(
            result.agent_budget_tracker.as_ref().unwrap(),
            &tracker
        ));
        assert!(Rc::ptr_eq(
            result.delegation_manager.as_ref().unwrap(),
            &delegation
        ));
        close(&result, agents).await;
    });
}

// ── memory consolidation ───────────────────────────────────────────────────

/// An AgentDB memory that only has to hand out its internals.
struct Memory(ConsolidationInternals);

impl ConsolidationMemory for Memory {
    fn consolidation_internals(&self) -> Option<ConsolidationInternals> {
        let i = &self.0;
        Some(ConsolidationInternals {
            sqlite_db: i.sqlite_db.clone(),
            entries: i.entries.clone(),
            hnsw_store: i.hnsw_store.clone(),
            hnsw_write_mutex: i.hnsw_write_mutex.clone(),
            text_index: i.text_index.clone(),
        })
    }
}

async fn memory(
    root: &str,
) -> (
    sb_memory::memory::unified::agentdb_memory::AgentDbMemory,
    Memory,
) {
    let mut config =
        sb_contracts::memory::unified::unified_memory_interface::default_memory_config();
    config.db_path = format!("{root}/agentdb");
    config.dimensions = 4.0;
    config.quantization_type =
        sb_contracts::memory::unified::unified_memory_interface::QuantizationType::None;
    config.enable_auto_tiering = false;
    let memory = sb_memory::memory::unified::agentdb_memory::AgentDbMemory::new(
        config,
        sb_sqlite::Db::spawn().unwrap(),
    );
    memory.initialize().await.unwrap();
    let internals = memory.get_consolidation_internals();
    (memory, Memory(internals))
}

/// An engine that records an undo and answers these merges.
#[derive(Default)]
struct Engine {
    merges: RefCell<Vec<String>>,
    undone: RefCell<Vec<String>>,
}

struct Cycles;

impl ConsolidationEngine for Cycles {
    fn run_cycle(
        &self,
        _: sb_rt::AbortSignal,
    ) -> sb_contracts::LocalFuture<'static, Result<ConsolidationCycle, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("no cycle here"))))
    }
}

impl DaemonConsolidation for Engine {
    fn get_stats(&self) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn preview(&self) -> sb_contracts::LocalFuture<'static, Result<Object, AppError>> {
        Box::pin(std::future::ready(Ok(Object::new())))
    }
    fn run_cycle(&self) -> sb_contracts::LocalFuture<'static, Result<Value, AppError>> {
        Box::pin(std::future::ready(Ok(Value::Null)))
    }
    fn undo(
        &self,
        id: sb_js::JsString,
    ) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        self.undone.borrow_mut().push(id.to_string_lossy());
        Box::pin(std::future::ready(Ok(())))
    }
}

/// The engine and the cycles it gives the loop.
struct Built(Rc<Engine>, Rc<dyn ConsolidationEngine>);

impl DaemonConsolidation for Built {
    fn get_stats(&self) -> Result<Value, AppError> {
        self.0.get_stats()
    }
    fn preview(&self) -> sb_contracts::LocalFuture<'static, Result<Object, AppError>> {
        self.0.preview()
    }
    fn run_cycle(&self) -> sb_contracts::LocalFuture<'static, Result<Value, AppError>> {
        DaemonConsolidation::run_cycle(self.0.as_ref())
    }
    fn undo(
        &self,
        id: sb_js::JsString,
    ) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        self.0.undo(id)
    }
}

impl StageConsolidation for Built {
    fn find_histogram_merges(&self) -> Result<Vec<String>, AppError> {
        Ok(self.0.merges.borrow().clone())
    }
    fn cycles(self: Rc<Self>) -> Rc<dyn ConsolidationEngine> {
        self.1.clone()
    }
}

#[derive(Default)]
struct Loop(RefCell<Vec<(Rc<dyn ConsolidationEngine>, f64)>>);

impl ConsolidationLoop for Loop {
    fn set_consolidation_engine(&self, engine: Rc<dyn ConsolidationEngine>, idle_minutes: f64) {
        self.0.borrow_mut().push((engine, idle_minutes));
    }
}

struct Embeds(RefCell<Vec<Vec<JsString>>>);

impl EmbeddingIdentitySource for Embeds {}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embeds {
    fn name(&self) -> String {
        "invented".to_owned()
    }
    fn dimensions(&self) -> f64 {
        4.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0.borrow_mut().push(texts);
        Ok(EmbeddingBatch {
            embeddings: vec![vec![0.5; 4]],
            usage: EmbeddingUsage {
                total_tokens: 1.0,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

struct Consolidated {
    options: ConsolidationEngineOptions,
    engine: Rc<Engine>,
    built: Rc<dyn StageConsolidation>,
    result: Option<Rc<dyn DaemonConsolidation>>,
    context: Rc<RefCell<DaemonContext>>,
    heartbeat: Rc<Loop>,
    cycles: Rc<dyn ConsolidationEngine>,
    logger: &'static sb_log::logger::Logger,
    notices: Vec<String>,
}

/// Runs the stage enabled over an AgentDB memory, with a factory that keeps what it was given.
async fn consolidate(
    root: &str,
    providers: &providers::Providers,
    embedder: Option<Rc<dyn BootEmbedder>>,
    exempt: &[&str],
    merges: &[&str],
) -> Consolidated {
    let (memory_kept, internals) = memory(root).await;
    let mut config = agents::agents_config(root);
    config.memory.consolidation.enabled = true;
    config.memory.consolidation.idle_minutes = 10.0;
    config.memory.consolidation.threshold = 0.8;
    config.memory.unified.dimensions = 4.0;
    config.memory.decay.exempt_domains = exempt.iter().map(|d| (*d).to_owned()).collect();
    let storage = agents::daemon_storage(root);
    let context = agents::daemon_context(&storage, &config);
    let logger = stage::logger(root);
    let heartbeat: Rc<Loop> = Rc::default();
    let engine = Rc::new(Engine {
        merges: RefCell::new(merges.iter().map(|m| (*m).to_owned()).collect()),
        undone: RefCell::default(),
    });
    let cycles: Rc<dyn ConsolidationEngine> = Rc::new(Cycles);
    let built: Rc<dyn StageConsolidation> = Rc::new(Built(engine.clone(), cycles.clone()));
    let seen: Rc<RefCell<Option<ConsolidationEngineOptions>>> = Rc::default();
    let deps = MemoryConsolidationStageDeps {
        create_memory_consolidation_engine: Some(Box::new({
            let (seen, built) = (seen.clone(), built.clone());
            move |options| {
                *seen.borrow_mut() = Some(options);
                Ok(built.clone())
            }
        })),
    };
    let notices: Rc<RefCell<Vec<String>>> = Rc::default();
    let kept = notices.clone();
    let result = initialize_memory_consolidation_stage(
        MemoryConsolidationParams {
            config: Rc::new(config),
            logger,
            memory_manager: Some(Rc::new(internals) as Rc<dyn ConsolidationMemory>),
            db: sb_sqlite::Db::spawn().unwrap(),
            cached_embedding_provider: embedder,
            provider_manager: providers.manager.clone(),
            learning_event_bus: None,
            heartbeat_loop: heartbeat.clone(),
            daemon_context: context.clone(),
            tier_router: None,
            on_degraded: Some(Rc::new(move |notice: &str| {
                kept.borrow_mut().push(notice.to_owned());
            })),
            env: Default::default(),
        },
        &deps,
    )
    .await;
    drop(memory_kept);
    let options = seen.borrow_mut().take().unwrap();
    let notices = notices.borrow().clone();
    Consolidated {
        options,
        engine,
        built,
        result: result.consolidation_engine,
        context,
        heartbeat,
        cycles,
        logger,
        notices,
    }
}

#[test]
fn wires_memory_consolidation_without_an_embedding_provider_but_hands_it_no_stand_in_embedder() {
    run(async {
        global_logger();
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let done = consolidate(&root, &providers, None, &["identity"], &[]).await;

        let refused = (done.options.generate_embedding)("abc".into()).await;
        let refused = refused.err().unwrap();
        assert!(
            refused.message.contains("embedding provider"),
            "{refused:?}"
        );
        let warned = messages(done.logger, Level::Warn);
        assert!(
            warned.iter().any(|m| m.contains("will not merge anything")),
            "{warned:?}"
        );
        let summary = (done.options.summarize_with_llm)(vec!["a".into(), "b".into()])
            .await
            .unwrap();
        // The seat's answer, through the provider.
        assert_eq!(summary.summary, JsString::from("done"));
        assert!(!providers.wire.asked.borrow().is_empty());
        {
            let looped = done.heartbeat.0.borrow();
            assert_eq!(looped.len(), 1);
            assert!(same(&looped[0].0, &done.cycles));
            assert_eq!(looped[0].1, 10.0);
        }
        let context = done.context.borrow();
        assert!(same(
            context.consolidation_engine.as_ref().unwrap(),
            &done.built
        ));
        assert!(same(done.result.as_ref().unwrap(), &done.built));
        let informed = logged(done.logger, Level::Info);
        assert!(
            informed
                .iter()
                .any(|(m, meta)| m == "Memory consolidation engine initialized"
                    && meta.contains(r#""idleMinutes":10"#)),
            "{informed:?}"
        );
        providers.manager.shutdown();
    });
}

#[test]
fn embeds_consolidation_summaries_with_the_embedding_provider_when_there_is_one() {
    run(async {
        global_logger();
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let embeds = Rc::new(Embeds(RefCell::default()));
        let done = consolidate(&root, &providers, Some(embeds.clone()), &[], &[]).await;

        let vector = (done.options.generate_embedding)("abc".into())
            .await
            .unwrap();
        assert_eq!(vector.len(), 4);
        assert!(vector.iter().all(|x| *x == 0.5));
        assert_eq!(*embeds.0.borrow(), [vec![JsString::from("abc")]]);
        let warned = messages(done.logger, Level::Warn);
        assert!(
            !warned.iter().any(|m| m.contains("will not merge anything")),
            "{warned:?}"
        );
        providers.manager.shutdown();
    });
}

#[test]
fn offers_undo_for_merges_made_on_histogram_vectors_and_undoes_none_itself() {
    run(async {
        global_logger();
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let merges = ["log-3", "log-2", "log-1"];
        let done = consolidate(&root, &providers, None, &[], &merges).await;

        assert!(done.engine.undone.borrow().is_empty());
        assert_eq!(done.notices.len(), 1);
        let notice = &done.notices[0];
        assert!(notice.contains("3 earlier merges"), "{notice}");
        assert!(notice.contains("memory:consolidation-undo"), "{notice}");
        // Newest first: a merge of a summary must be undone before that summary's own.
        let at = |id: &str| notice.find(id).unwrap();
        assert!(
            at("log-3") < at("log-2") && at("log-2") < at("log-1"),
            "{notice}"
        );
        let warned = logged(done.logger, Level::Warn);
        assert!(
            warned
                .iter()
                .any(|(m, meta)| m.contains("character-histogram")
                    && meta.contains(r#""logIds":["log-3","log-2","log-1"]"#)),
            "{warned:?}"
        );

        let none = format!("{root}/none");
        std::fs::create_dir_all(&none).unwrap();
        let done = consolidate(&none, &providers, None, &[], &[]).await;
        assert!(done.notices.is_empty());
        providers.manager.shutdown();
    });
}

// ── deployment ─────────────────────────────────────────────────────────────

/// A checker no script of which can run.
struct BadPath;

impl DaemonReadiness for BadPath {
    fn check_readiness(
        &self,
        _: bool,
    ) -> sb_contracts::LocalFuture<'static, Result<ReadinessResult, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("not checked here"))))
    }
}

impl ReadinessSource for BadPath {
    fn check_readiness(
        &self,
        _: bool,
    ) -> sb_contracts::LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        Box::pin(std::future::pending())
    }
    fn invalidate_cache(&self) {}
}

impl DeploymentReadinessCheckerContract for BadPath {
    fn validate_script_path(&self, _: &str) -> Result<(), AppError> {
        Err(AppError::new("bad path"))
    }
    fn source(self: Rc<Self>) -> Rc<dyn ReadinessSource> {
        self
    }
}

#[derive(Default)]
struct DeployHooks(RefCell<Vec<Rc<dyn LoopDeployTrigger>>>);

impl DeployLoop for DeployHooks {
    fn set_deploy_trigger(&self, trigger: Rc<dyn LoopDeployTrigger>) {
        self.0.borrow_mut().push(trigger);
    }
    fn on_task_settled(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
}

struct Quiet;

impl DeployLogger for Quiet {
    fn debug(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn info(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn warn(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn error(&self, _: &str, _: Option<sb_log::Meta>) -> Logged {
        Ok(())
    }
    fn warn_units(&self, _: JsString) -> Logged {
        Ok(())
    }
}

#[test]
fn initializes_deployment_wiring_and_preserves_warning_only_script_validation() {
    run(async {
        global_logger();
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let mut config: Config = agents::agents_config(&root);
        config.deployment.enabled = true;
        config.deployment.target_branch = "main".to_owned();
        config.deployment.script_path = Some("deploy.sh".to_owned());
        config.daemon.backoff.failure_threshold = 2.0;
        config.daemon.backoff.base_cooldown_ms = 1000.0;
        config.daemon.backoff.max_cooldown_ms = 10_000.0;
        let storage = agents::daemon_storage(&root);
        let context = agents::daemon_context(&storage, &config);
        let registry = Rc::new(TriggerRegistry::new());
        let hooks: Rc<DeployHooks> = Rc::default();
        let tasks = Rc::new(TaskStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/tasks.db"),
        ));
        tasks.initialize().unwrap();
        let task_manager = TaskManager::new(tasks, Rc::new(agents::Enqueued::default()), None);
        let logger = stage::logger(&root);

        let checker = Rc::new(BadPath);
        let executor: Made<DeploymentExecutor> = Rc::default();
        let trigger: Rc<RefCell<Option<DeployTrigger>>> = Rc::default();
        let deps = DeploymentStageDeps {
            create_readiness_checker: Some(Box::new({
                let checker = checker.clone();
                move |_, _| Ok(checker.clone())
            })),
            create_deployment_executor: Some(Box::new({
                let (kept, root) = (executor.clone(), root.clone());
                move |config, _, db, handle, options| {
                    let made = Rc::new(
                        DeploymentExecutor::new(
                            config,
                            &root,
                            Rc::new(Quiet),
                            db,
                            handle,
                            options,
                            Rc::new(sb_proc::host::SystemHost::default()),
                            Rc::new(Default::default()),
                        )
                        .map_err(|e| AppError::new(e.to_string()))?,
                    );
                    *kept.borrow_mut() = Some(made.clone());
                    Ok(made)
                }
            })),
            create_deploy_trigger: Some(Box::new({
                let kept = trigger.clone();
                move |source, queue, breaker, runner, config| {
                    let made =
                        DeployTrigger::new(source, queue, breaker, runner, config, Rc::new(Quiet));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
            ..DeploymentStageDeps::default()
        };
        let result = initialize_deployment_stage(
            DeploymentParams {
                config: Rc::new(config),
                logger,
                daemon_storage: storage.clone(),
                approval_queue: Rc::new(ApprovalQueue::new(storage, 30.0, None)),
                trigger_registry: registry.clone(),
                heartbeat_loop: hooks.clone(),
                daemon_event_bus: sb_contracts::core::event_bus::typed_event_bus(),
                task_manager: task_manager.clone(),
                daemon_context: context.clone(),
                host: Rc::new(sb_proc::host::SystemHost::default()),
                env: Default::default(),
            },
            &deps,
        )
        .await;

        let executor = kept(&executor);
        let made = trigger.borrow().clone().unwrap();
        // The factory's trigger is the registered one and the loop's: readiness set on it shows.
        assert_eq!(registry.count(), 1);
        let registered = registry.get_by_name(&made.metadata().name).unwrap();
        assert!(!registered.should_fire(sb_rt::date_now()).unwrap());
        made.set_cached_readiness(Some(ready()));
        assert!(registered.should_fire(sb_rt::date_now()).unwrap());
        assert_eq!(hooks.0.borrow().len(), 1);
        assert_eq!(task_manager.listener_count("task:completed"), 1);
        assert_eq!(task_manager.listener_count("task:failed"), 1);
        {
            let context = context.borrow();
            assert!(same(
                context.deployment_executor.as_ref().unwrap(),
                &executor
            ));
            assert!(same(context.readiness_checker.as_ref().unwrap(), &checker));
            let in_context = context.deploy_trigger.as_ref().unwrap();
            assert!(in_context.should_fire(sb_rt::date_now()).unwrap());
        }
        let warned = logged(logger, Level::Warn);
        assert!(
            warned.iter().any(|(m, meta)| m
                == "Deployment script path validation failed at startup (will be re-validated at execution time)"
                && meta.contains(r#""scriptPath":"deploy.sh""#)),
            "{warned:?}"
        );
        let informed = logged(logger, Level::Info);
        assert!(
            informed
                .iter()
                .any(|(m, meta)| m == "Deployment subsystem initialized"
                    && meta.contains(r#""targetBranch":"main""#)),
            "{informed:?}"
        );
        assert!(Rc::ptr_eq(
            result.deployment_executor.as_ref().unwrap(),
            &executor
        ));
        assert!(same(result.readiness_checker.as_ref().unwrap(), &checker));
        let returned = result.deploy_trigger.unwrap();
        assert!(returned.should_fire(sb_rt::date_now()).unwrap());
        made.set_cached_readiness(None);
        assert!(!returned.should_fire(sb_rt::date_now()).unwrap());
    });
}

fn ready() -> ReadinessResult {
    ReadinessResult {
        ready: true,
        reason: None,
        test_passed: true,
        git_clean: true,
        branch_match: true,
        timestamp: 0.0,
        cached: false,
    }
}

// ── dashboard post-boot ────────────────────────────────────────────────────

struct Cli;

#[async_trait::async_trait(?Send)]
impl sb_contracts::channels::channel_core_interface::IChannelSender for Cli {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<sb_contracts::channels::channel_core_interface::SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl sb_contracts::channels::channel_interface::Channel for Cli {}

#[test]
fn registers_dashboard_post_boot_integrations_from_shared_services() {
    run(async {
        global_logger();
        // The shared services: an agent manager and tracker the delegation stage built.
        let (agents, stage_params) = params(|config, _| config.agent.enabled = true);
        let built = initialize_multi_agent_delegation_stage(
            stage_params,
            &MultiAgentDelegationStageDeps::default(),
        )
        .await
        .unwrap();
        let root = agents.root.clone();
        let engine: Rc<dyn DaemonConsolidation> = Rc::new(Engine::default());
        let mut deploying = agents::agents_config(&root);
        deploying.deployment.enabled = true;
        deploying.daemon.backoff.failure_threshold = 2.0;
        deploying.daemon.backoff.base_cooldown_ms = 1000.0;
        deploying.daemon.backoff.max_cooldown_ms = 10_000.0;
        let storage = agents::daemon_storage(&root);
        initialize_deployment_stage(
            DeploymentParams {
                config: Rc::new(deploying),
                logger: stage::logger(&root),
                daemon_storage: storage.clone(),
                approval_queue: Rc::new(ApprovalQueue::new(storage, 30.0, None)),
                trigger_registry: Rc::new(TriggerRegistry::new()),
                heartbeat_loop: Rc::new(DeployHooks::default()),
                daemon_event_bus: sb_contracts::core::event_bus::typed_event_bus(),
                task_manager: agents.task_manager.clone(),
                daemon_context: agents.daemon_context.clone(),
                host: Rc::new(sb_proc::host::SystemHost::default()),
                env: Default::default(),
            },
            &DeploymentStageDeps {
                create_readiness_checker: Some(Box::new(|_, _| Ok(Rc::new(BadPath)))),
                register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
                ..DeploymentStageDeps::default()
            },
        )
        .await;
        agents.daemon_context.borrow_mut().consolidation_engine = Some(engine);
        assert!(agents.daemon_context.borrow().deployment_executor.is_some());

        let dashboard = dashboard::dashboard(&root);
        assert!(dashboard.wired_services_for_tests().is_empty());
        let manager: Rc<dyn sb_engine::agent_core::engine::synthesis::EngineProviderManager> =
            agents.providers.manager.clone();
        let channel: Rc<dyn sb_agent::agents::orchestrator::OrchestratorChannel> = Rc::new(Cli);
        let orchestrator = sb_agent::agents::orchestrator::Orchestrator::new(
            sb_agent::agents::orchestrator::OrchestratorOptions::new(
                manager,
                Vec::new(),
                channel,
                format!("{root}/project"),
                agents.providers.health.clone(),
            ),
        )
        .unwrap();
        register_dashboard_post_boot_stage(
            DashboardPostBootParams {
                dashboard: Some(dashboard.clone()),
                agent_manager: built.agent_manager.clone(),
                agent_budget_tracker: built.agent_budget_tracker.clone(),
                daemon_context: Some(agents.daemon_context.clone()),
                tool_registry: w10_boot3_support::tool_registry(),
                task_manager: agents.task_manager.clone(),
                orchestrator,
                soul_loader: sb_prompt::agents::soul::soul_loader::SoulLoader::new(
                    &root,
                    Default::default(),
                ),
                config: Rc::new(stage::config(&root, &[])),
                provider_manager: agents.providers.manager.clone(),
                user_profile_store: None,
                embedding_status: Rc::new(RefCell::new(BootstrapEmbeddingStatus {
                    state: EmbeddingState::Active,
                    rag_enabled: true,
                    configured_provider: "auto".to_owned(),
                    configured_model: None,
                    configured_dimensions: None,
                    resolved_provider_name: None,
                    resolution_source: None,
                    active_dimensions: None,
                    verified: true,
                    using_hash_fallback: false,
                    notice: None,
                })),
                strada_deps: Default::default(),
                boot_report: BootReport {
                    generated_at: String::new(),
                    channel_type: "cli".to_owned(),
                    stages: Vec::new(),
                    capabilities: Vec::new(),
                    golden_path: GoldenPath {
                        channels: Vec::new(),
                        recommended_preset: "balanced",
                        protected_workflows: Vec::new(),
                    },
                    startup_notices: Vec::new(),
                },
                provider_router: Some(Rc::new(ProviderRouter::new(
                    agents.providers.manager.clone(),
                    sb_contracts::agent_core::routing::routing_types::RoutingPreset::Balanced,
                    Default::default(),
                ))),
            },
            &DashboardPostBootStageDeps::default(),
        )
        .unwrap();

        let wired = dashboard.wired_services_for_tests();
        for service in [
            // The agent services.
            "agentManager",
            "agentBudgetTracker",
            // Consolidation and deployment.
            "consolidationEngine",
            "deploymentExecutor",
            "readinessChecker",
            // The extended services and the router.
            "toolRegistry",
            "taskManager",
            "providerRouter",
        ] {
            assert!(wired.contains(&service), "{service} is not in {wired:?}");
        }
        // The task manager it was given is this one.
        let task = agents
            .task_manager
            .submit(
                "chat",
                "web",
                &"seen by the dashboard".into(),
                Default::default(),
            )
            .unwrap();
        let listed = dashboard
            .wired_task_manager_for_tests()
            .unwrap()
            .list_all_active_tasks()
            .unwrap();
        assert!(listed.iter().any(|listed| listed.id == task.id));
        close(&built, agents).await;
    });
}
