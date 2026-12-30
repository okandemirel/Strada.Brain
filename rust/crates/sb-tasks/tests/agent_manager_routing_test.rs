//! `agents/multi/agent-manager-routing.test.ts`: a chat turn run by the agent manager reaches
//! the shared provider router, and `/routing info` shows it.

// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used)]

mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::WorkerToolMetadata;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::multi::agent_types::AgentConfig;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::CommandGate;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::{
    AgentManager, AgentManagerOptions, MemoryConfig, SharedOrchestratorDeps, ToolRegistryLike,
    agent_orchestrator_factory,
};
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::tasks::chat_work_store::chat_work_store;
use sb_tasks::tasks::command_handler::{CommandHandler, CommandHandlerDeps, CommandHandlerOptions};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;
use sb_turn::agents::orchestrator_write_gate::ChatWork;

use support::{Stores, js, run};

struct Provider {
    name: &'static str,
    calls: Cell<u32>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.name.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            tool_calling: true,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        self.calls.set(self.calls.get() + 1);
        Ok(ProviderResponse {
            text: js("hello"),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

struct Providers {
    kimi: Rc<Provider>,
    qwen: Rc<Provider>,
}

impl PickedProviders for Providers {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("kimi".to_owned()),
            model: Some("kimi-model".to_owned()),
            selection_mode: None,
        }))
    }
}

impl EngineProviderManager for Providers {}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.kimi.clone())
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(match name {
            "kimi" => Some(self.kimi.clone()),
            "qwen" => Some(self.qwen.clone()),
            _ => None,
        })
    }
}

struct Listed;

impl ProviderManagerRef for Listed {
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        let row = |name: &str, label: &str| AvailableProvider {
            name: name.to_owned(),
            label: label.to_owned(),
            default_model: format!("{name}-model"),
            ..AvailableProvider::default()
        };
        Ok(vec![row("kimi", "Kimi"), row("qwen", "Qwen")])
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

struct Events;

impl sb_rt::Emit<LearningEvent> for Events {
    fn emit(&self, _: &LearningEvent) {}
}

#[derive(Default)]
struct Said(RefCell<Vec<String>>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for Said {
    async fn send_text(&self, _: &str, text: &JsString) -> Result<(), AppError> {
        self.0.borrow_mut().push(text.to_string_lossy());
        Ok(())
    }

    async fn send_markdown(
        &self,
        _: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.borrow_mut().push(markdown.to_string_lossy());
        Ok(())
    }
}

impl Channel for Said {}

#[test]
fn a_turn_followed_by_routing_info_lists_the_routing_decision_and_the_runtime_execution() {
    run(async {
        let stores = Stores::new();
        sb_log::logger::create_logger_with_console(
            "debug",
            &stores.dir.join("log"),
            Box::new(std::io::sink()),
        )
        .unwrap();
        let base = stores.dir.path().to_owned();
        let storage = Rc::new(
            DaemonStorage::new(stores.db.clone(), stores.dir.join("daemon.db"))
                .with_strada_home(stores.dir.join("home")),
        );
        storage.initialize().unwrap();
        let tracker = Rc::new(AgentBudgetTracker::new(storage));
        tracker.initialize().unwrap();
        let registry_db = sb_sqlite::Db::spawn().unwrap();
        let handle = registry_db.open(":memory:").unwrap();
        let registry = Rc::new(AgentRegistry::new(registry_db, handle));
        registry.initialize().unwrap();

        let providers = Rc::new(Providers {
            kimi: Rc::new(Provider {
                name: "kimi",
                calls: Cell::new(0),
            }),
            qwen: Rc::new(Provider {
                name: "qwen",
                calls: Cell::new(0),
            }),
        });
        let router = Rc::new(ProviderRouter::new(
            Rc::new(Listed),
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        ));
        let said: Rc<Said> = Rc::default();
        let manager = AgentManager::new(AgentManagerOptions {
            authorized_paths_store: None,
            framework_prompt_generator: None,
            config: AgentConfig {
                enabled: true,
                default_budget_usd: 5.0,
                max_concurrent: 4.0,
                idle_timeout_ms: 60_000.0,
                max_memory_entries: 1000.0,
            },
            registry,
            budget_tracker: tracker,
            event_bus: Rc::new(Events),
            provider_manager: providers.clone(),
            tool_registry: Rc::new(NoTools),
            channel: said.clone(),
            project_path: format!("{base}/project"),
            read_only: true,
            require_confirmation: true,
            rag_pipeline: None,
            default_language: None,
            stream_initial_timeout_ms: None,
            stream_stall_timeout_ms: None,
            streaming_enabled: None,
            strada_deps: StradaDepsStatus {
                core_installed: true,
                ..Default::default()
            },
            strada_config: None,
            goal_decomposer: None,
            get_identity_state: None,
            re_retrieval_config: None,
            embedding_provider: None,
            memory_config: MemoryConfig {
                dimensions: 8.0,
                db_base_path: base.clone(),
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
            provider_router: Some(router.clone()),
            shared_orchestrator_deps: SharedOrchestratorDeps::default(),
            task_checkpoint_store: None::<Rc<TaskCheckpointStore>>,
            env: Default::default(),
            provider_health: ProviderHealthRegistry::new(Default::default(), Default::default()),
            memory_db: sb_sqlite::Db::spawn().unwrap(),
            create_orchestrator: agent_orchestrator_factory(),
        });

        manager
            .clone()
            .route_message(IncomingMessage {
                channel_type: ChannelType::Cli,
                chat_id: "cli-local".to_owned(),
                conversation_id: None,
                monitor_scope: None,
                user_id: "cli-user".to_owned(),
                text: js("Say hello in one word."),
                attachments: None,
                reply_to: None,
                reply_token: None,
                timestamp: sb_rt::date_now(),
            })
            .await
            .unwrap();
        assert!(providers.kimi.calls.get() + providers.qwen.calls.get() > 0);

        let (tasks, _) = stores.manager();
        let db = stores.db.clone();
        let chat_work: ChatWork =
            Rc::new(move || chat_work_store(&db).map_err(|e| AppError::new(e.to_string())));
        let commands = CommandHandler::new(CommandHandlerDeps {
            task_manager: tasks,
            channel: said.clone(),
            provider_manager: None,
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work,
            options: CommandHandlerOptions::default(),
        });
        commands.set_provider_router(router.clone());
        said.0.borrow_mut().clear();
        commands
            .handle(
                "cli-local".to_owned(),
                TaskCommand::Routing,
                vec!["info".to_owned()],
                Some("cli-user".to_owned()),
                None,
            )
            .await
            .unwrap();

        let replies = said.0.borrow().clone();
        assert!(!replies.contains(&"No routing decisions recorded yet.".to_owned()));
        let info = replies
            .iter()
            .find(|text| text.contains("*Recent Routing Decisions*"))
            .unwrap();
        assert!(info.contains("*Recent Runtime Execution*"), "{info}");
        // Attributed to the identity the command reads (the user id, not the chat).
        assert!(
            !router
                .get_recent_decisions(10.0, Some("cli-user"))
                .is_empty()
        );
        assert!(
            !router
                .get_recent_execution_traces(10.0, Some("cli-user"))
                .is_empty()
        );
        manager.shutdown().await.unwrap();
    });
}
