//! The cases of `src/core/bootstrap-stages.test.ts` for the stages from the task runtime on
//! that no other file ports. A real collaborator stands where the original's case had a fake,
//! and the case reads off it what the original read off the fake.

#![allow(clippy::unwrap_used, clippy::disallowed_methods, clippy::float_cmp)]

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
mod w10_boot3_support;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::rc::Rc;
use std::sync::mpsc;

use agents::with_delegation;
use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
use sb_app::core::bootstrap_memory::{BootEmbedder, EmbeddingIdentitySource};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::DaemonHeartbeatStageDeps;
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, DaemonTriggerStageDeps, DashboardPostBootStageDeps,
    DeploymentStageDeps, EmbeddingState, MemoryConsolidationStageDeps,
    MultiAgentDelegationStageDeps, RuntimeIntelligenceStageDeps, StageConsolidation,
    ToolChainStageDeps, ToolRegistryStageDeps,
};
use sb_app::core::bootstrap_stages::stage_agents::{
    ConsolidationLoop, ConsolidationMemory, DeployLoop, DeploymentParams,
    MemoryConsolidationParams, initialize_deployment_stage, initialize_memory_consolidation_stage,
    initialize_multi_agent_delegation_stage,
};
use sb_app::core::bootstrap_stages::stage_daemon::{
    DaemonHeartbeatParams, DaemonTriggersParams, initialize_daemon_heartbeat_stage,
    load_daemon_triggers_stage,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    DashboardPostBootParams, RuntimeIntelligenceParams, initialize_runtime_intelligence_stage,
    register_dashboard_post_boot_stage,
};
use sb_app::core::bootstrap_stages::stage_goals::{
    ToolChainParams, ToolRegistryParams, initialize_tool_chain_stage,
    initialize_tool_registry_stage,
};
use sb_app::core::bootstrap_stages::stage_runtime::task_runtime::TaskOrchestrator;
use sb_app::core::file_watch_backend::NativeFileWatchBackend;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_config::config::config_types::Config;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::multi::agent_types::{AgentId, AgentInstance, AgentStatus};
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter, InstanceStanding};
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, ChannelType, IncomingMessage,
};
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::core::event_bus::{ChainExecutionEvent, LearningEvent};
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::daemon::daemon_types::{
    BaseTriggerDef, CronTriggerDef, DaemonBudgetUsage, DaemonStatusSnapshot, FileWatchTriggerDef,
    HeartbeatTriggerDef, ITrigger, WebhookTriggerDef,
};
use sb_contracts::learning::chains::chain_types::CompositeMetadata;
use sb_contracts::memory::unified::unified_memory_interface::{
    QuantizationType, default_memory_config,
};
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::{CommandGate, TaskControl};
use sb_daemon::daemon::heartbeat_loop::{
    ConsolidationCycle, ConsolidationEngine, DeployTrigger as LoopDeployTrigger,
};
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_js::JsString;
use sb_js::json::Object;
use sb_js::json::Value;
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ProviderRouterOptions};
use sb_learning::learning::chains::chain_synthesizer::ChainSynthesizer;
use sb_learning::learning::pipeline::learning_queue::LearningQueue;
use sb_log::Level;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_memory::memory::unified::agentdb_memory::{AgentDbMemory, ConsolidationInternals};
use sb_memory::memory::unified::consolidation_engine::ConsolidationEngineOptions;
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::{AgentManager, AgentOrchestrator};
use sb_orchestrate::agents::multi::delegation::delegation_manager::DelegationManager;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::model_intelligence::{
    ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_records::identity::identity_state::{IdentityState, IdentityStateManager};
use sb_records::tasks::task_storage::TaskStorage;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_values::common::capability_contract::{BootReport, GoldenPath};
use sb_web::daemon::daemon_cli::DaemonConsolidation;
use sb_web::dashboard::server::{DashboardServer, DashboardServerOptions};
use sb_web::dashboard::server_types::Machine;
use stage::{Boot, boot};
use w10_boot3_support::{
    Channel_, Recorder, TempDir, resolved, run, tool_registry, tool_registry_without_strada_mcp,
};

fn logged(logger: &Logger, level: Level, message: &str) -> Vec<String> {
    logger
        .ring_buffer()
        .into_iter()
        .filter(|line| line.level == level && line.message.to_string_lossy() == message)
        .map(|line| {
            sb_js::json::stringify(&sb_js::json::Value::Object(line.meta.unwrap_or_default()))
                .unwrap()
        })
        .collect()
}

/// Waits, a minute at most, for `done`.
async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..6000 {
        if done() {
            return;
        }
        sb_rt::sleep(10.0).await;
    }
    panic!("{what} did not happen");
}

// ── the tool registry ──────────────────────────────────────────────────────

#[test]
fn the_tool_registry_stage_hands_over_the_shared_dependencies() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let registry = tool_registry_without_strada_mcp();
        let identity = IdentityState {
            agent_uuid: "invented-uuid".to_owned(),
            agent_name: "invented-agent".to_owned(),
            first_boot_ts: 0.0,
            boot_count: 7.0,
            cumulative_uptime_ms: 0.0,
            last_activity_ts: 0.0,
            total_messages: 0.0,
            total_tasks: 0.0,
            project_context: "".into(),
            clean_shutdown: true,
            previous_session_activity_ts: None,
        };
        let daemon = DaemonStatusSnapshot {
            running: true,
            interval_ms: 1000.0,
            trigger_count: 4.0,
            last_tick: None,
            budget_usage: DaemonBudgetUsage {
                used_usd: 0.0,
                limit_usd: None,
                pct: 0.0,
            },
        };
        initialize_tool_registry_stage(
            ToolRegistryParams {
                tool_registry: (*registry).clone(),
                config: Rc::new(stage::config(&root, &[])),
                memory_manager: None,
                rag_pipeline: None,
                metrics: Rc::new(Default::default()),
                learning_storage: None,
                metrics_storage: None,
                vault_registry: None,
                get_identity_state: Some(Rc::new(move || Ok(Some(identity.clone())))),
                on_degraded: None,
            },
            ToolRegistryStageDeps {
                get_daemon_status: Some(Rc::new(move || Ok(Some(daemon.clone())))),
            },
        )
        .await
        .unwrap();
        let told = w10_boot3_support::execute(registry, "agent_status", r#"{"section":"all"}"#)
            .await
            .content
            .to_string_lossy();
        assert!(told.contains("invented-agent"), "{told}");
        assert!(told.contains("4 registered"), "{told}");
    });
}

// ── the task runtime ───────────────────────────────────────────────────────

/// The store a previous process wrote, and its task.
type Stale = (Rc<TaskStorage>, String);

/// What the stage wired on the orchestrator.
#[derive(Default)]
struct Orchestration {
    tasks: RefCell<Vec<Rc<dyn TaskControl>>>,
    gates: RefCell<Vec<Rc<dyn CommandGate>>>,
}

struct NoRunner;

impl IOrchestrator for NoRunner {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
}

impl TaskOrchestrator for Orchestration {
    fn runner(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(NoRunner)
    }
    fn set_task_manager(&self, manager: Rc<dyn TaskControl>) {
        self.tasks.borrow_mut().push(manager);
    }
    fn set_command_gate(&self, gate: Rc<dyn CommandGate>) {
        self.gates.borrow_mut().push(gate);
    }
}

#[test]
fn the_task_runtime_wires_the_updater_and_the_routing_from_the_shared_dependencies() {
    run(async {
        let orchestrator: Rc<Orchestration> = Rc::default();
        let channel = Rc::new(Channel_::named("invented"));
        let activity = Rc::new(
            sb_app::core::channel_activity_registry::ChannelActivityRegistry::new(None, None, None),
        );
        activity.record_activity("invented", "chat-1");
        let identity_dir = TempDir::new().unwrap();
        let mut identity = IdentityStateManager::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{}/identity.db", resolved(&identity_dir)).as_str(),
            None,
        );
        identity.initialize().unwrap();
        identity.record_boot().unwrap();
        let identity = Rc::new(RefCell::new(identity));
        // A task a previous process left behind.
        let stale: Rc<RefCell<Option<Stale>>> = Rc::default();
        let left = stale.clone();
        let routing = providers::providers(&resolved(&identity_dir), &["kimi"]);
        let router = Rc::new(ProviderRouter::new(
            routing.manager.clone(),
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        ));
        let booted = boot(Boot {
            router: Some(router.clone()),
            orchestrator: Some(orchestrator.clone()),
            channel: Some(channel.clone()),
            activity: Some(activity),
            identity: Some(identity.clone()),
            configure: Some(Box::new(move |config, _| {
                // A check every third of a second, so the armed schedule is seen.
                config.auto_update.enabled = true;
                config.auto_update.notify = true;
                config.auto_update.interval_hours = 0.0001;
                std::fs::create_dir_all(&config.memory.db_path).unwrap();
                let storage = Rc::new(TaskStorage::new(
                    sb_sqlite::Db::spawn().unwrap(),
                    format!("{}/tasks.db", config.memory.db_path),
                ));
                storage.initialize().unwrap();
                let earlier = sb_tasks::tasks::task_manager::TaskManager::new(
                    storage.clone(),
                    Rc::new(agents::Enqueued::default()),
                    None,
                );
                let task = earlier
                    .submit("chat-9", "web", &"left behind".into(), Default::default())
                    .unwrap();
                *left.borrow_mut() = Some((storage, task.id.to_string()));
            })),
            ..Boot::default()
        })
        .await;
        let result = &booted.result;

        assert!(result.daemon_event_bus.is_none());
        let manager: Rc<dyn TaskControl> = result.task_manager.clone();
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&orchestrator.tasks.borrow()[0]),
            Rc::as_ptr(&manager)
        ));
        let gate: Rc<dyn CommandGate> = result.command_handler.clone();
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&orchestrator.gates.borrow()[0]),
            Rc::as_ptr(&gate)
        ));
        // Recovery ran over the stored tasks.
        let (storage, id) = stale.borrow_mut().take().unwrap();
        let status = sb_tasks::tasks::task_manager::TaskManager::new(
            storage,
            Rc::new(agents::Enqueued::default()),
            None,
        )
        .get_status(&id)
        .unwrap()
        .unwrap()
        .status;
        assert_eq!(status.as_str(), "paused");
        // `task:created` counts on the identity.
        assert!(result.task_manager.listener_count("task:created") >= 1);
        result
            .task_manager
            .submit("chat-2", "web", &"invented".into(), Default::default())
            .unwrap();
        assert_eq!(identity.borrow().get_state().total_tasks, 1.0);
        // The updater was initialized and scheduled, and tells the active chat: nothing on the
        // PATH can answer a check, so it says the check failed, at the start and again.
        assert!(result.auto_updater.is_some());
        wait_for("two update notices", || {
            channel
                .sent
                .borrow()
                .iter()
                .filter(|(chat, text)| {
                    chat == "chat-1" && text.starts_with("Auto-update check failed: ")
                })
                .count()
                >= 2
        })
        .await;
        // The command handler routes through the router it was given.
        result
            .command_handler
            .handle(
                "chat-1".to_owned(),
                TaskCommand::Routing,
                vec!["preset".to_owned(), "budget".to_owned()],
                None,
                Some("cli".to_owned()),
            )
            .await
            .unwrap();
        assert_eq!(router.get_preset(), "budget");
        // The campaign layer came up; its failure is swallowed into one warning.
        assert!(result.campaign_manager.is_some());
        assert!(
            !booted
                .warnings()
                .iter()
                .any(|w| w.starts_with("Campaign layer disabled"))
        );
        assert_eq!(
            logged(booted.logger, Level::Info, "Campaign layer initialized").len(),
            1
        );
        result.auto_updater.as_ref().unwrap().shutdown();
        // Which of its parts the stage told of which: the executor of the manager, the router
        // and the handler of the campaign layer, and the handler of both layers once each.
        let told = result
            .background_executor
            .task_manager_for_tests()
            .expect("the executor was given no task manager");
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&told),
            Rc::as_ptr(&result.task_manager)
        ));
        let campaign = result.campaign_manager.clone().unwrap();
        let routed = result.message_router.campaign_manager_for_tests().unwrap();
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&routed),
            Rc::as_ptr(&campaign)
        ));
        let read = result.command_handler.campaign_source_for_tests().unwrap();
        assert!(std::ptr::addr_eq(
            read.layer_for_tests(),
            Rc::as_ptr(&campaign)
        ));
        assert_eq!(result.command_handler.wirings_for_tests(), (1, 1));
        routing.manager.shutdown();
        booted.close().await;
    });
}

/// The portal's channel: who a caller is, is its to say.
struct Portal(Channel_);

#[async_trait::async_trait(?Send)]
impl IChannelCore for Portal {
    fn name(&self) -> String {
        "web".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Portal {
    fn on_message(&self, _: MessageHandler) {}
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Portal {
    async fn send_text(&self, chat_id: &str, text: &JsString) -> Result<(), AppError> {
        self.0.send_text(chat_id, text).await
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.0.send_markdown(chat_id, markdown, options).await
    }
}

impl Channel for Portal {}

impl IChannelAdapter for Portal {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<InstanceStanding> {
        (caller.channel_type.as_deref() == Some("web")).then(|| InstanceStanding {
            facts: InstanceFacts {
                shared: true,
                owner_profile_id: Some("owner".to_owned()),
            },
            role: if caller.user_id.as_deref() == Some("owner") {
                InstanceRole::Owner
            } else {
                InstanceRole::Guest
            },
        })
    }
}

impl HubMember for Portal {}

#[derive(Default)]
struct Budget(RefCell<Vec<f64>>);

impl sb_tasks::tasks::command_handler::CommandBudget for Budget {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError> {
        self.0.borrow_mut().push(tokens);
        Ok(())
    }
}

#[test]
fn the_command_handler_the_stage_builds_asks_the_channel_how_a_caller_stands() {
    run(async {
        let orchestrator: Rc<Orchestration> = Rc::default();
        let channel = Rc::new(Portal(Channel_::named("web")));
        let booted = boot(Boot {
            orchestrator: Some(orchestrator.clone()),
            channel: Some(channel.clone()),
            ..Boot::default()
        })
        .await;
        let handler = booted.result.command_handler.clone();
        let budget: Rc<Budget> = Rc::default();
        handler.set_unified_budget_manager(budget.clone());
        let told = |chat: &str, start: &str| {
            channel
                .0
                .sent
                .borrow()
                .iter()
                .any(|(to, text)| to == chat && text.starts_with(start))
        };
        let set = async |chat: &str, user: &str| {
            handler
                .handle(
                    chat.to_owned(),
                    TaskCommand::Token,
                    vec!["5000".to_owned()],
                    Some(user.to_owned()),
                    Some("web".to_owned()),
                )
                .await
                .unwrap();
        };

        set("chat-g", "guest").await;
        assert!(budget.0.borrow().is_empty());
        assert!(told(
            "chat-g",
            "Refused: guest identity guest may not change this instance's setup"
        ));
        set("chat-o", "owner").await;
        assert_eq!(*budget.0.borrow(), [5000.0]);

        // The orchestrator reads "full autonomy please" itself; the stage gives it the rule
        // `/autonomous on` answers to.
        assert_eq!(orchestrator.gates.borrow().len(), 1);
        let gate = orchestrator.gates.borrow()[0].clone();
        channel.0.sent.borrow_mut().clear();
        let ask = async |chat: &str, user: &str| {
            gate.command_gate(
                ChatCaller {
                    chat_id: chat.to_owned(),
                    user_id: Some(user.to_owned()),
                    channel_type: Some("web".to_owned()),
                },
                TaskCommand::Autonomous,
                vec!["on".to_owned()],
            )
            .await
            .unwrap()
        };
        assert!(ask("chat-g", "guest").await);
        assert!(told(
            "chat-g",
            "Refused: guest identity guest may not control this instance"
        ));
        assert!(!ask("chat-o", "owner").await);
        booted.close().await;
    });
}

// ── the daemon's triggers ──────────────────────────────────────────────────

fn base(name: &str, action: &str, cooldown: Option<f64>) -> BaseTriggerDef {
    BaseTriggerDef {
        name: name.to_owned(),
        action: action.into(),
        timeout: None,
        enabled: None,
        cooldown,
    }
}

fn watch(name: &str, path: &str) -> HeartbeatTriggerDef {
    HeartbeatTriggerDef::FileWatch(FileWatchTriggerDef {
        base: base(name, "Watch", None),
        path: path.to_owned(),
        pattern: None,
        debounce: Some(100.0),
        recursive: None,
        ignore: None,
    })
}

#[derive(Default)]
struct Loaded {
    webhooks: RefCell<Vec<(String, String, Option<f64>)>>,
    watched: RefCell<Vec<String>>,
    made: RefCell<VecDeque<Rc<sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger>>>,
}

fn trigger_config(root: &str, timezone: &str, heartbeat_file: &str) -> Config {
    let mut config = stage::config(root, &[]);
    config.daemon.heartbeat.heartbeat_file = heartbeat_file.to_owned();
    config.daemon.heartbeat.interval_ms = 1000.0;
    config.daemon.triggers.default_debounce_ms = 250.0;
    config.daemon.timezone = timezone.to_owned();
    config
}

fn trigger_deps(
    seen: &Rc<Loaded>,
    definitions: Vec<HeartbeatTriggerDef>,
) -> DaemonTriggerStageDeps {
    let (webhooks, watched) = (seen.clone(), seen.clone());
    DaemonTriggerStageDeps {
        read_file: Some(Box::new(|_| Ok("# heartbeat".to_owned()))),
        parse_heartbeat_file: Some(Box::new(move |_, _| definitions.clone())),
        create_cron_trigger: None,
        create_webhook_trigger: Some(Box::new(move |name, action, cooldown| {
            webhooks.webhooks.borrow_mut().push((
                name.to_owned(),
                action.to_string_lossy(),
                cooldown,
            ));
            let made = Rc::new(
                sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger::new(
                    name, action, cooldown,
                ),
            );
            webhooks.made.borrow_mut().push_back(made.clone());
            made
        })),
        create_file_watch_trigger: Some(Box::new(move |def: &FileWatchTriggerDef| {
            watched.watched.borrow_mut().push(def.path.clone());
            Rc::new(
                sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger::new(
                    &def.base.name,
                    &def.base.action,
                    None,
                ),
            ) as Rc<dyn ITrigger>
        })),
    }
}

#[test]
fn the_heartbeat_triggers_load_into_the_registry_and_webhooks_are_tracked() {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let logger = stage::logger(&root);
    let config = trigger_config(&root, "Europe/Istanbul", "HEARTBEAT.md");
    let registry = Rc::new(sb_daemon::daemon::trigger_registry::TriggerRegistry::new());
    let seen: Rc<Loaded> = Rc::default();
    let project = format!("{root}/workspace");
    let definitions = vec![
        HeartbeatTriggerDef::Cron(CronTriggerDef {
            base: base("cron-1", "Run cron", None),
            cron: "0 * * * *".to_owned(),
        }),
        HeartbeatTriggerDef::Webhook(WebhookTriggerDef {
            base: base("hook-1", "Run webhook", Some(900.0)),
        }),
        watch("watch-1", "../outside"),
    ];
    let env = Env::default();
    let result = load_daemon_triggers_stage(
        DaemonTriggersParams {
            config: &config,
            logger,
            trigger_registry: registry.clone(),
            project_root: Some(project.clone()),
            file_watch: Rc::new(NativeFileWatchBackend),
            env: &env,
            module_dir: &root,
        },
        &trigger_deps(&seen, definitions),
    )
    .unwrap();
    let heartbeat = sb_js::path::join(&[&project, "HEARTBEAT.md"]);
    assert_eq!(result.heartbeat_path, heartbeat);
    assert!(Rc::ptr_eq(
        result.webhook_triggers.get("hook-1").unwrap(),
        &seen.made.borrow()[0]
    ));
    assert_eq!(
        *seen.webhooks.borrow(),
        [("hook-1".to_owned(), "Run webhook".to_owned(), Some(900.0))]
    );
    assert_eq!(registry.count(), 2);
    assert!(seen.watched.borrow().is_empty());
    let skipped = logged(
        logger,
        Level::Warn,
        "File-watch path outside project root, skipping",
    );
    assert!(
        skipped[0].contains("\"trigger\":\"watch-1\""),
        "{skipped:?}"
    );
    let loaded = logged(logger, Level::Info, "Daemon triggers loaded");
    assert!(
        loaded[0].contains("\"byType\":{\"cron\":1,\"webhook\":1}"),
        "{loaded:?}"
    );
}

#[test]
fn a_root_with_a_trailing_separator_holds_its_heartbeat_and_watch_paths_and_refuses_an_escape() {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let project = format!("{root}/workspace");
    let env = Env::default();
    let load = |heartbeat_file: &str, seen: &Rc<Loaded>| {
        let config = trigger_config(&root, "", heartbeat_file);
        let definitions = vec![
            watch("watch-in", "Assets"),
            watch("watch-sibling", "../workspace-other"),
        ];
        load_daemon_triggers_stage(
            DaemonTriggersParams {
                config: &config,
                logger: stage::logger(&root),
                trigger_registry: Rc::new(
                    sb_daemon::daemon::trigger_registry::TriggerRegistry::new(),
                ),
                project_root: Some(format!("{project}/")),
                file_watch: Rc::new(NativeFileWatchBackend),
                env: &env,
                module_dir: &root,
            },
            &trigger_deps(seen, definitions),
        )
        .map(|result| result.heartbeat_path)
    };
    let seen: Rc<Loaded> = Rc::default();
    assert_eq!(
        load("HEARTBEAT.md", &seen).unwrap(),
        sb_js::path::join(&[&project, "HEARTBEAT.md"])
    );
    let assets = sb_js::path::join(&[&project, "Assets"]);
    assert_eq!(*seen.watched.borrow(), [assets]);
    for escape in ["../HEARTBEAT.md".to_owned(), format!("{root}/HEARTBEAT.md")] {
        let refused = load(&escape, &Rc::default()).unwrap_err();
        assert!(
            refused.message.contains("outside project root"),
            "{}",
            refused.message
        );
    }
}

// ── the daemon heartbeat ───────────────────────────────────────────────────

#[test]
fn the_daemon_heartbeat_is_bound_to_the_command_handler() {
    run(async {
        let channel = Rc::new(Channel_::named("invented"));
        let booted = boot(Boot {
            channel: Some(channel.clone()),
            ..Boot::default()
        })
        .await;
        let root = booted.root.clone();
        let home = format!("{root}/strada-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(format!("{home}/HEARTBEAT.md"), "").unwrap();
        let env: Env = [("HOME", root.clone()), ("STRADA_HOME", home)]
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let handler = booted.result.command_handler.clone();
        let status = async || {
            channel.sent.borrow_mut().clear();
            handler
                .handle(
                    "chat-1".to_owned(),
                    TaskCommand::Daemon,
                    Vec::new(),
                    None,
                    None,
                )
                .await
                .unwrap();
            channel.sent.borrow()[0].1.clone()
        };
        assert!(status().await.starts_with("Daemon mode is not available"));
        let started = initialize_daemon_heartbeat_stage(
            DaemonHeartbeatParams {
                config: booted.config.clone(),
                logger: booted.logger,
                tool_registry: tool_registry(),
                background_executor: booted.result.background_executor.clone(),
                task_manager: booted.result.task_manager.clone(),
                command_handler: handler.clone(),
                daemon_event_bus: sb_contracts::core::event_bus::typed_event_bus(),
                identity_manager: None,
                was_crash: true,
                daemon_storage: None,
                unified_budget_manager: None,
                file_watch: Rc::new(NativeFileWatchBackend),
                db: sb_sqlite::Db::spawn().unwrap(),
                env,
                module_dir: format!("{root}/dist/core"),
                provider_health: booted.providers.health.clone(),
            },
            &DaemonHeartbeatStageDeps::default(),
        )
        .unwrap();
        let told = status().await;
        assert!(!told.starts_with("Daemon mode is not available"), "{told}");
        // `backgroundExecutor.setDaemonBudgetTracker(budgetTracker)`.
        let tracker = booted
            .result
            .background_executor
            .daemon_budget_tracker_for_tests()
            .expect("the executor was given no budget tracker");
        assert!(Rc::ptr_eq(&tracker, &started.budget_tracker));
        started.heartbeat_loop.stop().unwrap();
        drop(started);
        booted.close().await;
    });
}

// ── delegation and the dashboard ───────────────────────────────────────────

/// What the delegation manager's factory was handed: a vault registry, its hook budget, the
/// tools' names and the shared autonomous hours.
type Delegating = (bool, Option<f64>, Vec<String>, Option<f64>);
/// The same of the agent manager: a vault registry and its hook budget.
type Managing = (bool, Option<f64>);

struct NoHost;

impl sb_proc::host::Host for NoHost {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(
        &self,
        _: sb_proc::host::SpawnSpec,
        _: sb_proc::host::Listener,
    ) -> Result<Rc<dyn sb_proc::host::Child>, sb_proc::host::ProcError> {
        Err(sb_proc::host::ProcError::Type(
            "no program is started in a test".to_owned(),
        ))
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

struct NoFetch;

impl sb_extensions::skills::skill_registry_client::RegistryFetch for NoFetch {
    fn fetch(
        &self,
        _: &str,
        _: f64,
    ) -> sb_rt::Task<Result<sb_extensions::skills::skill_registry_client::FetchResponse, String>>
    {
        sb_rt::start(async { Err("no registry in a test".to_owned()) })
    }
}

/// A port nothing listens on just now.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn dashboard(root: &str) -> Rc<DashboardServer> {
    Rc::new(
        DashboardServer::new(DashboardServerOptions {
            port: free_port(),
            metrics: Rc::new(Default::default()),
            get_memory_stats: Rc::new(|| Ok(None)),
            trusted_browser_ports: Vec::new(),
            bind_host: Some("127.0.0.1".to_owned()),
            allowed_hosts: Some(Vec::new()),
            operator_credential_file: Some(format!("{root}/operator.json")),
            dashboard_token: None,
            env: Rc::new(Env::default()),
            machine: Machine {
                world: World {
                    env: ProcessEnv::from_entries(vec![(
                        "STRADA_HOME".to_owned(),
                        format!("{root}/home"),
                    )]),
                    host: Rc::new(NoHost),
                    db: sb_sqlite::Db::spawn().unwrap(),
                },
                registry_fetch: Rc::new(NoFetch),
            },
        })
        .unwrap(),
    )
}

/// The reply to `request`, sent from another thread while the server answers on this one.
async fn ask(port: u16, request: String) -> String {
    let (sent, answered) = mpsc::channel();
    let asking = std::thread::spawn(move || {
        let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(60)))
            .unwrap();
        socket.write_all(request.as_bytes()).unwrap();
        let mut reply = Vec::new();
        socket.read_to_end(&mut reply).unwrap();
        sent.send(String::from_utf8_lossy(&reply).into_owned())
            .unwrap();
    });
    let mut reply = None;
    wait_for("an answer of the dashboard", || {
        reply = reply.take().or_else(|| answered.try_recv().ok());
        reply.is_some()
    })
    .await;
    asking.join().unwrap();
    reply.unwrap()
}

async fn get(port: u16, path: &str) -> String {
    ask(
        port,
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
    )
    .await
}

async fn post(port: u16, path: &str, body: &str) -> String {
    let length = body.len();
    ask(
        port,
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        ),
    )
    .await
}

/// The services of the boot that the dashboard is told of after it.
fn post_boot(
    agents: &agents::Agents,
    dashboard: Rc<DashboardServer>,
    manager: Rc<AgentManager>,
    tracker: Rc<AgentBudgetTracker>,
    router: Rc<ProviderRouter>,
) {
    agents.daemon_context.borrow_mut().consolidation_engine = Some(Rc::new(FakeEngine));
    let registry = tool_registry();
    Recorder::register(&registry, "tool-a", "ok");
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Channel_::named("invented"));
    let mut options = OrchestratorOptions::new(
        agents.providers.manager.clone(),
        Vec::new(),
        channel,
        format!("{}/project", agents.root),
        agents.providers.health.clone(),
    );
    options.read_only = true;
    register_dashboard_post_boot_stage(
        DashboardPostBootParams {
            dashboard: Some(dashboard),
            agent_manager: Some(manager),
            agent_budget_tracker: Some(tracker),
            daemon_context: Some(agents.daemon_context.clone()),
            tool_registry: registry,
            task_manager: agents.task_manager.clone(),
            orchestrator: Orchestrator::new(options).unwrap(),
            soul_loader: SoulLoader::new(&agents.root, Default::default()),
            config: Rc::new(stage::config(&agents.root, &[])),
            provider_manager: agents.providers.manager.clone(),
            user_profile_store: None,
            embedding_status: Rc::new(RefCell::new(BootstrapEmbeddingStatus {
                state: EmbeddingState::Disabled,
                rag_enabled: false,
                configured_provider: "auto".to_owned(),
                configured_model: None,
                configured_dimensions: None,
                resolved_provider_name: None,
                resolution_source: None,
                active_dimensions: None,
                verified: false,
                using_hash_fallback: false,
                notice: None,
            })),
            strada_deps: StradaDepsStatus::default(),
            boot_report: BootReport {
                generated_at: String::new(),
                channel_type: "web".to_owned(),
                stages: Vec::new(),
                capabilities: Vec::new(),
                golden_path: GoldenPath {
                    channels: Vec::new(),
                    recommended_preset: "balanced",
                    protected_workflows: Vec::new(),
                },
                startup_notices: Vec::new(),
            },
            provider_router: Some(router),
        },
        &DashboardPostBootStageDeps::default(),
    )
    .unwrap();
}

/// The orchestrator a submitted message carries; nothing is asked of it.
struct Live;

impl IOrchestrator for Live {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
}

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
fn delegation_wires_the_daemon_context_and_the_dashboard_and_hands_the_factories_the_shared_parts()
{
    run(async {
        let managers: Rc<RefCell<Vec<Managing>>> = Rc::default();
        let delegations: Rc<RefCell<Vec<Delegating>>> = Rc::default();
        let tiers: Rc<RefCell<Option<Rc<TierRouter>>>> = Rc::default();
        let (seen_manager, seen_delegation, seen_tier) =
            (managers.clone(), delegations.clone(), tiers.clone());
        let deps = MultiAgentDelegationStageDeps {
            create_agent_manager: Some(Box::new(move |options| {
                seen_manager.borrow_mut().push((
                    options.vault_registry.is_some(),
                    options.vault_write_hook_budget_ms,
                ));
                AgentManager::new(options)
            })),
            create_delegation_manager: Some(Box::new(move |options| {
                seen_delegation.borrow_mut().push((
                    options.vault_registry.is_some(),
                    options.vault_write_hook_budget_ms,
                    options
                        .tool_metadata_by_name
                        .borrow()
                        .keys()
                        .cloned()
                        .collect(),
                    options.shared_orchestrator_deps.autonomous_default_hours,
                ));
                DelegationManager::new(options)
            })),
            create_tier_router: Some(Box::new(move |tiers, db, handle| {
                let router = Rc::new(TierRouter::new(tiers, Some((db, handle)))?);
                *seen_tier.borrow_mut() = Some(router.clone());
                Ok(router)
            })),
            ..MultiAgentDelegationStageDeps::default()
        };
        let (agents, mut params) = agents::params(|config, _| with_delegation(config));
        let dashboard = dashboard(&agents.root);
        params.dashboard = Some(dashboard.clone());
        params.vault_registry = Some(VaultRegistry::new());
        params.vault_write_hook_budget_ms = Some(123.0);
        params.shared_orchestrator_deps.autonomous_default_hours = Some(7.0);
        params
            .tool_registry
            .register(
                Rc::new(Recorder {
                    name: "tool-1",
                    content: "ok",
                    asked: RefCell::default(),
                }),
                Some(sb_contracts::traits::ToolCatalogRegisterOrUpdateMetadata {
                    name: None,
                    description: None,
                    category: None,
                    dangerous: None,
                    requires_confirmation: None,
                    read_only: Some(true),
                    read_only_inferred: None,
                    dependencies: None,
                    control_plane_only: None,
                    requires_bridge: None,
                    installed: None,
                    available: None,
                    availability_reason: None,
                }),
            )
            .unwrap();
        // The runner the boot makes of an agent's orchestrator, and what it was made from.
        let runner: Rc<dyn IOrchestrator> = Rc::new(NoRunner);
        let made_of: Rc<RefCell<Vec<Rc<dyn AgentOrchestrator>>>> = Rc::default();
        let (handed_runner, seen_live) = (runner.clone(), made_of.clone());
        params.task_runner = Rc::new(move |live| {
            seen_live.borrow_mut().push(live);
            handed_runner.clone()
        });
        let result = initialize_multi_agent_delegation_stage(params, &deps)
            .await
            .unwrap();

        assert_eq!(*managers.borrow(), [(true, Some(123.0))]);
        {
            let handed = delegations.borrow();
            assert_eq!(handed.len(), 1);
            let (vault, budget, names, hours) = &handed[0];
            assert!(*vault);
            assert_eq!(*budget, Some(123.0));
            assert!(names.iter().any(|name| name == "tool-1"), "{names:?}");
            assert_eq!(*hours, Some(7.0));
        }
        let manager = result.agent_manager.clone().unwrap();
        let delegation = result.delegation_manager.clone().unwrap();
        let tracker = result.agent_budget_tracker.clone().unwrap();
        {
            let context = agents.daemon_context.borrow();
            assert!(context.agent_manager.is_some());
            assert!(context.agent_budget_tracker.is_some());
            assert!(context.delegation_manager.is_some());
            assert!(context.delegation_log.is_some());
            assert!(Rc::ptr_eq(
                context.tier_router.as_ref().unwrap(),
                tiers.borrow().as_ref().unwrap()
            ));
        }
        let added: Vec<String> = agents
            .orchestrator
            .added
            .borrow()
            .iter()
            .map(|tool| tool.name())
            .collect();
        assert_eq!(added, ["delegate_code_review", "swarm_tasks"]);

        // A submitted message becomes a task with all it carried.
        let submitter = manager.background_task_submitter().unwrap();
        let live: Rc<dyn AgentOrchestrator> = Rc::new(Live);
        let message = IncomingMessage {
            channel_type: ChannelType::Web,
            chat_id: "chat-123".to_owned(),
            conversation_id: Some("conv-123".to_owned()),
            monitor_scope: None,
            user_id: "user-123".to_owned(),
            text: "Fix the broken flow".into(),
            attachments: Some(vec![Attachment {
                r#type: AttachmentType::Image,
                name: "shot.png".to_owned(),
                url: None,
                mime_type: None,
                data: None,
                size: None,
            }]),
            reply_to: None,
            reply_token: None,
            timestamp: 0.0,
        };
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
        submitter(message, agent, live.clone()).await.unwrap();
        let task = agents.enqueued.0.borrow()[0].clone();
        assert_eq!(task.chat_id, "chat-123");
        assert_eq!(task.channel_type, "web");
        assert_eq!(task.prompt, "Fix the broken flow");
        assert_eq!(task.agent_id.map(|id| id.to_string()).unwrap(), "agent-123");
        assert_eq!(task.attachments.unwrap()[0].name, "shot.png");
        assert_eq!(task.conversation_id.as_deref(), Some("conv-123"));
        assert_eq!(task.user_id.as_deref(), Some("user-123"));
        assert!(Rc::ptr_eq(task.orchestrator.as_ref().unwrap(), &runner));
        assert!(std::ptr::addr_eq(
            Rc::as_ptr(&made_of.borrow()[0]),
            Rc::as_ptr(&live)
        ));

        // The dashboard was given the delegation services, then the rest after the boot.
        dashboard.start().await.unwrap();
        let port = dashboard.port();
        let body = get(port, "/api/delegations").await;
        assert!(body.contains("\"enabled\":true"), "{body}");
        let before = get(port, "/api/agents").await;
        assert!(before.contains("\"enabled\":false"), "{before}");
        let router = Rc::new(ProviderRouter::new(
            agents.providers.manager.clone(),
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        ));
        post_boot(
            &agents,
            dashboard.clone(),
            manager.clone(),
            tracker,
            router.clone(),
        );
        for (path, shows) in [
            ("/api/agents", "\"enabled\":true"),
            ("/api/consolidation", "\"enabled\":true"),
            ("/api/tools", "tool-a"),
        ] {
            let body = get(port, path).await;
            assert!(body.contains(shows), "{path}: {body}");
        }
        let changed = post(port, "/api/routing/preset", r#"{"preset":"budget"}"#).await;
        assert!(changed.contains("\"success\":true"), "{changed}");
        assert_eq!(router.get_preset(), "budget");
        dashboard.stop().await;
        drop(delegation);
        agents::close(&result, agents).await;
    });
}

// ── memory consolidation ───────────────────────────────────────────────────

/// What the engine would run; `merges` is what an earlier version left.
struct Cycles;

impl ConsolidationEngine for Cycles {
    fn run_cycle(
        &self,
        _: sb_rt::AbortSignal,
    ) -> sb_contracts::LocalFuture<'static, Result<ConsolidationCycle, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("no cycle here"))))
    }
}

struct FakeEngine;

impl DaemonConsolidation for FakeEngine {
    fn get_stats(&self) -> Result<Value, AppError> {
        Ok(Value::Object(Object::new()))
    }
    fn preview(&self) -> sb_contracts::LocalFuture<'static, Result<Object, AppError>> {
        Box::pin(std::future::ready(Ok(Object::new())))
    }
    fn run_cycle(&self) -> sb_contracts::LocalFuture<'static, Result<Value, AppError>> {
        Box::pin(std::future::ready(Ok(Value::Null)))
    }
    fn undo(&self, _: String) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        unreachable!("the stage undoes nothing")
    }
}

impl StageConsolidation for FakeEngine {
    fn find_histogram_merges(&self) -> Result<Vec<String>, AppError> {
        Ok(Vec::new())
    }
    fn cycles(self: Rc<Self>) -> Rc<dyn ConsolidationEngine> {
        Rc::new(Cycles)
    }
}

/// An engine that knows of merges an earlier version made, and counts the undos asked of it.
struct Merged {
    logs: Vec<String>,
    undone: Rc<Cell<u32>>,
}

impl DaemonConsolidation for Merged {
    fn get_stats(&self) -> Result<Value, AppError> {
        Ok(Value::Null)
    }
    fn preview(&self) -> sb_contracts::LocalFuture<'static, Result<Object, AppError>> {
        Box::pin(std::future::ready(Ok(Object::new())))
    }
    fn run_cycle(&self) -> sb_contracts::LocalFuture<'static, Result<Value, AppError>> {
        Box::pin(std::future::ready(Ok(Value::Null)))
    }
    fn undo(&self, _: String) -> sb_contracts::LocalFuture<'static, Result<(), AppError>> {
        self.undone.set(self.undone.get() + 1);
        Box::pin(std::future::ready(Ok(())))
    }
}

impl StageConsolidation for Merged {
    fn find_histogram_merges(&self) -> Result<Vec<String>, AppError> {
        Ok(self.logs.clone())
    }
    fn cycles(self: Rc<Self>) -> Rc<dyn ConsolidationEngine> {
        Rc::new(Cycles)
    }
}

struct Memory(ConsolidationInternals);

impl ConsolidationMemory for Memory {
    fn consolidation_internals(&self) -> Option<ConsolidationInternals> {
        Some(ConsolidationInternals {
            sqlite_db: self.0.sqlite_db.clone(),
            entries: self.0.entries.clone(),
            hnsw_store: self.0.hnsw_store.clone(),
            hnsw_write_mutex: self.0.hnsw_write_mutex.clone(),
            text_index: self.0.text_index.clone(),
        })
    }
}

#[derive(Default)]
struct Loop(RefCell<Vec<f64>>);

impl ConsolidationLoop for Loop {
    fn set_consolidation_engine(&self, _: Rc<dyn ConsolidationEngine>, idle_minutes: f64) {
        self.0.borrow_mut().push(idle_minutes);
    }
}

/// An embedder that answers one vector and keeps what it was asked.
#[derive(Default)]
struct Embedder(RefCell<Vec<Vec<String>>>);

impl EmbeddingIdentitySource for Embedder {}

#[async_trait::async_trait(?Send)]
impl IEmbeddingProvider for Embedder {
    fn name(&self) -> String {
        "invented".to_owned()
    }
    fn dimensions(&self) -> f64 {
        4.0
    }
    async fn embed(&self, texts: Vec<JsString>) -> Result<EmbeddingBatch, AppError> {
        self.0
            .borrow_mut()
            .push(texts.iter().map(JsString::to_string_lossy).collect());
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

/// What one run of the consolidation stage left.
struct Consolidated {
    options: ConsolidationEngineOptions,
    idle: Vec<f64>,
    wired: bool,
    returned: bool,
    logger: &'static Logger,
    notices: Vec<String>,
    undone: u32,
    wire_asked: usize,
}

fn consolidated(
    merges: &'static [&'static str],
    embedder: Option<Rc<Embedder>>,
    after: impl AsyncFnOnce(Consolidated) + 'static,
) {
    run(async move {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let mut memory_config = default_memory_config();
        memory_config.db_path = format!("{root}/agentdb");
        memory_config.dimensions = 8.0;
        memory_config.quantization_type = QuantizationType::None;
        memory_config.enable_auto_tiering = false;
        let memory = AgentDbMemory::new(memory_config, sb_sqlite::Db::spawn().unwrap());
        memory.initialize().await.unwrap();
        let mut config = agents::agents_config(&root);
        config.memory.consolidation.enabled = true;
        config.memory.consolidation.idle_minutes = 10.0;
        config.memory.consolidation.threshold = 0.8;
        config.memory.decay.exempt_domains = vec!["identity".to_owned()];
        let storage = agents::daemon_storage(&root);
        let daemon_context = agents::daemon_context(&storage, &config);
        let logger = stage::logger(&root);
        let notices: Rc<RefCell<Vec<String>>> = Rc::default();
        let undone: Rc<Cell<u32>> = Rc::default();
        let heartbeat: Rc<Loop> = Rc::default();
        let seen: Rc<RefCell<Option<ConsolidationEngineOptions>>> = Rc::default();
        let (kept, counted) = (seen.clone(), undone.clone());
        let deps = MemoryConsolidationStageDeps {
            create_memory_consolidation_engine: Some(Box::new(move |options| {
                *kept.borrow_mut() = Some(options);
                Ok(Rc::new(Merged {
                    logs: merges.iter().map(|log| (*log).to_owned()).collect(),
                    undone: counted.clone(),
                }) as Rc<dyn StageConsolidation>)
            })),
        };
        let told = notices.clone();
        let result = initialize_memory_consolidation_stage(
            MemoryConsolidationParams {
                config: Rc::new(config),
                logger,
                memory_manager: Some(Rc::new(Memory(memory.get_consolidation_internals()))),
                db: sb_sqlite::Db::spawn().unwrap(),
                cached_embedding_provider: embedder
                    .map(|embedder| embedder as Rc<dyn BootEmbedder>),
                provider_manager: providers.manager.clone(),
                learning_event_bus: None,
                heartbeat_loop: heartbeat.clone(),
                daemon_context: daemon_context.clone(),
                tier_router: None,
                on_degraded: Some(Rc::new(move |notice: &str| {
                    told.borrow_mut().push(notice.to_owned());
                })),
                env: Default::default(),
            },
            &deps,
        )
        .await;
        let options = seen.borrow_mut().take().unwrap();
        let left = Consolidated {
            options,
            idle: heartbeat.0.borrow().clone(),
            wired: daemon_context.borrow().consolidation_engine.is_some(),
            returned: result.consolidation_engine.is_some(),
            logger,
            notices: notices.borrow().clone(),
            undone: undone.get(),
            wire_asked: providers.wire.asked.borrow().len(),
        };
        after(left).await;
        providers.manager.shutdown();
        memory.shutdown().await.unwrap();
    });
}

fn warns_of_no_merging(logger: &Logger) -> bool {
    logger.ring_buffer().iter().any(|line| {
        line.level == Level::Warn
            && line
                .message
                .to_string_lossy()
                .contains("will not merge anything")
    })
}

#[test]
fn consolidation_without_an_embedding_provider_is_wired_and_given_no_stand_in_embedder() {
    consolidated(&[], None, async |stage| {
        let refused = (stage.options.generate_embedding)("abc".into())
            .await
            .unwrap_err();
        assert!(
            refused.message.contains("embedding provider"),
            "{}",
            refused.message
        );
        assert!(warns_of_no_merging(stage.logger));
        assert_eq!(stage.wire_asked, 0);
        let summary = (stage.options.summarize_with_llm)(vec!["a".into(), "b".into()])
            .await
            .unwrap();
        // The reply of the invented provider.
        assert_eq!(summary.summary, "done");
        assert_eq!(stage.idle, [10.0]);
        assert!(stage.wired);
        assert!(stage.returned);
        let initialized = logged(
            stage.logger,
            Level::Info,
            "Memory consolidation engine initialized",
        );
        assert!(
            initialized[0].contains("\"idleMinutes\":10"),
            "{initialized:?}"
        );
    });
}

#[test]
fn consolidation_summaries_are_embedded_with_the_embedding_provider_when_there_is_one() {
    let embedder: Rc<Embedder> = Rc::default();
    let asked = embedder.clone();
    consolidated(&[], Some(embedder), async move |stage| {
        let vector = (stage.options.generate_embedding)("abc".into())
            .await
            .unwrap();
        assert_eq!(vector, [0.5; 4]);
        assert_eq!(*asked.0.borrow(), [["abc".to_owned()]]);
        assert!(!warns_of_no_merging(stage.logger));
    });
}

#[test]
fn undo_is_offered_for_the_merges_an_earlier_version_made_and_none_is_undone() {
    consolidated(&["log-3", "log-2", "log-1"], None, async |stage| {
        assert_eq!(stage.undone, 0);
        assert_eq!(stage.notices.len(), 1);
        let notice = &stage.notices[0];
        assert!(notice.contains("3 earlier merges"), "{notice}");
        assert!(notice.contains("memory:consolidation-undo"), "{notice}");
        // Newest first: a merge of a summary must be undone before that summary's own.
        let at = |log: &str| notice.find(log).unwrap();
        assert!(
            at("log-3") < at("log-2") && at("log-2") < at("log-1"),
            "{notice}"
        );
        assert!(stage.logger.ring_buffer().iter().any(|line| {
            let fields =
                sb_js::json::stringify(&Value::Object(line.meta.clone().unwrap_or_default()))
                    .unwrap();
            line.level == Level::Warn
                && line
                    .message
                    .to_string_lossy()
                    .contains("character-histogram")
                && fields.contains("\"logIds\":[\"log-3\",\"log-2\",\"log-1\"]")
        }));
    });
    consolidated(&[], None, async |stage| {
        assert!(stage.notices.is_empty(), "{:?}", stage.notices);
    });
}

// ── deployment ─────────────────────────────────────────────────────────────

#[derive(Default)]
struct Hooks(RefCell<Vec<Rc<dyn LoopDeployTrigger>>>);

impl DeployLoop for Hooks {
    fn set_deploy_trigger(&self, trigger: Rc<dyn LoopDeployTrigger>) {
        self.0.borrow_mut().push(trigger);
    }
    fn on_task_settled(&self, _: &str) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn deployment_is_wired_into_the_daemon_context_and_a_script_that_cannot_run_only_warns() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let mut config = agents::agents_config(&root);
        config.deployment.enabled = true;
        config.deployment.target_branch = "main".to_owned();
        config.deployment.script_path = Some("deploy.sh".to_owned());
        config.daemon.backoff.failure_threshold = 2.0;
        config.daemon.backoff.base_cooldown_ms = 1000.0;
        config.daemon.backoff.max_cooldown_ms = 10_000.0;
        let storage = agents::daemon_storage(&root);
        let daemon_context = agents::daemon_context(&storage, &config);
        let registry = Rc::new(sb_daemon::daemon::trigger_registry::TriggerRegistry::new());
        let hooks: Rc<Hooks> = Rc::default();
        let tasks = Rc::new(TaskStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/tasks.db"),
        ));
        tasks.initialize().unwrap();
        let task_manager = sb_tasks::tasks::task_manager::TaskManager::new(
            tasks,
            Rc::new(agents::Enqueued::default()),
            None,
        );
        let logger = stage::logger(&root);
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
                daemon_context: daemon_context.clone(),
                host: Rc::new(sb_proc::host::SystemHost::default()),
                env: Default::default(),
            },
            &DeploymentStageDeps {
                register_deploy_approval_bridge: Some(Box::new(|_, _, _| {})),
                ..DeploymentStageDeps::default()
            },
        )
        .await;

        assert_eq!(registry.count(), 1);
        assert_eq!(hooks.0.borrow().len(), 1);
        assert_eq!(task_manager.listener_count("task:completed"), 1);
        assert_eq!(task_manager.listener_count("task:failed"), 1);
        let context = daemon_context.borrow();
        assert!(Rc::ptr_eq(
            context.deployment_executor.as_ref().unwrap(),
            result.deployment_executor.as_ref().unwrap()
        ));
        assert!(context.readiness_checker.is_some());
        assert!(result.readiness_checker.is_some());
        assert!(context.deploy_trigger.is_some());
        assert!(result.deploy_trigger.is_some());
        let warned = logged(
            logger,
            Level::Warn,
            "Deployment script path validation failed at startup (will be re-validated at execution time)",
        );
        assert!(
            warned[0].contains("\"scriptPath\":\"deploy.sh\""),
            "{warned:?}"
        );
        let initialized = logged(logger, Level::Info, "Deployment subsystem initialized");
        assert!(
            initialized[0].contains("\"targetBranch\":\"main\""),
            "{initialized:?}"
        );
    });
}

// ── runtime intelligence ───────────────────────────────────────────────────

#[test]
fn runtime_intelligence_routing_and_consensus_come_up_with_the_catalog_set() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let logger = stage::logger(&root);
        let mut config = stage::config(&root, &[]);
        config.model_intelligence.enabled = true;
        config.model_intelligence.db_path = format!("{root}/model-intelligence.db");
        config.model_intelligence.provider_sources_path = format!("{root}/sources.json");
        let storage = sb_learning::learning::storage::learning_storage::LearningStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/learning.db"),
        );
        storage.initialize().unwrap();
        let wire: Rc<providers::Wire> = Rc::default();
        let http = wire.clone();
        let deps = RuntimeIntelligenceStageDeps {
            // The service's own, over a wire of this test: nothing leaves the machine.
            create_model_intelligence_service: Some(Box::new(move |hours, sources| {
                ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
                    refresh_hours: Some(hours),
                    provider_sources_path: Some(sources.to_owned()),
                    http: Some(http.clone()),
                    db: Some(sb_sqlite::Db::spawn().unwrap()),
                })
            })),
            ..RuntimeIntelligenceStageDeps::default()
        };
        let db_path = config.model_intelligence.db_path.clone();
        let result = initialize_runtime_intelligence_stage(
            RuntimeIntelligenceParams {
                config: Rc::new(config),
                logger,
                provider_manager: providers.manager.clone(),
                learning_storage: Some(storage),
                db: sb_sqlite::Db::spawn().unwrap(),
                provider_health: providers.health.clone(),
            },
            &deps,
        )
        .await;
        assert!(result.model_intelligence.is_some());
        assert!(result.provider_router.is_some());
        assert!(result.consensus_manager.is_some());
        assert!(result.confidence_estimator.is_some());
        // Initialized at its database, refreshing at once.
        assert!(std::path::Path::new(&db_path).exists());
        assert!(!wire.asked.borrow().is_empty());
        // The manager reads the service as its catalog.
        assert!(
            providers
                .manager
                .get_model_catalog_freshness("kimi")
                .is_some()
        );
        let router = logged(logger, Level::Info, "ProviderRouter initialized");
        assert!(router[0].contains("\"preset\":\"balanced\""), "{router:?}");
        let consensus = logged(logger, Level::Info, "ConsensusManager initialized");
        assert!(consensus[0].contains("\"mode\":\"auto\""), "{consensus:?}");
        providers.manager.shutdown();
    });
}

// ── tool chain synthesis ───────────────────────────────────────────────────

struct NoTools;

impl sb_learning::learning::chains::tool::ToolRegistry for NoTools {
    fn has(&self, _: &JsString) -> bool {
        false
    }
    fn get(&self, _: &JsString) -> Option<Rc<dyn ITool>> {
        None
    }
    fn get_metadata(&self, _: &JsString) -> Option<ToolMetadata> {
        None
    }
    fn register_or_update(&self, _: Rc<dyn ITool>, _: CompositeMetadata) -> Result<(), AppError> {
        Ok(())
    }
    fn unregister(&self, _: &JsString) -> bool {
        false
    }
    fn execute(
        &self,
        _: &JsString,
        _: sb_js::json::Object,
        _: ToolContext,
    ) -> sb_contracts::LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("no tool here"))))
    }
}

impl sb_learning::learning::chains::chain_manager::ChainToolHost for NoTools {
    fn add_tool(
        &self,
        _: Rc<dyn ITool>,
        _: Option<sb_learning::learning::chains::chain_manager::AddToolMetadata>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn remove_tool(&self, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn tool_chain_synthesis_is_started_and_takes_the_runtime_feedback() {
    run(async {
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let providers = providers::providers(&root, &["kimi"]);
        let logger = stage::logger(&root);
        let storage = sb_learning::learning::storage::learning_storage::LearningStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/learning.db"),
        );
        storage.initialize().unwrap();
        let mut config = stage::config(&root, &[]);
        config.tool_chain.enabled = true;
        config.tool_chain.max_age_days = 30.0;
        config.tool_chain.detection_interval_ms = 120_000.0;
        let synthesizer: Rc<RefCell<Option<Rc<ChainSynthesizer>>>> = Rc::default();
        let kept = synthesizer.clone();
        let chain_config = config.tool_chain.clone();
        let bus: sb_rt::Bus<LearningEvent> = sb_rt::Bus::new(|_| {}, sb_rt::date_now);
        let events = bus.clone();
        let deps = ToolChainStageDeps {
            create_chain_synthesizer: Some(Box::new(move |storage| {
                let made = Rc::new(ChainSynthesizer::new(
                    Rc::new(storage),
                    Rc::new(NoTools),
                    Rc::new(events.clone()),
                    chain_config.clone(),
                ));
                *kept.borrow_mut() = Some(made.clone());
                made
            })),
            ..ToolChainStageDeps::default()
        };
        let queue = LearningQueue::new(Default::default());
        let result = initialize_tool_chain_stage(
            ToolChainParams {
                config: Rc::new(config),
                logger,
                learning_storage: Some(storage),
                learning_event_bus: Some(bus.clone()),
                learning_queue: Some(queue.clone()),
                learning_pipeline: None,
                tool_registry: Rc::new(NoTools),
                provider_manager: providers.manager.clone(),
                orchestrator: Rc::new(NoTools),
            },
            &deps,
        )
        .await;
        assert!(result.chain_manager.is_some());
        assert!(
            synthesizer
                .borrow()
                .as_ref()
                .unwrap()
                .wired_provider()
                .is_some()
        );
        // The manager's start says what it loaded, on the process's logger.
        assert!(
            sb_log::logger::get_logger()
                .unwrap()
                .ring_buffer()
                .iter()
                .any(|line| line.message.to_string_lossy() == "ChainManager started")
        );
        assert_eq!(
            logged(logger, Level::Info, "Tool chain synthesis initialized").len(),
            1
        );
        // The queue is held by work that waits, so what comes next stays in sight.
        let held: sb_rt::Task<Result<(), AppError>> = sb_rt::Task::pending();
        let waiting = held.clone();
        queue.enqueue(Box::new(move || waiting), Default::default());
        assert_eq!(queue.stats().queued, 0.0);
        bus.emit(&LearningEvent::ChainExecuted(ChainExecutionEvent {
            chain_name: "demo".to_owned(),
            success: true,
            step_results: Vec::new(),
            total_duration_ms: 1.0,
            timestamp: sb_rt::date_now(),
            parallel_branches: None,
            cancelled_steps: None,
            rollback_report: None,
            forward_recovery: None,
        }));
        assert_eq!(queue.stats().queued, 1.0);
        held.settle(Ok(()));
        queue.shutdown(Default::default()).await;
        providers.manager.shutdown();
    });
}
