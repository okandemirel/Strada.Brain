//! `src/core/bootstrap-stages.test.ts`: `initializeTaskRuntimeStage`. A factory builds the
//! real collaborator and keeps it; a call the original watches on a mock is read off it.

#![allow(
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::field_reassign_with_default
)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
#[path = "w10_boot3_support/mod.rs"]
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_acceptance::campaign::campaign_storage::StoredCampaign;
use sb_acceptance::campaign::model::{Campaign, CampaignState, DeliveryState};
use sb_app::core::auto_updater::{
    AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, Machine,
};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    CampaignBuilt, TaskRuntimeStageDeps, TaskRuntimeStageResult,
};
use sb_app::core::bootstrap_stages::stage_runtime::task_runtime::{
    TaskOrchestrator, TaskRuntimeParams, initialize_task_runtime_stage,
};
use sb_app::core::channel_activity_registry::ChannelActivityRegistry;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{RoutingDecision, RoutingPreset};
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter, InstanceStanding};
use sb_contracts::channels::web::instance_access::{InstanceFacts, InstanceRole};
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::{CommandGate, TaskControl};
use sb_js::JsString;
use sb_log::Level;
use sb_log::runtime_paths::Env;
use sb_proc::host::SystemHost;
use sb_records::tasks::chat_work_store::ChatWorkStore;
use sb_records::tasks::task_storage::TaskStorage;
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::BackgroundExecutor;
use sb_tasks::tasks::command_handler::{CommandBudget, ProviderRouterRef};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use support::{global_logger, messages, until};
use w10_boot3_support::{TempDir, resolved, run};

/// A portal-like channel: it says who a `web` caller is.
#[derive(Default)]
struct Portal {
    texts: RefCell<Vec<(String, String)>>,
    markdown: RefCell<Vec<(String, String)>>,
}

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
        self.texts
            .borrow_mut()
            .push((chat_id.to_owned(), text.to_string_lossy()));
        Ok(())
    }
    async fn send_markdown(
        &self,
        chat_id: &str,
        markdown: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.markdown
            .borrow_mut()
            .push((chat_id.to_owned(), markdown.to_string_lossy()));
        Ok(())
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

struct Unused;

impl IOrchestrator for Unused {
    fn create_agent_core_port(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
    fn get_agent_core_clock(&self) -> Result<Rc<dyn std::any::Any>, AppError> {
        Err(AppError::new("no task runs here"))
    }
}

/// Keeps what the stage wires into the orchestrator.
#[derive(Default)]
struct Orchestration {
    managers: RefCell<Vec<Rc<dyn TaskControl>>>,
    gates: RefCell<Vec<Rc<dyn CommandGate>>>,
}

impl TaskOrchestrator for Orchestration {
    fn runner(&self) -> Rc<dyn IOrchestrator> {
        Rc::new(Unused)
    }
    fn set_task_manager(&self, manager: Rc<dyn TaskControl>) {
        self.managers.borrow_mut().push(manager);
    }
    fn set_command_gate(&self, gate: Rc<dyn CommandGate>) {
        self.gates.borrow_mut().push(gate);
    }
}

struct Idle;

impl BackgroundExecutorLike for Idle {
    fn has_running_tasks(&self) -> bool {
        false
    }
}

struct Router;

impl ProviderRouterRef for Router {
    fn preset(&self) -> Result<String, AppError> {
        Ok("balanced".to_owned())
    }
    fn set_preset(&self, _: RoutingPreset) -> Result<(), AppError> {
        Ok(())
    }
    fn recent_decisions(&self, _: f64, _: &str) -> Result<Vec<RoutingDecision>, AppError> {
        Ok(Vec::new())
    }
}

/// The same object, behind whichever interface.
fn same<A: ?Sized, B: ?Sized>(a: &Rc<A>, b: &Rc<B>) -> bool {
    Rc::as_ptr(a).cast::<u8>() == Rc::as_ptr(b).cast::<u8>()
}

type Made<T> = Rc<RefCell<Option<Rc<T>>>>;

struct Project {
    root: String,
    db: Db,
    providers: providers::Providers,
    channel: Rc<Portal>,
    orchestration: Rc<Orchestration>,
    activity: Rc<ChannelActivityRegistry>,
    _dir: TempDir,
}

fn project() -> Project {
    global_logger();
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    for folder in ["Assets", "bin", "memory", "install/dist/core"] {
        std::fs::create_dir_all(format!("{root}/{folder}")).unwrap();
    }
    Project {
        providers: providers::providers(&root, &["kimi"]),
        root,
        db: Db::spawn().unwrap(),
        channel: Rc::default(),
        orchestration: Rc::default(),
        activity: Rc::new(ChannelActivityRegistry::new(None, None, None)),
        _dir: dir,
    }
}

impl Project {
    /// Nothing on the PATH: no external tool is found, let alone started.
    fn machine(&self) -> Machine {
        let env: Env = [
            ("HOME", self.root.clone()),
            ("PATH", format!("{}/bin", self.root)),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        Machine {
            env,
            host: Rc::new(SystemHost::default()),
            pid: f64::from(std::process::id()),
            module_dir: format!("{}/install/dist/core", self.root),
            terminate_self: Rc::new(|| {}),
        }
    }

    async fn stage(
        &self,
        daemon_mode: bool,
        notices: Vec<String>,
        router: Option<Rc<dyn ProviderRouterRef>>,
        logger: &'static sb_log::logger::Logger,
        identity: Option<sb_app::core::bootstrap_stages::bootstrap_stages_types::SharedIdentity>,
        deps: &TaskRuntimeStageDeps,
    ) -> TaskRuntimeStageResult {
        let mut config = stage::config(&self.root, &[]);
        config.auto_update.enabled = daemon_mode;
        std::fs::create_dir_all(&config.memory.db_path).unwrap();
        let chat_work: ChatWork = {
            let connection = self.db.open(":memory:").unwrap();
            let store = Rc::new(ChatWorkStore::new(self.db.clone(), connection).unwrap());
            Rc::new(move || Ok(store.clone()))
        };
        initialize_task_runtime_stage(
            TaskRuntimeParams {
                daemon_mode,
                config: Rc::new(config),
                logger,
                orchestrator: self.orchestration.clone(),
                provider_manager: self.providers.manager.clone(),
                channel: self.channel.clone(),
                dm_policy: Rc::new(sb_security::security::dm_policy::DMPolicy::new()),
                user_profile_store: None,
                soul_loader: sb_prompt::agents::soul::soul_loader::SoulLoader::new(
                    &self.root,
                    Default::default(),
                ),
                runtime_artifact_manager: None,
                activity_registry: self.activity.clone(),
                goal_decomposer: None,
                goal_storage: None,
                identity_manager: identity,
                provider_router: router,
                startup_notices: notices,
                metrics: None,
                tools: None,
                held_tools: None,
                run_responses: None,
                code_index: None,
                provider_health: self.providers.health.clone(),
                chat_work,
                db: self.db.clone(),
                machine: self.machine(),
            },
            deps,
        )
        .await
        .unwrap()
    }
}

fn campaign(root: &str) -> Campaign {
    Campaign {
        id: "invented-campaign".into(),
        chat_id: "chat-1".into(),
        channel_type: "web".into(),
        user_id: "owner".into(),
        conversation_id: None,
        project_root: root.into(),
        state: CampaignState::Executing,
        idea_text: None,
        started_from: None,
        gdd_path: None,
        gdd_to_confirm: None,
        plan_coverage: None,
        gdd_text: None,
        gdd_sha256: None,
        gdd_revision: None,
        draft_task_id: None,
        draft_attempts: 0.0,
        draft_deferred_since: None,
        milestones: Vec::new(),
        current_milestone: 0.0,
        created_at: sb_rt::date_now(),
        updated_at: sb_rt::date_now(),
        last_error: None,
        auto_revive_at: None,
        stop_requested_at: None,
        stop_generation: None,
        requirements: None,
        requirements_unreadable: None,
        check_faults: None,
        scope_gate_since: None,
        delivery: DeliveryState::default(),
    }
}

#[test]
fn initializes_task_runtime_updater_and_message_routing_from_shared_dependencies() {
    run(async {
        let project = project();
        let root = project.root.clone();
        let db = project.db.clone();
        let logger = stage::logger(&root);
        let identity = {
            let mut manager = sb_records::identity::identity_state::IdentityStateManager::new(
                Db::spawn().unwrap(),
                format!("{root}/identity.db"),
                None,
            )
            .with_strada_home(format!("{root}/strada-home"));
            manager.initialize().unwrap();
            Rc::new(RefCell::new(manager))
        };

        let storage: Made<TaskStorage> = Rc::default();
        let executor: Made<BackgroundExecutor> = Rc::default();
        let manager: Made<TaskManager> = Rc::default();
        let updater: Made<AutoUpdater> = Rc::default();
        let messages_router: Made<MessageRouter> = Rc::default();
        let handlers: Made<sb_tasks::tasks::command_handler::CommandHandler> = Rc::default();
        let bus: Rc<RefCell<Option<sb_rt::Bus<sb_contracts::daemon::daemon_events::DaemonEvent>>>> =
            Rc::default();
        let built: Rc<RefCell<Option<CampaignBuilt>>> = Rc::default();
        let storage_path: Rc<RefCell<String>> = Rc::default();
        let mut deps = TaskRuntimeStageDeps::default();
        deps.create_task_storage = Some(Box::new({
            let (kept, db, path) = (storage.clone(), db.clone(), storage_path.clone());
            move |at| {
                *path.borrow_mut() = at.to_owned();
                // A task a previous run left executing.
                let seed = TaskStorage::new(db.clone(), at);
                seed.initialize().unwrap();
                drop(seed);
                let handle = db.open(at).unwrap();
                db.with(&handle, |c| {
                    Ok(c.execute_batch(
                        "INSERT INTO tasks (id, chat_id, channel_type, title, status, prompt, \
                         created_at, updated_at) VALUES ('task-left', 'chat-1', 'web', 'left', \
                         'executing', 'left behind', 1, 1)",
                    )?)
                })
                .unwrap();
                // Not initialized here: the stage does that.
                let made = Rc::new(TaskStorage::new(db.clone(), at));
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.create_daemon_event_bus = Some(Box::new({
            let kept = bus.clone();
            move || {
                let made = sb_contracts::core::event_bus::typed_event_bus();
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.create_background_executor = Some(Box::new({
            let kept = executor.clone();
            move |options| {
                let made = Rc::new(BackgroundExecutor::new(options));
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.create_task_manager = Some(Box::new({
            let kept = manager.clone();
            move |storage, executor| {
                let made = TaskManager::new(storage, Rc::new((*executor).clone()), None);
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.create_auto_updater = Some(Box::new({
            let (kept, machine, root) = (updater.clone(), project.machine(), root.clone());
            move |config, registry, _| {
                let made = Rc::new(AutoUpdater::new(
                    (&config.auto_update).into(),
                    registry,
                    Rc::new(Idle),
                    machine.clone(),
                    AutoUpdaterOptions {
                        install_root: Some(format!("{root}/install")),
                        global_npm_root_resolver: Some(Rc::new(|| None)),
                        command_runner: Some(Rc::new(
                            |_: &str, _: &[String], _, _: Option<&str>| {
                                let done = sb_rt::Task::pending();
                                done.settle(Ok(String::new()));
                                done
                            },
                        )),
                        state_root: Some(format!("{root}/state")),
                        ..AutoUpdaterOptions::default()
                    },
                ));
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.create_project_scope_fingerprint = Some(Box::new(|_| "scope-123".into()));
        deps.create_command_handler = Some(Box::new({
            let (kept, db) = (handlers.clone(), db.clone());
            move |params| {
                let connection = db.open(":memory:").unwrap();
                let work = Rc::new(ChatWorkStore::new(db.clone(), connection).unwrap());
                let made = sb_tasks::tasks::command_handler::CommandHandler::new(
                    sb_tasks::tasks::command_handler::CommandHandlerDeps {
                        task_manager: params.task_manager,
                        channel: Rc::new(Portal::default()),
                        provider_manager: Some(params.provider_manager),
                        dm_policy: Some(params.dm_policy),
                        user_profile_store: None,
                        soul_loader: Some(params.soul_loader),
                        runtime_artifact_manager: None,
                        project_scope_fingerprint: params.project_scope_fingerprint,
                        heartbeat_loop: None,
                        chat_work: Rc::new(move || Ok(work.clone())),
                        options: Default::default(),
                    },
                );
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.create_message_router = Some(Box::new({
            let (kept, channel, db) =
                (messages_router.clone(), project.channel.clone(), db.clone());
            move |params| {
                let connection = db.open(":memory:").unwrap();
                let work = Rc::new(ChatWorkStore::new(db.clone(), connection).unwrap());
                let made = MessageRouter::new(
                    params.task_manager,
                    params.command_handler,
                    Some(channel.clone()),
                    &params.startup_notices,
                    MessageRouterOptions {
                        burst_window_ms: params.burst_window_ms,
                        max_burst_messages: params.max_burst_messages,
                        metrics: None,
                    },
                    Rc::new(move || Ok(work.clone())),
                );
                *kept.borrow_mut() = Some(made.clone());
                made
            }
        }));
        deps.observe_campaign = Some(Box::new({
            let kept = built.clone();
            move |campaign| *kept.borrow_mut() = Some(campaign)
        }));

        let router: Rc<dyn ProviderRouterRef> = Rc::new(Router);
        let result = project
            .stage(
                true,
                vec!["boot notice".to_owned()],
                Some(router.clone()),
                logger,
                Some(identity.clone()),
                &deps,
            )
            .await;

        let storage = storage.borrow().clone().unwrap();
        let manager = manager.borrow().clone().unwrap();
        let executor = executor.borrow().clone().unwrap();
        let handler = handlers.borrow().clone().unwrap();
        let routed = messages_router.borrow().clone().unwrap();
        let updater = updater.borrow().clone().unwrap();

        assert!(storage_path.borrow().ends_with("tasks.db"));
        assert!(same(&executor.task_manager_for_tests().unwrap(), &manager));
        let managers = project.orchestration.managers.borrow().clone();
        assert_eq!(managers.len(), 1);
        assert!(same(&managers[0], &manager));
        let gates = project.orchestration.gates.borrow().clone();
        assert_eq!(gates.len(), 1);
        assert!(same(&gates[0], &handler));
        // Recovered on startup: the task left executing no longer is.
        let left = storage.load("task-left").unwrap().unwrap();
        assert_ne!(left.status.as_str(), "executing");
        // The identity counts what is created from here on.
        assert!(manager.listener_count("task:created") >= 1);
        let counted = identity.borrow().get_state().total_tasks;
        manager
            .submit("chat-1", "web", &"count me".into(), Default::default())
            .unwrap();
        assert_eq!(identity.borrow().get_state().total_tasks, counted + 1.0);
        assert_eq!(updater.started_for_tests(), (true, true));
        assert!(same(&handler.provider_router_for_tests().unwrap(), &router));

        // The campaign layer came up from these dependencies.
        assert!(
            !messages(logger, Level::Warn).contains(&"Campaign layer disabled".to_owned()),
            "{:?}",
            messages(logger, Level::Warn)
        );
        let campaigns = result.campaign_manager.clone().unwrap();
        assert!(messages(logger, Level::Info).contains(&"Campaign layer initialized".to_owned()));
        assert!(executor.has_campaign_design_docs_for_tests());
        assert!(same(
            &routed.campaign_manager_for_tests().unwrap(),
            &campaigns
        ));
        // Wired once each, and the command handler reads the same campaign layer.
        assert_eq!(handler.wirings_for_tests(), (1, 1));
        let built = built.borrow_mut().take().unwrap();
        assert!(same(&built.manager, &campaigns));
        built
            .storage
            .save(&StoredCampaign::from(campaign(&root)))
            .unwrap();
        let source = handler.campaign_source_for_tests().unwrap();
        let read = source.describe_status("chat-1").unwrap().unwrap();
        assert!(
            built
                .manager
                .describe_status(Some("chat-1"))
                .unwrap()
                .is_some()
        );
        assert_eq!(read.id, "invented-campaign");

        // The daemon bus is the factory's: they keep the same things.
        let made_bus = bus.borrow().clone().unwrap();
        let result_bus = result.daemon_event_bus.clone().unwrap();
        assert!(Rc::ptr_eq(
            &made_bus.attached::<u32>(),
            &result_bus.attached::<u32>()
        ));

        assert!(Rc::ptr_eq(&result.task_storage, &storage));
        assert!(Rc::ptr_eq(&result.background_executor, &executor));
        assert!(Rc::ptr_eq(&result.task_manager, &manager));
        assert!(Rc::ptr_eq(result.auto_updater.as_ref().unwrap(), &updater));
        assert_eq!(
            result.project_scope_fingerprint,
            Some(JsString::from("scope-123"))
        );
        assert!(Rc::ptr_eq(&result.command_handler, &handler));
        assert!(Rc::ptr_eq(&result.message_router, &routed));

        // The updater's notice goes to the recently active chat.
        project.activity.record_activity("web", "chat-1");
        updater.notify_for_tests(&"update available".into());
        let channel = project.channel.clone();
        until("the update notice", || {
            channel
                .markdown
                .borrow()
                .iter()
                .any(|(chat, text)| chat == "chat-1" && text == "update available")
        })
        .await;

        updater.shutdown();
        built.manager.dispose().unwrap().await;
        project.providers.manager.shutdown();
    });
}

/// Records the budget an owner set.
#[derive(Default)]
struct Budget(RefCell<Vec<f64>>);

impl CommandBudget for Budget {
    fn set_interactive_token_budget(&self, tokens: f64) -> Result<(), AppError> {
        self.0.borrow_mut().push(tokens);
        Ok(())
    }
}

fn caller(chat: &str, user: &str) -> ChatCaller {
    ChatCaller {
        chat_id: chat.to_owned(),
        user_id: Some(user.to_owned()),
        channel_type: Some("web".to_owned()),
    }
}

#[test]
fn builds_a_command_handler_that_asks_the_channel_how_a_caller_stands() {
    run(async {
        let project = project();
        let logger = stage::logger(&project.root);
        let built: Rc<RefCell<Option<CampaignBuilt>>> = Rc::default();
        let mut deps = TaskRuntimeStageDeps::default();
        deps.observe_campaign = Some(Box::new({
            let kept = built.clone();
            move |campaign| *kept.borrow_mut() = Some(campaign)
        }));
        let result = project
            .stage(false, Vec::new(), None, logger, None, &deps)
            .await;
        let handler = result.command_handler.clone();
        let budget = Rc::new(Budget::default());
        handler.set_unified_budget_manager(budget.clone());
        let said = |chat: &str, start: &str| {
            project
                .channel
                .texts
                .borrow()
                .iter()
                .any(|(to, text)| to == chat && text.starts_with(start))
        };

        let token = |chat: &str, user: &str| {
            CommandGate::handle(
                handler.as_ref(),
                chat.to_owned(),
                TaskCommand::Token,
                vec!["5000".into()],
                Some(user.to_owned()),
                Some("web".to_owned()),
            )
        };
        token("chat-g", "guest").await.unwrap();
        assert!(budget.0.borrow().is_empty());
        assert!(said(
            "chat-g",
            "Refused: guest identity guest may not change this instance's setup"
        ));
        token("chat-o", "owner").await.unwrap();
        assert_eq!(*budget.0.borrow(), [5000.0]);

        let gates = project.orchestration.gates.borrow().clone();
        assert_eq!(gates.len(), 1);
        project.channel.texts.borrow_mut().clear();
        let on = || vec!["on".to_owned()];
        let refused = gates[0]
            .command_gate(
                caller("chat-g", "guest"),
                TaskCommand::Autonomous,
                on().into_iter().map(Into::into).collect(),
            )
            .await
            .unwrap();
        assert!(refused);
        assert!(said(
            "chat-g",
            "Refused: guest identity guest may not control this instance"
        ));
        let refused = gates[0]
            .command_gate(
                caller("chat-o", "owner"),
                TaskCommand::Autonomous,
                on().into_iter().map(Into::into).collect(),
            )
            .await
            .unwrap();
        assert!(!refused);

        let layer = built.borrow_mut().take();
        if let Some(built) = layer {
            built.manager.dispose().unwrap().await;
        }
        drop(result);
        project.providers.manager.shutdown();
    });
}
