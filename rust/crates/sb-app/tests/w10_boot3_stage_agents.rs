//! `src/core/bootstrap-stages/stage-agents.test.ts`. A factory of the deps sees what the stage
//! hands it and builds the real thing; what the original reads off a fake is read off that.

#![allow(clippy::unwrap_used, clippy::float_cmp)]

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use agents::{Agents, close, params, with_delegation};
use sb_app::core::bootstrap_memory::{BootEmbedder, EmbeddingIdentitySource};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    DeploymentReadinessCheckerContract, DeploymentStageDeps, MemoryConsolidationStageDeps,
    MultiAgentDelegationStageDeps, MultiAgentDelegationStageResult, StageConsolidation,
};
use sb_app::core::bootstrap_stages::stage_agents::{
    ConsolidationLoop, ConsolidationMemory, DeployLoop, DeploymentParams,
    MemoryConsolidationParams, MultiAgentDelegationParams, initialize_deployment_stage,
    initialize_memory_consolidation_stage, initialize_multi_agent_delegation_stage,
};
use sb_budget::agents::providers::billed_call::install_provider_usage_ledger;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::multi::agent_types::{AgentId, AgentInstance, AgentStatus};
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationRequest, DelegationResult, DelegationResultMetadata,
};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::config::subsystem_config_types::DeploymentConfig;
use sb_contracts::config::subsystem_config_types::ModelTier;
use sb_contracts::daemon::daemon_types::ITrigger;
use sb_contracts::memory::unified::unified_memory_interface::{
    QuantizationType, default_memory_config,
};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_daemon::daemon::deployment::deployment_executor::DeploymentExecutor;
use sb_daemon::daemon::deployment::deployment_types::{DeployError, ReadinessResult};
use sb_daemon::daemon::deployment::logger::{DeployLogger, Logged};
use sb_daemon::daemon::heartbeat_loop::{
    ConsolidationCycle, ConsolidationEngine, DeployTrigger as LoopDeployTrigger,
};
use sb_daemon::daemon::resilience::circuit_breaker::{CircuitBreaker, CircuitState};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_trigger::{
    DeployTrigger, DeploymentRunner, ReadinessSource,
};
use sb_engine::agent_core::engine::accounting::{
    CostBook, ProviderUsageLedgerDeps, create_provider_usage_ledger,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_memory::memory::unified::agentdb_memory::{AgentDbMemory, ConsolidationInternals};
use sb_memory::memory::unified::consolidation_engine::{ConsolidationEngineOptions, SummarizeFn};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::{AgentManager, AgentOrchestrator, MemoryConfig};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    AgentBudgetCap, DelegationManager,
};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, Delegator, create_delegation_tools,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::tasks::task_storage::TaskStorage;
use sb_security::security::rate_limiter::RateLimiter;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_write_gate::waiting_person_of;
use sb_web::daemon::daemon_cli::{DaemonConsolidation, DaemonReadiness};
use w10_boot3_support::{TempDir, context, parsed, resolved, run};

/// Boots the stage and runs `case` over the result.
fn staged(
    configure: impl FnOnce(&mut Config, &str) + 'static,
    set: impl FnOnce(&mut MultiAgentDelegationParams) + 'static,
    deps: MultiAgentDelegationStageDeps,
    case: impl AsyncFnOnce(&MultiAgentDelegationStageResult, &Agents) + 'static,
) {
    run(async move {
        let (agents, mut params) = params(configure);
        set(&mut params);
        let result = initialize_multi_agent_delegation_stage(params, &deps)
            .await
            .unwrap();
        case(&result, &agents).await;
        close(&result, agents).await;
    });
}

fn enabled(config: &mut Config, _: &str) {
    config.agent.enabled = true;
}

/// What the agent manager's factory was handed, read by `read`.
fn watching<T: 'static>(
    read: impl Fn(&sb_orchestrate::agents::multi::agent_manager::AgentManagerOptions) -> T + 'static,
) -> (MultiAgentDelegationStageDeps, Rc<RefCell<Option<T>>>) {
    let seen: Rc<RefCell<Option<T>>> = Rc::default();
    let kept = seen.clone();
    let deps = MultiAgentDelegationStageDeps {
        create_agent_manager: Some(Box::new(move |options| {
            *kept.borrow_mut() = Some(read(&options));
            AgentManager::new(options)
        })),
        ..MultiAgentDelegationStageDeps::default()
    };
    (deps, seen)
}

// ── the delegation stage ───────────────────────────────────────────────────

#[test]
fn returns_an_empty_object_no_agent_manager_when_config_agent_enabled_is_false() {
    staged(
        |_, _| {},
        |_| {},
        MultiAgentDelegationStageDeps::default(),
        async |result, _| {
            assert!(result.agent_manager.is_none());
            assert!(result.agent_budget_tracker.is_none());
            assert!(result.delegation_manager.is_none());
        },
    );
}

#[test]
fn returns_agent_manager_and_agent_budget_tracker_from_the_deps_factories() {
    let manager: Rc<RefCell<Option<Rc<AgentManager>>>> = Rc::default();
    let tracker: Rc<RefCell<Option<Rc<AgentBudgetTracker>>>> = Rc::default();
    let store_given = Rc::new(Cell::new(false));
    let (made_manager, made_tracker, given) =
        (manager.clone(), tracker.clone(), store_given.clone());
    let deps = MultiAgentDelegationStageDeps {
        create_agent_budget_tracker: Some(Box::new(move |storage| {
            let tracker = Rc::new(AgentBudgetTracker::new(storage));
            *made_tracker.borrow_mut() = Some(tracker.clone());
            tracker
        })),
        create_agent_manager: Some(Box::new(move |options| {
            // Measured 2026-08-20: without the root's authorization store a sub-agent's
            // orchestrator refused the document its task was about.
            given.set(options.authorized_paths_store.is_some());
            let made = AgentManager::new(options);
            *made_manager.borrow_mut() = Some(made.clone());
            made
        })),
        ..MultiAgentDelegationStageDeps::default()
    };
    staged(
        enabled,
        |_| {},
        deps,
        async move |result, _| {
            assert!(Rc::ptr_eq(
                result.agent_manager.as_ref().unwrap(),
                manager.borrow().as_ref().unwrap()
            ));
            assert!(
                store_given.get(),
                "the agent manager was not given the store"
            );
            assert!(Rc::ptr_eq(
                result.agent_budget_tracker.as_ref().unwrap(),
                tracker.borrow().as_ref().unwrap()
            ));
            assert!(result.delegation_manager.is_none());
        },
    );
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
    fn add_tool(
        &self,
        _: Rc<dyn sb_contracts::agents::tools::tool_interface::ITool>,
    ) -> Result<(), AppError> {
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
        sb_rt::start(async {})
    }
    fn engine(&self) -> Option<Rc<sb_agent::agents::orchestrator::Orchestrator>> {
        None
    }
}

#[test]
fn the_background_submitter_hands_the_agent_s_id_to_the_task_so_its_spend_reaches_the_agent_s_cap_audit_03_5()
 {
    staged(
        enabled,
        |_| {},
        MultiAgentDelegationStageDeps::default(),
        async |result, agents| {
            let submitter = result
                .agent_manager
                .as_ref()
                .unwrap()
                .background_task_submitter()
                .unwrap();
            let message = IncomingMessage {
                channel_type: ChannelType::Cli,
                chat_id: "c1".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "u1".to_owned(),
                text: "do it".into(),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            };
            let agent = AgentInstance {
                id: AgentId::from("agent_7".to_owned()),
                key: "cli:c1".to_owned(),
                channel_type: ChannelType::Cli,
                chat_id: "c1".to_owned(),
                status: AgentStatus::Active,
                created_at: 0.0,
                last_activity: 0.0,
                budget_cap_usd: 5.0,
                memory_entry_count: 0.0,
            };
            submitter(message, agent, Rc::new(Live)).await.unwrap();
            let task = agents.enqueued.0.borrow()[0].clone();
            assert_eq!(task.chat_id, "c1");
            assert_eq!(task.prompt, "do it");
            assert_eq!(
                task.agent_id.as_ref().map(|id| id.to_string()).as_deref(),
                Some("agent_7")
            );
            assert_eq!(task.user_id.as_deref(), Some("u1"));
            // REQUIRE_EDIT_CONFIRMATION: the sender is the one this task may ask.
            assert_eq!(
                waiting_person_of(&agents.chat_work, Some(&task.id))
                    .unwrap()
                    .unwrap()
                    .user_id
                    .as_deref(),
                Some("u1")
            );
        },
    );
}

/// The first column named `column` of what `sql` answers over the daemon's database.
fn named(root: &str, sql: &'static str, column: &'static str) -> Vec<String> {
    let db = sb_sqlite::Db::spawn().unwrap();
    let handle = db.open(&format!("{root}/daemon.db")).unwrap();
    db.with(&handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap()
        .iter()
        .filter_map(|row| Some(row.get(column)?.as_str()?.to_string_lossy()))
        .collect()
}

#[test]
fn calls_agent_registry_initialize_during_stage_boot() {
    let registries = Rc::new(Cell::new(0));
    let trackers = Rc::new(Cell::new(0));
    let (made_registry, made_tracker) = (registries.clone(), trackers.clone());
    let deps = MultiAgentDelegationStageDeps {
        create_agent_registry: Some(Box::new(move |db, handle| {
            made_registry.set(made_registry.get() + 1);
            Rc::new(AgentRegistry::new(db, handle))
        })),
        create_agent_budget_tracker: Some(Box::new(move |storage| {
            made_tracker.set(made_tracker.get() + 1);
            Rc::new(AgentBudgetTracker::new(storage))
        })),
        ..MultiAgentDelegationStageDeps::default()
    };
    staged(
        enabled,
        |_| {},
        deps,
        async move |_, agents| {
            assert_eq!((registries.get(), trackers.get()), (1, 1));
            // What `initialize()` of each leaves: the registry's table, the tracker's column.
            let tables = named(
                &agents.root,
                "SELECT name FROM sqlite_master WHERE type = 'table'",
                "name",
            );
            assert!(tables.iter().any(|t| t == "agents"), "{tables:?}");
            let columns = named(&agents.root, "PRAGMA table_info(budget_entries)", "name");
            assert!(columns.iter().any(|c| c == "agent_id"), "{columns:?}");
        },
    );
}

#[test]
fn hands_the_process_s_provider_router_to_the_agent_manager_n_2() {
    let handed: Rc<
        RefCell<Option<Rc<sb_kernel::agent_core::routing::provider_router::ProviderRouter>>>,
    > = Rc::default();
    let kept = handed.clone();
    let (deps, seen) = watching(|options| options.provider_router.clone());
    staged(
        enabled,
        move |params| {
            let router = Rc::new(
                sb_kernel::agent_core::routing::provider_router::ProviderRouter::new(
                    params.provider_manager.clone(),
                    sb_contracts::agent_core::routing::routing_types::RoutingPreset::Balanced,
                    Default::default(),
                ),
            );
            *kept.borrow_mut() = Some(router.clone());
            params.provider_router = Some(router);
        },
        deps,
        async move |_, _| {
            assert!(Rc::ptr_eq(
                seen.borrow().as_ref().unwrap().as_ref().unwrap(),
                handed.borrow().as_ref().unwrap()
            ));
        },
    );
}

#[test]
fn hands_the_task_checkpoint_store_to_the_agent_manager_whose_orchestrators_run_chat_tasks() {
    let handed: Rc<RefCell<Option<Rc<sb_records::checkpoint_store::TaskCheckpointStore>>>> =
        Rc::default();
    let kept = handed.clone();
    let (deps, seen) = watching(|options| options.task_checkpoint_store.clone());
    staged(
        enabled,
        move |params| {
            let store = Rc::new(sb_records::checkpoint_store::TaskCheckpointStore::new(
                params.memory_db.clone(),
                params.config.unity_project_path.clone(),
            ));
            *kept.borrow_mut() = Some(store.clone());
            params.task_checkpoint_store = Some(store);
        },
        deps,
        async move |_, _| {
            assert!(Rc::ptr_eq(
                seen.borrow().as_ref().unwrap().as_ref().unwrap(),
                handed.borrow().as_ref().unwrap()
            ));
        },
    );
}

#[test]
fn hands_streaming_enabled_to_the_agent_and_delegation_managers_n_3() {
    let delegation: Rc<RefCell<Option<Option<bool>>>> = Rc::default();
    let (mut deps, seen) = watching(|options| options.streaming_enabled);
    let kept = delegation.clone();
    deps.create_delegation_manager = Some(Box::new(move |options| {
        *kept.borrow_mut() = Some(options.streaming_enabled);
        DelegationManager::new(options)
    }));
    staged(
        |config, _| {
            with_delegation(config);
            config.streaming_enabled = false;
        },
        |_| {},
        deps,
        async move |_, _| {
            assert_eq!(*seen.borrow(), Some(Some(false)));
            assert_eq!(*delegation.borrow(), Some(Some(false)));
        },
    );
}

struct Index;

#[async_trait::async_trait(?Send)]
impl sb_contracts::rag::traits::IRAGPipeline for Index {
    async fn initialize(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_file(&self, _: &str, _: &str) -> Result<f64, AppError> {
        Ok(0.0)
    }
    async fn remove_file(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    async fn index_project(
        &self,
        _: &str,
        _: Option<sb_contracts::rag::traits::IndexProjectOptions>,
    ) -> Result<sb_contracts::rag::types::IndexingStats, AppError> {
        Err(AppError::new("not indexed here"))
    }
    async fn search(
        &self,
        _: &JsString,
        _: Option<sb_contracts::rag::types::SearchOptions>,
    ) -> Result<Vec<sb_contracts::rag::types::SearchResult>, AppError> {
        Ok(Vec::new())
    }
    fn format_context(
        &self,
        _: &[sb_contracts::rag::types::SearchResult],
        _: Option<&sb_contracts::rag::types::ContextBudget>,
    ) -> Result<JsString, AppError> {
        Ok(JsString::from(""))
    }
    fn get_stats(&self) -> Result<sb_contracts::rag::types::IndexingStats, AppError> {
        Err(AppError::new("not indexed here"))
    }
}

#[test]
fn hands_the_root_s_code_index_to_the_delegation_manager_whose_delegates_inject_its_context_66() {
    let index: Rc<dyn sb_contracts::rag::traits::IRAGPipeline> = Rc::new(Index);
    let seen: Rc<RefCell<Option<Rc<dyn sb_contracts::rag::traits::IRAGPipeline>>>> = Rc::default();
    let kept = seen.clone();
    let deps = MultiAgentDelegationStageDeps {
        create_delegation_manager: Some(Box::new(move |options| {
            kept.borrow_mut().clone_from(&options.rag_pipeline);
            DelegationManager::new(options)
        })),
        ..MultiAgentDelegationStageDeps::default()
    };
    let handed = index.clone();
    staged(
        |config, _| with_delegation(config),
        move |params| params.rag_pipeline = Some(handed),
        deps,
        async move |_, _| {
            assert!(Rc::ptr_eq(seen.borrow().as_ref().unwrap(), &index));
        },
    );
}

// ── per-agent memory embedder ──────────────────────────────────────────────

#[derive(Default)]
struct Embedder {
    asked: RefCell<Vec<Vec<JsString>>>,
}

impl EmbeddingIdentitySource for Embedder {
    fn identity_name(&self) -> Option<String> {
        Some("fake".to_owned())
    }
    fn identity_dimensions(&self) -> f64 {
        4.0
    }
    fn model_id(&self) -> Option<String> {
        Some("fake-embed".to_owned())
    }
}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "fake".to_owned()
    }
    fn dimensions(&self) -> f64 {
        4.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        let total_tokens = texts.len() as f64;
        let embeddings = texts.iter().map(|_| vec![0.5, -0.5, 0.25, -0.25]).collect();
        self.asked.borrow_mut().push(texts);
        Ok(EmbeddingBatch {
            embeddings,
            usage: EmbeddingUsage {
                total_tokens,
                prompt_tokens: None,
            },
            model: None,
            dimensions: None,
        })
    }
}

/// The `memoryConfig` the agent manager was handed.
fn memory_config_for(
    embedder: Option<Rc<dyn BootEmbedder>>,
    case: impl AsyncFnOnce(MemoryConfig) + 'static,
) {
    let (deps, seen) = watching(|options| {
        let memory = &options.memory_config;
        MemoryConfig {
            dimensions: memory.dimensions,
            db_base_path: memory.db_base_path.clone(),
            embedding: memory.embedding.clone(),
        }
    });
    staged(
        enabled,
        move |params| params.cached_embedding_provider = embedder,
        deps,
        async move |_, _| {
            let memory = seen.borrow_mut().take().unwrap();
            case(memory).await;
        },
    );
}

#[test]
fn hands_agent_memories_the_root_memory_s_embedder_its_size_both_forms_and_its_provenance_id() {
    // Agent memories were opened with no provider, so they only held hash-fallback vectors.
    let embedder: Rc<Embedder> = Rc::default();
    let handed: Rc<dyn BootEmbedder> = embedder.clone();
    memory_config_for(Some(handed), async move |memory| {
        assert_eq!(memory.dimensions, 384.0);
        let embedding = memory.embedding.unwrap();
        assert_eq!(embedding.dimensions, 4.0);
        assert_eq!(
            embedding.embedding_provider_id.as_deref(),
            Some("fake:fake-embed:4d")
        );
        let one = embedding.embedding_provider.unwrap()("one".into())
            .await
            .unwrap();
        assert_eq!(one, [0.5, -0.5, 0.25, -0.25]);
        let many = embedding.embedding_provider_batch.unwrap()(vec!["a".into(), "b".into()])
            .await
            .unwrap();
        assert_eq!(many.len(), 2);
        let asked = embedder.asked.borrow();
        assert!(asked.contains(&vec![JsString::from("one")]));
        assert!(asked.contains(&vec![JsString::from("a"), JsString::from("b")]));
    });
}

#[test]
fn without_an_embedding_provider_agent_memories_stay_as_they_were_no_embedder_configured_size() {
    memory_config_for(None, async |memory| {
        assert_eq!(memory.dimensions, 384.0);
        assert!(memory.embedding.is_none());
    });
}

// ── the root orchestrator's delegations ────────────────────────────────────

/// A delegation manager that records who each request was booked under.
#[derive(Default)]
struct Delegations(RefCell<Vec<AgentId>>);

impl Delegator for Delegations {
    fn delegate(
        self: Rc<Self>,
        request: DelegationRequest,
    ) -> sb_contracts::LocalFuture<'static, Result<DelegationResult, AppError>> {
        self.0.borrow_mut().push(request.parent_agent_id);
        Box::pin(std::future::ready(Ok(DelegationResult {
            content: "ok".into(),
            worker_result: None,
            metadata: DelegationResultMetadata {
                model: "none".to_owned(),
                tier: ModelTier::Cheap,
                cost_usd: 0.0,
                duration_ms: 0.0,
                tools_used: Vec::new(),
                escalated: false,
                escalated_from: None,
                commit: None,
            },
        })))
    }
}

/// One boot of the stage: the parent id of each chat's delegation, and the cap of the first.
async fn parents(chats: &[&str]) -> (HashMap<String, AgentId>, Option<f64>) {
    let requests: Rc<Delegations> = Rc::default();
    let cap: Rc<RefCell<Option<AgentBudgetCap>>> = Rc::default();
    let (recording, kept) = (requests.clone(), cap.clone());
    let deps = MultiAgentDelegationStageDeps {
        create_delegation_manager: Some(Box::new(move |options| {
            kept.borrow_mut().clone_from(&options.get_agent_budget_cap);
            DelegationManager::new(options)
        })),
        create_delegation_tools: Some(Rc::new(
            move |types, _, parent: &DelegationParent, depth, max| {
                let delegator: Rc<dyn Delegator> = recording.clone();
                create_delegation_tools(types, &delegator, parent, depth, max)
                    .into_iter()
                    .map(|tool| tool as Rc<dyn sb_contracts::agents::tools::tool_interface::ITool>)
                    .collect()
            },
        )),
        ..MultiAgentDelegationStageDeps::default()
    };
    let (agents, params) = params(|config, _| with_delegation(config));
    let result = initialize_multi_agent_delegation_stage(params, &deps)
        .await
        .unwrap();
    let tool = agents
        .orchestrator
        .added
        .borrow()
        .iter()
        .find(|tool| tool.name() == "delegate_code_review")
        .cloned()
        .unwrap();
    let mut seen = HashMap::new();
    let mut first = None;
    for chat in chats {
        let input = parsed(r#"{"task":"review OrchardLedger.cs"}"#);
        let asked: ToolContext = ToolContext {
            chat_id: Some((*chat).to_owned()),
            ..context(&agents.root)
        };
        let _: ToolExecutionResult = tool
            .execute(input.as_object().unwrap().clone(), asked)
            .await
            .unwrap();
        let parent = requests.0.borrow().last().unwrap().clone();
        first.get_or_insert_with(|| parent.clone());
        seen.insert((*chat).to_owned(), parent);
    }
    let cap = cap.borrow().as_ref().unwrap()(&first.unwrap()).unwrap();
    close(&result, agents).await;
    (seen, cap)
}

#[test]
fn books_each_chat_s_delegations_under_one_parent_id_that_survives_a_restart_under_the_default_agent_cap()
 {
    run(async {
        let (first, cap) = parents(&["chat-A", "chat-B"]).await;
        let (restarted, _) = parents(&["chat-A"]).await;
        assert_eq!(restarted["chat-A"], first["chat-A"]);
        // Each chat has its own concurrency pool and cap instead of one shared, uncapped one.
        assert_ne!(first["chat-B"], first["chat-A"]);
        assert_eq!(cap, Some(5.0));
    });
}

#[test]
fn a_cap_that_cannot_be_read_is_an_error_not_a_parent_without_a_cap() {
    let cap: Rc<RefCell<Option<AgentBudgetCap>>> = Rc::default();
    let kept = cap.clone();
    let deps = MultiAgentDelegationStageDeps {
        create_delegation_manager: Some(Box::new(move |options| {
            kept.borrow_mut().clone_from(&options.get_agent_budget_cap);
            DelegationManager::new(options)
        })),
        ..MultiAgentDelegationStageDeps::default()
    };
    staged(
        |config, _| with_delegation(config),
        |_| {},
        deps,
        async move |_, agents| {
            let cap = cap.borrow_mut().take().unwrap();
            assert_eq!(cap("agent_unknown").unwrap(), None);
            let db = sb_sqlite::Db::spawn().unwrap();
            let handle = db.open(&format!("{}/daemon.db", agents.root)).unwrap();
            db.with(&handle, |c| Ok(c.execute_batch("DROP TABLE agents")?))
                .unwrap();
            let error = cap("agent_unknown").unwrap_err();
            assert_eq!(error.message, "no such table: agents");
        },
    );
}

#[test]
fn an_agent_gets_the_delegation_tools_of_the_given_creator() {
    let made: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let seen = made.clone();
    let deps = MultiAgentDelegationStageDeps {
        create_delegation_tools: Some(Rc::new(move |_, _, parent: &DelegationParent, _, _| {
            seen.borrow_mut().push(match parent {
                DelegationParent::Id(id) => Some(id.clone()),
                DelegationParent::PerCall(_) => None,
            });
            Vec::new()
        })),
        ..MultiAgentDelegationStageDeps::default()
    };
    staged(
        |config, _| with_delegation(config),
        |params| params.create_agent_orchestrator = Rc::new(|_| Ok(Rc::new(Live))),
        deps,
        async move |result, _| {
            // The root orchestrator's tools, booked per chat.
            assert_eq!(*made.borrow(), [None]);
            let manager = result.agent_manager.clone().unwrap();
            let message = IncomingMessage {
                channel_type: ChannelType::Cli,
                chat_id: "c1".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "u1".to_owned(),
                text: "do it".into(),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: 0.0,
            };
            manager.clone().route_message(message).await.unwrap();
            let agent = manager.get_all_agents().unwrap()[0].id.to_string();
            assert_eq!(*made.borrow(), [None, Some(agent)]);
        },
    );
}

// ── memory consolidation ───────────────────────────────────────────────────

/// A memory with what the engine reads, or without it for one that is no `AgentDBAdapter`.
struct Memory(Option<ConsolidationInternals>);

impl ConsolidationMemory for Memory {
    fn consolidation_internals(&self) -> Option<ConsolidationInternals> {
        self.0.as_ref().map(|i| ConsolidationInternals {
            sqlite_db: i.sqlite_db.clone(),
            entries: i.entries.clone(),
            hnsw_store: i.hnsw_store.clone(),
            hnsw_write_mutex: i.hnsw_write_mutex.clone(),
            text_index: i.text_index.clone(),
        })
    }
}

/// What an initialized AgentDB memory under `root` hands the engine.
async fn internals(root: &str) -> (AgentDbMemory, ConsolidationInternals) {
    let mut config = default_memory_config();
    config.db_path = format!("{root}/agentdb");
    config.dimensions = 8.0;
    config.quantization_type = QuantizationType::None;
    config.enable_auto_tiering = false;
    let memory = AgentDbMemory::new(config, sb_sqlite::Db::spawn().unwrap());
    memory.initialize().await.unwrap();
    let internals = memory.get_consolidation_internals();
    (memory, internals)
}

struct FakeEngine(Rc<Cycles>);

struct Cycles;

impl ConsolidationEngine for Cycles {
    fn run_cycle(
        &self,
        _: sb_rt::AbortSignal,
    ) -> sb_contracts::LocalFuture<'static, Result<ConsolidationCycle, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("no cycle here"))))
    }
}

impl DaemonConsolidation for FakeEngine {
    fn get_stats(&self) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn preview(&self) -> sb_contracts::LocalFuture<'static, Result<Object, AppError>> {
        Box::pin(std::future::ready(Ok(Object::new())))
    }
    fn run_cycle(&self) -> sb_contracts::LocalFuture<'static, Result<Value, AppError>> {
        Box::pin(std::future::ready(Ok(Value::Null)))
    }
    fn undo(&self, _: sb_js::JsString) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

impl StageConsolidation for FakeEngine {
    fn find_histogram_merges(&self) -> Result<Vec<String>, AppError> {
        Ok(Vec::new())
    }
    fn cycles(self: Rc<Self>) -> Rc<dyn ConsolidationEngine> {
        self.0.clone()
    }
}

#[derive(Default)]
struct Loop(RefCell<Vec<(Rc<dyn ConsolidationEngine>, f64)>>);

impl ConsolidationLoop for Loop {
    fn set_consolidation_engine(&self, engine: Rc<dyn ConsolidationEngine>, idle_minutes: f64) {
        self.0.borrow_mut().push((engine, idle_minutes));
    }
}

/// The parameters of the consolidation stage under `root`, enabled, over `memory`.
fn consolidation_params(
    root: &str,
    memory: Option<Memory>,
    providers: &providers::Providers,
    heartbeat: Rc<Loop>,
    configure: impl FnOnce(&mut Config),
) -> MemoryConsolidationParams {
    let mut config = agents::agents_config(root);
    config.memory.consolidation.enabled = true;
    configure(&mut config);
    let storage = agents::daemon_storage(root);
    let daemon_context = agents::daemon_context(&storage, &config);
    MemoryConsolidationParams {
        config: Rc::new(config),
        logger: stage::logger(root),
        memory_manager: memory.map(|m| Rc::new(m) as Rc<dyn ConsolidationMemory>),
        db: sb_sqlite::Db::spawn().unwrap(),
        cached_embedding_provider: None,
        provider_manager: providers.manager.clone(),
        learning_event_bus: None,
        heartbeat_loop: heartbeat,
        daemon_context,
        tier_router: None,
        on_degraded: None,
        env: Default::default(),
    }
}

/// An engine factory that keeps what it was given.
fn engine_factory(
    seen: Rc<RefCell<Option<ConsolidationEngineOptions>>>,
    cycles: Rc<Cycles>,
) -> MemoryConsolidationStageDeps {
    MemoryConsolidationStageDeps {
        create_memory_consolidation_engine: Some(Box::new(move |options| {
            *seen.borrow_mut() = Some(options);
            Ok(Rc::new(FakeEngine(cycles.clone())) as Rc<dyn StageConsolidation>)
        })),
    }
}

/// Runs `case` with a fresh root, one provider seat and a loop.
fn consolidating(
    seats: &'static [&'static str],
    case: impl AsyncFnOnce(String, providers::Providers, Rc<Loop>) + 'static,
) {
    run(async move {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, seats);
        case(root, providers, Rc::default()).await;
    });
}

#[test]
fn returns_empty_object_when_consolidation_is_disabled_in_config() {
    consolidating(&["kimi"], async |root, providers, heartbeat| {
        let params =
            consolidation_params(&root, Some(Memory(None)), &providers, heartbeat, |config| {
                config.memory.consolidation.enabled = false
            });
        let result =
            initialize_memory_consolidation_stage(params, &MemoryConsolidationStageDeps::default())
                .await;
        assert!(result.consolidation_engine.is_none());
    });
}

#[test]
fn returns_empty_object_when_no_memory_manager() {
    consolidating(&["kimi"], async |root, providers, heartbeat| {
        let params = consolidation_params(&root, None, &providers, heartbeat, |_| {});
        let result =
            initialize_memory_consolidation_stage(params, &MemoryConsolidationStageDeps::default())
                .await;
        assert!(result.consolidation_engine.is_none());
    });
}

#[test]
fn returns_empty_object_when_memory_manager_is_not_an_agent_dbadapter() {
    consolidating(&["kimi"], async |root, providers, heartbeat| {
        let params = consolidation_params(
            &root,
            Some(Memory(None)),
            &providers,
            heartbeat.clone(),
            |_| {},
        );
        let result =
            initialize_memory_consolidation_stage(params, &MemoryConsolidationStageDeps::default())
                .await;
        assert!(result.consolidation_engine.is_none());
        assert!(heartbeat.0.borrow().is_empty());
    });
}

#[test]
fn uses_the_factory_from_deps_create_memory_consolidation_engine_when_provided() {
    consolidating(&["kimi"], async |root, providers, heartbeat| {
        let (memory, internals) = internals(&root).await;
        let params = consolidation_params(
            &root,
            Some(Memory(Some(internals))),
            &providers,
            heartbeat.clone(),
            |_| {},
        );
        let cycles = Rc::new(Cycles);
        let deps = engine_factory(Rc::default(), cycles.clone());
        let result = initialize_memory_consolidation_stage(params, &deps).await;
        assert!(result.consolidation_engine.is_some());
        {
            let set = heartbeat.0.borrow();
            assert_eq!(set.len(), 1);
            let expected: Rc<dyn ConsolidationEngine> = cycles;
            assert!(std::ptr::addr_eq(
                Rc::as_ptr(&set[0].0),
                Rc::as_ptr(&expected)
            ));
            assert_eq!(set[0].1, 30.0);
        }
        memory.shutdown().await.unwrap();
    });
}

#[test]
fn hands_the_engine_the_memory_s_hnsw_write_mutex_so_phase_3_serializes_against_store_entry_audited_2026_09_02()
 {
    consolidating(&["kimi"], async |root, providers, heartbeat| {
        let (memory, internals) = internals(&root).await;
        let mutex = internals.hnsw_write_mutex.clone();
        let params = consolidation_params(
            &root,
            Some(Memory(Some(internals))),
            &providers,
            heartbeat,
            |_| {},
        );
        let seen: Rc<RefCell<Option<ConsolidationEngineOptions>>> = Rc::default();
        let deps = engine_factory(seen.clone(), Rc::new(Cycles));
        initialize_memory_consolidation_stage(params, &deps).await;
        let options = seen.borrow_mut().take().unwrap();
        assert!(Rc::ptr_eq(
            options.hnsw_write_mutex.as_ref().unwrap(),
            &mutex
        ));
        memory.shutdown().await.unwrap();
    });
}

/// The summarizer the stage gives the engine.
async fn summarizer_for(
    root: &str,
    providers: &providers::Providers,
    tier_router: Option<Rc<TierRouter>>,
    model_tier: &'static str,
) -> (AgentDbMemory, SummarizeFn) {
    let (memory, internals) = internals(root).await;
    let mut params = consolidation_params(
        root,
        Some(Memory(Some(internals))),
        providers,
        Rc::default(),
        |config| config.memory.consolidation.model_tier = model_tier.to_owned(),
    );
    params.tier_router = tier_router;
    let seen: Rc<RefCell<Option<ConsolidationEngineOptions>>> = Rc::default();
    let deps = engine_factory(seen.clone(), Rc::new(Cycles));
    initialize_memory_consolidation_stage(params, &deps).await;
    let options = seen.borrow_mut().take().unwrap();
    (memory, options.summarize_with_llm)
}

/// The cost ledger, keeping what was booked.
#[derive(Default)]
struct Booked(RefCell<Vec<(f64, BudgetSource, CostMetadata)>>);

impl CostBook for Booked {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        metadata: CostMetadata,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push((amount, source, metadata));
        Ok(())
    }
}

#[test]
fn prices_each_summary_and_books_it_as_daemon_spend_instead_of_reporting_0() {
    consolidating(&["deepseek"], async |root, providers, _| {
        // The real process ledger.
        let metrics = Rc::new(MetricsCollector::new());
        let limiter = Rc::new(RateLimiter::new(Default::default(), None).unwrap());
        let booked: Rc<Booked> = Rc::default();
        install_provider_usage_ledger(Some(create_provider_usage_ledger(
            ProviderUsageLedgerDeps {
                metrics: Some(metrics.clone()),
                rate_limiter: Some(limiter.clone()),
                budget: Some(booked.clone()),
            },
        )));
        providers.wire.usage.set(Some((200_000, 50_000)));
        let (memory, summarize) = summarizer_for(&root, &providers, None, "cheap").await;
        let result = summarize(vec!["a".into(), "b".into()]).await.unwrap();
        install_provider_usage_ledger(None);

        // deepseek: $0.14 in / $0.28 out per 1M tokens.
        let expected = (200_000.0 * 0.14 + 50_000.0 * 0.28) / 1_000_000.0;
        assert!((result.cost - expected).abs() < 1e-10, "{}", result.cost);
        assert_eq!(result.model, "deepseek-chat");
        // Once each: metrics, the rate limiter's daily total, the cost ledger.
        let total = metrics.get_snapshot(None).total_tokens;
        assert_eq!((total.input, total.output), (200_000.0, 50_000.0));
        assert_eq!(limiter.get_snapshot().tokens_today, 250_000.0);
        {
            let booked = booked.0.borrow();
            assert_eq!(booked.len(), 1);
            let (amount, source, metadata) = &booked[0];
            assert!((amount - result.cost).abs() < 1e-10);
            assert_eq!(*source, BudgetSource::Daemon);
            assert_eq!(metadata.model.as_deref(), Some("deepseek-chat"));
            assert_eq!(metadata.tokens_in, Some(200_000.0));
            assert_eq!(metadata.tokens_out, Some(50_000.0));
            assert_eq!(
                metadata.trigger_name.as_deref(),
                Some("memory-consolidation")
            );
        }
        memory.shutdown().await.unwrap();
    });
}

#[test]
fn summarizes_on_the_provider_memory_consolidation_model_tier_names_in_the_tier_map() {
    consolidating(&["deepseek"], async |root, providers, _| {
        let tiers = [
            (ModelTier::Local, "ollama:llama3".to_owned()),
            (ModelTier::Cheap, "deepseek:deepseek-chat".to_owned()),
        ];
        let router = Rc::new(TierRouter::new(&tiers, None).unwrap());
        let (memory, summarize) = summarizer_for(&root, &providers, Some(router), "local").await;
        let result = summarize(vec!["a".into(), "b".into()]).await.unwrap();

        // One request, to the tier's provider and model; none to the default.
        {
            let asked = providers.wire.asked.borrow();
            assert_eq!(asked.len(), 1, "{asked:?}");
            assert!(asked[0].contains("11434"), "{asked:?}");
            assert_eq!(*providers.wire.models.borrow(), ["llama3"]);
            assert_eq!(result.summary, JsString::from("done"));
        }
        memory.shutdown().await.unwrap();
    });
}

// ── deployment ─────────────────────────────────────────────────────────────

/// A readiness checker that records what it is asked.
#[derive(Default)]
struct Checker {
    validated: RefCell<Vec<String>>,
    /// Only this script can run.
    runnable: Option<&'static str>,
}

impl DaemonReadiness for Checker {
    fn check_readiness(
        &self,
        _: bool,
    ) -> sb_contracts::LocalFuture<'static, Result<ReadinessResult, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("not checked here"))))
    }
}

impl ReadinessSource for Checker {
    fn check_readiness(
        &self,
        _: bool,
    ) -> sb_contracts::LocalFuture<'static, Result<ReadinessResult, DeployError>> {
        Box::pin(std::future::ready(Ok(ready())))
    }
    fn invalidate_cache(&self) {}
}

impl DeploymentReadinessCheckerContract for Checker {
    fn validate_script_path(&self, script_path: &str) -> Result<(), AppError> {
        self.validated.borrow_mut().push(script_path.to_owned());
        match self.runnable {
            Some(runnable) if runnable != script_path => Err(AppError::new(format!(
                "Script not found or not executable: \"{script_path}\""
            ))),
            _ => Ok(()),
        }
    }
    fn source(self: Rc<Self>) -> Rc<dyn ReadinessSource> {
        self
    }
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

#[derive(Default)]
struct DeployHooks {
    trigger: RefCell<Option<Rc<dyn LoopDeployTrigger>>>,
}

impl DeployLoop for DeployHooks {
    fn set_deploy_trigger(&self, trigger: Rc<dyn LoopDeployTrigger>) {
        *self.trigger.borrow_mut() = Some(trigger);
    }
    fn on_task_settled(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
}

struct Deployment {
    root: String,
    params: DeploymentParams,
    registry: Rc<TriggerRegistry>,
    hooks: Rc<DeployHooks>,
    task_manager: Rc<TaskManager>,
    daemon_context: Rc<RefCell<sb_web::daemon::daemon_cli::DaemonContext>>,
    logger: &'static sb_log::logger::Logger,
}

/// The deployment stage's parameters under `dir`, enabled.
fn deployment(dir: &TempDir, configure: impl FnOnce(&mut Config)) -> Deployment {
    let root = resolved(dir);
    let mut config = agents::agents_config(&root);
    config.deployment.enabled = true;
    config.daemon.backoff.failure_threshold = 3.0;
    config.daemon.backoff.base_cooldown_ms = 10_000.0;
    config.daemon.backoff.max_cooldown_ms = 300_000.0;
    configure(&mut config);
    let storage = agents::daemon_storage(&root);
    let daemon_context = agents::daemon_context(&storage, &config);
    let registry = Rc::new(TriggerRegistry::new());
    let hooks: Rc<DeployHooks> = Rc::default();
    let tasks = Rc::new(TaskStorage::new(
        sb_sqlite::Db::spawn().unwrap(),
        format!("{root}/tasks.db"),
    ));
    tasks.initialize().unwrap();
    let task_manager = TaskManager::new(tasks, Rc::new(agents::Enqueued::default()), None);
    let logger = stage::logger(&root);
    let params = DeploymentParams {
        config: Rc::new(config),
        logger,
        daemon_storage: storage.clone(),
        approval_queue: Rc::new(ApprovalQueue::new(storage, 30.0, None)),
        trigger_registry: registry.clone(),
        heartbeat_loop: hooks.clone(),
        daemon_event_bus: sb_contracts::core::event_bus::typed_event_bus(),
        task_manager: task_manager.clone(),
        daemon_context: daemon_context.clone(),
        host: Rc::new(sb_proc::host::SystemHost::default()),
        env: Default::default(),
    };
    Deployment {
        root,
        params,
        registry,
        hooks,
        task_manager,
        daemon_context,
        logger,
    }
}

/// A trigger a factory made, over `checker`.
fn made_trigger(
    checker: Rc<dyn ReadinessSource>,
    queue: Rc<ApprovalQueue>,
    breaker: Rc<CircuitBreaker>,
    runner: Rc<dyn DeploymentRunner>,
    config: DeploymentConfig,
) -> DeployTrigger {
    DeployTrigger::new(checker, queue, breaker, runner, config, Rc::new(Quiet))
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
fn returns_empty_object_when_deployment_enabled_is_false() {
    run(async {
        let dir = TempDir::new().unwrap();
        let d = deployment(&dir, |config| config.deployment.enabled = false);
        let result = initialize_deployment_stage(d.params, &DeploymentStageDeps::default()).await;
        assert!(result.deployment_executor.is_none());
        assert!(result.readiness_checker.is_none());
        assert!(result.deploy_trigger.is_none());
    });
}

#[test]
fn returns_deployment_executor_and_readiness_checker_from_deps_factories() {
    run(async {
        let dir = TempDir::new().unwrap();
        let d = deployment(&dir, |_| {});
        let checker: Rc<Checker> = Rc::default();
        let executor: Rc<RefCell<Option<Rc<DeploymentExecutor>>>> = Rc::default();
        let trigger: Rc<RefCell<Option<DeployTrigger>>> = Rc::default();
        let (made_executor, made, root) = (executor.clone(), trigger.clone(), d.root.clone());
        let handed = checker.clone();
        let deps = DeploymentStageDeps {
            create_readiness_checker: Some(Box::new(move |_, _| Ok(handed.clone()))),
            create_deployment_executor: Some(Box::new(move |config, _, db, handle, options| {
                let executor = Rc::new(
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
                *made_executor.borrow_mut() = Some(executor.clone());
                Ok(executor)
            })),
            create_deploy_trigger: Some(Box::new(move |source, queue, breaker, runner, config| {
                let trigger = made_trigger(source, queue, breaker, runner, config);
                *made.borrow_mut() = Some(trigger.clone());
                trigger
            })),
            register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
            ..DeploymentStageDeps::default()
        };
        let result = initialize_deployment_stage(d.params, &deps).await;

        assert!(Rc::ptr_eq(
            result.deployment_executor.as_ref().unwrap(),
            executor.borrow().as_ref().unwrap()
        ));
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(result.readiness_checker.as_ref().unwrap()),
            Rc::as_ptr(&checker)
        ));
        // The factory's trigger: readiness set on it is seen through the returned one.
        let returned = result.deploy_trigger.unwrap();
        assert!(!returned.should_fire(sb_rt::date_now()).unwrap());
        trigger
            .borrow()
            .as_ref()
            .unwrap()
            .set_cached_readiness(Some(ready()));
        assert!(returned.should_fire(sb_rt::date_now()).unwrap());
    });
}

#[test]
fn registers_the_deploy_trigger_and_wires_heartbeat_hooks() {
    run(async {
        let dir = TempDir::new().unwrap();
        let d = deployment(&dir, |_| {});
        let made: Rc<RefCell<Option<DeployTrigger>>> = Rc::default();
        let kept = made.clone();
        let deps = DeploymentStageDeps {
            create_readiness_checker: Some(Box::new(|_, _| Ok(Rc::new(Checker::default())))),
            create_deploy_trigger: Some(Box::new(move |source, queue, breaker, runner, config| {
                let trigger = made_trigger(source, queue, breaker, runner, config);
                *kept.borrow_mut() = Some(trigger.clone());
                trigger
            })),
            register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
            ..DeploymentStageDeps::default()
        };
        initialize_deployment_stage(d.params, &deps).await;

        assert_eq!(d.registry.count(), 1);
        let trigger = made.borrow().clone().unwrap();
        trigger.set_cached_readiness(Some(ready()));
        let name = trigger.metadata().name;
        let registered = d.registry.get_by_name(&name).unwrap();
        assert!(registered.should_fire(sb_rt::date_now()).unwrap());
        // The heartbeat loop was given the same trigger: its check reaches this one's source.
        trigger.set_cached_readiness(None);
        let hooked = d.hooks.trigger.borrow().clone().unwrap();
        assert!(hooked.trigger_readiness_check().await.unwrap().ready);
        assert!(trigger.should_fire(sb_rt::date_now()).unwrap());
        assert_eq!(d.task_manager.listener_count("task:completed"), 1);
        assert_eq!(d.task_manager.listener_count("task:failed"), 1);
    });
}

#[test]
fn returns_empty_object_gracefully_when_factory_throws() {
    run(async {
        let dir = TempDir::new().unwrap();
        let d = deployment(&dir, |_| {});
        let deps = DeploymentStageDeps {
            create_readiness_checker: Some(Box::new(|_, _| Err(AppError::new("disk full")))),
            ..DeploymentStageDeps::default()
        };
        let result = initialize_deployment_stage(d.params, &deps).await;
        assert!(result.deployment_executor.is_none());
        assert!(result.readiness_checker.is_none());
        assert!(result.deploy_trigger.is_none());
        assert_eq!(d.registry.count(), 0);
    });
}

#[test]
fn deploy_status_reads_the_breaker_the_trigger_trips_not_a_constant_closed() {
    run(async {
        let dir = TempDir::new().unwrap();
        let d = deployment(&dir, |_| {});
        let breaker = Rc::new(CircuitBreaker::new(1.0, 60_000.0, 60_000.0));
        let handed = breaker.clone();
        let deps = DeploymentStageDeps {
            create_readiness_checker: Some(Box::new(|_, _| Ok(Rc::new(Checker::default())))),
            create_deploy_circuit_breaker: Some(Box::new(move |_, _, _| handed.clone())),
            register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
            ..DeploymentStageDeps::default()
        };
        let result = initialize_deployment_stage(d.params, &deps).await;
        let executor = result.deployment_executor.unwrap();
        let state = || executor.get_stats(None).unwrap().circuit_breaker_state;
        assert_eq!(state(), CircuitState::Closed);

        breaker.record_failure();

        assert_eq!(state(), CircuitState::Open);
        assert!(Rc::ptr_eq(
            d.daemon_context
                .borrow()
                .deployment_executor
                .as_ref()
                .unwrap(),
            &executor
        ));
    });
}

#[test]
fn checks_the_post_verify_and_rollback_scripts_too_and_says_why_each_cannot_run() {
    run(async {
        let dir = TempDir::new().unwrap();
        let d = deployment(&dir, |config| {
            config.deployment.script_path = Some("scripts/deploy.sh".to_owned());
            config.deployment.post_script_path = Some("scripts/verify.sh".to_owned());
            config.deployment.rollback_script_path = Some("scripts/rollback.sh".to_owned());
        });
        let checker = Rc::new(Checker {
            runnable: Some("scripts/deploy.sh"),
            ..Checker::default()
        });
        let handed = checker.clone();
        let deps = DeploymentStageDeps {
            create_readiness_checker: Some(Box::new(move |_, _| Ok(handed.clone()))),
            register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
            ..DeploymentStageDeps::default()
        };
        initialize_deployment_stage(d.params, &deps).await;

        // A rollback runs only after a failure: an unrunnable one was found then.
        assert_eq!(
            *checker.validated.borrow(),
            [
                "scripts/deploy.sh",
                "scripts/verify.sh",
                "scripts/rollback.sh"
            ]
        );
        let warned: Vec<String> = d
            .logger
            .ring_buffer()
            .into_iter()
            .filter(|e| {
                e.message
                    .to_string_lossy()
                    .starts_with("Deployment script path validation failed at startup")
            })
            .map(|e| sb_js::json::stringify(&Value::Object(e.meta.unwrap_or_default())).unwrap())
            .collect();
        let line = |setting: &str, script: &str| {
            format!(
                r#"{{"setting":"{setting}","scriptPath":"{script}","reason":"Script not found or not executable: \"{script}\""}}"#
            )
        };
        assert_eq!(
            warned,
            [
                line("DEPLOY_POST_SCRIPT_PATH", "scripts/verify.sh"),
                line("DEPLOY_ROLLBACK_SCRIPT_PATH", "scripts/rollback.sh"),
            ]
        );
    });
}
