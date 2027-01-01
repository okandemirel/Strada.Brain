//! `initializeTaskRuntimeStage` and `selectUpdateNoticeChats` (`stage-runtime.ts`).

use std::any::Any;
use std::rc::Rc;

use sb_acceptance::campaign::acceptance::author::AcceptanceAuthor;
use sb_acceptance::campaign::acceptance::writer_select::{
    AcceptanceAuthorOptions, ConfiguredWriter, WriterProviderSource,
};
use sb_acceptance::campaign::build_status::{BuildStatusInput, build_build_status};
use sb_acceptance::campaign::campaign_status::CampaignStatusSnapshot;
use sb_acceptance::campaign::campaign_storage::{CampaignStorage, CampaignStorageOptions};
use sb_campaign::campaign::campaign_manager::manager::{
    Attach, CampaignManager, CampaignManagerOptions, CommandCaller, IndependentReviewer,
    VisionProvider,
};
use sb_campaign::campaign::campaign_planner::CampaignPlanner;
use sb_channels::channels::hub::hub_channel::HubMember;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{
    IChannelInteractive, IChannelRichMessaging, IChannelSender, IChannelStreaming,
    SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::daemon::real_tree_guardian::RealTreeGuardianSnapshot;
use sb_contracts::tasks::command_handler::{ChatCaller, ChatCommandGate};
use sb_contracts::tasks::orchestrator_contract::IOrchestrator;
use sb_contracts::traits::{CommandGate, TaskControl};
use sb_daemon::daemon::real_tree_guardian::{
    GuardianMessenger, RealTreeGuardian, RealTreeGuardianOptions,
};
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_log::sanitize_secrets;
use sb_proc::host::Host;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::selection::model_chooser::{ModelPick, SeatModel};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_providers::agents::review::codex_second_opinion::{
    CodexRunOptions, make_codex_spawn, run_codex_second_opinion,
};
use sb_providers::common::cli_process::SystemSpawnSync;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::{start, yield_now};
use sb_security::security::dm_policy::DMPolicy;
use sb_sqlite::Db;
use sb_tasks::tasks::background_executor::{
    BackgroundExecutor, BackgroundExecutorOptions, LeaseSource,
};
use sb_tasks::tasks::command_handler::{
    CampaignStatusSource, ChatInstanceStanding, ChatStandingSource, CommandHandler,
    CommandHandlerDeps, CommandHandlerOptions, GuardianStatusSource, ProviderRouterRef,
    chat_channel_access_from_config, chat_instance_authority,
};
use sb_tasks::tasks::message_router::{MessageRouter, MessageRouterOptions};
use sb_tasks::tasks::progress_reporter::{ProgressReporter, StagedRunResponses};
use sb_tasks::tasks::provider_bench_notice::announce_credential_bench;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::orchestrator_write_gate::ChatWork;
use sb_turn::agents::providers::selection::chosen_provider::{
    chosen_provider, chosen_vision_provider,
};

use crate::core::auto_updater::{AutoUpdater, AutoUpdaterOptions, BackgroundExecutorLike, Machine};
#[cfg(any(test, feature = "test-hooks"))]
use crate::core::bootstrap_stages::bootstrap_stages_types::CampaignBuilt;
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    CommandHandlerParams, MessageRouterParams, SharedIdentity, TaskRuntimeStageDeps,
    TaskRuntimeStageResult,
};
use crate::core::bootstrap_stages::device_installer::{
    DeviceSettings, HoldTarget, hold_to_owner_limits, make_device_installer,
};
use crate::core::channel_activity_registry::{ChannelActivityRegistry, ChatActivity};

use super::campaign_wiring::{
    make_build_player, make_campaign_messenger, make_run_player, make_run_playmode_suite,
    make_verify_compile, whole_playmode_suite,
};
use super::evidence::verdicts::build_evidence_from_tool_result;
use super::guardian_wiring::{make_guardian_play, make_guardian_verify};
use super::tools::StageTools;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

/// The orchestrator as this stage wires it.
pub trait TaskOrchestrator {
    /// The orchestrator the background executor runs tasks on.
    fn runner(&self) -> Rc<dyn IOrchestrator>;
    fn set_task_manager(&self, manager: Rc<dyn TaskControl>);
    fn set_command_gate(&self, gate: Rc<dyn CommandGate>);
}

pub struct TaskRuntimeParams {
    pub daemon_mode: bool,
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub orchestrator: Rc<dyn TaskOrchestrator>,
    pub provider_manager: Rc<ProviderManager>,
    pub channel: Rc<dyn HubMember>,
    pub dm_policy: Rc<DMPolicy>,
    pub user_profile_store:
        Option<Rc<sb_memory::memory::unified::user_profile_store::UserProfileStore>>,
    pub soul_loader: Rc<SoulLoader>,
    pub runtime_artifact_manager:
        Option<Rc<sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager>>,
    pub activity_registry: Rc<ChannelActivityRegistry>,
    pub goal_decomposer: Option<Rc<GoalDecomposer>>,
    pub goal_storage: Option<Rc<GoalStorage>>,
    pub identity_manager: Option<SharedIdentity>,
    pub provider_router: Option<Rc<dyn ProviderRouterRef>>,
    pub startup_notices: Vec<String>,
    pub metrics: Option<Rc<MetricsCollector>>,
    /// The tool registry, as the campaign and the guardian run tools.
    pub tools: Option<Rc<dyn StageTools>>,
    /// The same registry, as the owner's device limits are put on it.
    pub held_tools: Option<Rc<dyn HoldTarget>>,
    pub run_responses: Option<Rc<dyn StagedRunResponses>>,
    pub code_index: Option<sb_workspace::agents::multi::lease_code_index::CodeIndex>,
    pub provider_health: ProviderHealthRegistry,
    pub chat_work: ChatWork,
    /// The database thread of the task and campaign stores.
    pub db: Db,
    /// What the auto updater takes from the process; its environment is the campaign's too.
    pub machine: Machine,
}

/// Who hears an update notice: the chats active within the idle window, or, when there are
/// none, the most recent chat.
pub fn select_update_notice_chats(
    registry: &ChannelActivityRegistry,
    idle_window_ms: f64,
) -> Vec<ChatActivity> {
    let recent = registry.get_active_chat_ids(Some(idle_window_ms));
    if !recent.is_empty() {
        return recent;
    }
    let everyone = registry.get_active_chat_ids(Some(f64::INFINITY));
    let latest = everyone.into_iter().reduce(|best, chat| {
        if chat.last_activity > best.last_activity {
            chat
        } else {
            best
        }
    });
    latest.into_iter().collect()
}

/// The channel where only sending and its abilities are asked for.
pub(crate) struct CommandChannel(pub(crate) Rc<dyn HubMember>);

#[async_trait::async_trait(?Send)]
impl IChannelSender for CommandChannel {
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

    fn send_system_message<'a>(
        &'a self,
        chat_id: &'a str,
        text: &'a JsString,
    ) -> Option<LocalFuture<'a, Result<(), AppError>>> {
        self.0.send_system_message(chat_id, text)
    }

    fn bind_owner(&self, chat_id: &str, channel_type: &str) -> Option<Option<bool>> {
        self.0.bind_owner(chat_id, channel_type)
    }
}

impl Channel for CommandChannel {
    fn streaming(&self) -> Option<&dyn IChannelStreaming> {
        self.0.streaming()
    }

    fn rich_messaging(&self) -> Option<&dyn IChannelRichMessaging> {
        self.0.rich_messaging()
    }

    fn can_request_confirmation(&self, chat_id: &str) -> Option<bool> {
        self.0.can_request_confirmation(chat_id)
    }

    fn interactive(&self) -> Option<&dyn IChannelInteractive> {
        self.0.interactive()
    }
}

struct ChannelStanding(Rc<dyn HubMember>);

impl ChatStandingSource for ChannelStanding {
    fn instance_standing_of(&self, caller: &ChatCaller) -> Option<ChatInstanceStanding> {
        self.0
            .instance_standing_of(caller)
            .map(|standing| ChatInstanceStanding {
                facts: standing.facts,
                role: standing.role,
            })
    }
}

struct ExecutorActivity(BackgroundExecutor);

impl BackgroundExecutorLike for ExecutorActivity {
    fn has_running_tasks(&self) -> bool {
        self.0.has_running_tasks()
    }
}

struct Writers(Rc<ProviderManager>);

impl PickedProviders for Writers {
    fn chooses_models(&self) -> Option<bool> {
        PickedProviders::chooses_models(&*self.0)
    }

    fn get_active_info(&self, identity_key: &str) -> Result<Option<ActiveInfo>, AppError> {
        PickedProviders::get_active_info(&*self.0, identity_key)
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        PickedProviders::list_available(&*self.0)
    }

    fn can_build_picked(&self) -> bool {
        PickedProviders::can_build_picked(&*self.0)
    }

    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        PickedProviders::build_picked_provider(&*self.0, pick, baseline, order)
    }
}

impl WriterProviderSource for Writers {
    fn list_execution_candidates(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(self
            .0
            .list_execution_candidates(None)?
            .into_iter()
            .map(|c| AvailableProvider {
                name: c.name,
                default_model: Some(c.default_model),
            })
            .collect())
    }

    fn get_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self.0.get_provider_by_name(name, Some(model)))
    }

    fn get_primary_provider_by_name(
        &self,
        name: &str,
        model: &str,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(self.0.get_primary_provider_by_name(name, Some(model)))
    }

    fn allows_provider(&self, name: &str) -> Result<bool, AppError> {
        Ok(self.0.allows_provider(name))
    }
}

struct CampaignSource(Rc<CampaignManager>);

impl CampaignStatusSource for CampaignSource {
    #[cfg(any(test, feature = "test-hooks"))]
    fn layer_for_tests(&self) -> *const () {
        Rc::as_ptr(&self.0).cast()
    }

    fn describe_status(&self, chat_id: &str) -> Result<Option<CampaignStatusSnapshot>, AppError> {
        self.0
            .describe_status(Some(chat_id))
            .map_err(sb_campaign::Error::into_app)
    }

    fn revive_by_command(
        &self,
        chat_id: String,
        user_id: String,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        let manager = self.0.clone();
        Box::pin(async move {
            manager
                .revive_by_command(&chat_id, Some(&user_id))
                .await
                .map_err(sb_campaign::Error::into_app)
        })
    }

    fn cancel_by_command(
        &self,
        chat_id: &str,
        user_id: &str,
    ) -> Option<LocalFuture<'static, Result<bool, AppError>>> {
        let manager = self.0.clone();
        let (chat_id, user_id) = (chat_id.to_owned(), user_id.to_owned());
        Some(Box::pin(async move {
            manager
                .cancel_by_command(&chat_id, Some(&user_id))
                .await
                .map_err(sb_campaign::Error::into_app)
        }))
    }

    fn set_command_gate(&self, gate: ChatCommandGate) {
        self.0.set_command_gate(Some(Rc::new(
            move |caller: CommandCaller, command, args| {
                gate(
                    ChatCaller {
                        chat_id: caller.chat_id,
                        user_id: caller.user_id,
                        channel_type: caller.channel_type,
                    },
                    command,
                    args,
                )
            },
        )));
    }

    fn describe_rows(
        &self,
        chat_id: &str,
        milestone_id: Option<&str>,
    ) -> Option<Result<Option<JsString>, AppError>> {
        let milestone = milestone_id.map(JsString::from);
        Some(
            self.0
                .describe_rows(Some(chat_id), milestone.as_ref())
                .map_err(sb_campaign::Error::into_app),
        )
    }

    fn can_waive(&self) -> bool {
        true
    }

    fn waive_by_command(
        &self,
        chat_id: String,
        user_id: String,
        target: String,
        reason: String,
    ) -> LocalFuture<'static, Result<bool, AppError>> {
        let manager = self.0.clone();
        Box::pin(async move {
            manager
                .waive_by_command(
                    &chat_id,
                    &user_id,
                    &target.as_str().into(),
                    &reason.as_str().into(),
                )
                .await
                .map_err(sb_campaign::Error::into_app)
        })
    }

    fn rejudge_by_command(
        &self,
        chat_id: &str,
        campaign_id: Option<&str>,
    ) -> Option<Result<Option<JsString>, AppError>> {
        Some(
            self.0
                .rejudge_by_command(Some(chat_id), campaign_id)
                .map_err(sb_campaign::Error::into_app),
        )
    }
}

struct GuardianSource(Rc<RealTreeGuardian>);

impl GuardianStatusSource for GuardianSource {
    fn snapshot(&self) -> Result<RealTreeGuardianSnapshot, AppError> {
        Ok(self.0.snapshot())
    }
}

/// `void statusChannel.broadcastBuildStatus?.()`.
fn broadcast_build_status(channel: &Rc<dyn HubMember>) {
    let channel = channel.clone();
    start(async move {
        if let Some(sent) = channel.broadcast_build_status()
            && let Err(error) = sent.await
        {
            sb_rt::uncaught(sb_rt::Thrown(error.message));
        }
    });
}

pub async fn initialize_task_runtime_stage(
    params: TaskRuntimeParams,
    deps: &TaskRuntimeStageDeps,
) -> Result<TaskRuntimeStageResult, AppError> {
    let config = params.config.clone();
    let logger = params.logger;
    let channel = params.channel.clone();
    let project_root = config.unity_project_path.clone();
    let db_path = |name: &str| sb_js::path::join(&[config.memory.db_path.as_str(), name]);

    let daemon_event_bus = params
        .daemon_mode
        .then(|| match &deps.create_daemon_event_bus {
            Some(create) => create(),
            None => sb_contracts::core::event_bus::typed_event_bus(),
        });

    let task_db_path = db_path("tasks.db");
    let task_storage = match &deps.create_task_storage {
        Some(create) => create(&task_db_path),
        None => Rc::new(TaskStorage::new(params.db.clone(), task_db_path.clone())),
    };
    task_storage
        .initialize()
        .map_err(|error| AppError::new(error.to_string()))?;
    let _ = logger.info(
        "Task storage initialized",
        meta([("dbPath", task_db_path.as_str().into())]),
    );

    let lease_manager = sb_workspace::core::bootstrap_stages::workspace_lease_setup::workspace_lease_manager_or_none(
        &project_root,
        &|message: &str, fields| {
            let _ = logger.warn(message, Some(fields));
        },
        "Workspace isolation disabled for background executor",
        params.code_index.clone(),
    );

    let mut options = BackgroundExecutorOptions::new(
        params.orchestrator.runner(),
        params.provider_health.clone(),
    );
    options.concurrency_limit = Some(config.tasks.concurrency_limit);
    // The inactivity window stays strictly larger than one legitimately long LLM call.
    options.stream_initial_timeout_ms = Some(config.llm_stream_initial_timeout_ms);
    options.decomposer = params.goal_decomposer.clone();
    options.goal_storage = params.goal_storage.clone();
    // Asked for in the original although the executor reads neither it nor the channel.
    params.provider_manager.get_provider("")?;
    options.daemon_event_bus = daemon_event_bus.clone();
    options.workspace_lease_manager =
        lease_manager.map(|manager| Rc::new(manager) as Rc<dyn LeaseSource>);
    options.project_path = Some(project_root.clone());
    let background_executor = match &deps.create_background_executor {
        Some(create) => create(options),
        None => Rc::new(BackgroundExecutor::new(options)),
    };
    let task_manager = match &deps.create_task_manager {
        Some(create) => create(task_storage.clone(), background_executor.clone()),
        None => TaskManager::new(
            task_storage.clone(),
            Rc::new((*background_executor).clone()),
            params.goal_storage.clone(),
        ),
    };

    background_executor.set_task_manager(task_manager.clone());
    params.orchestrator.set_task_manager(task_manager.clone());
    task_manager
        .recover_on_startup()
        .map_err(sb_tasks::Error::into_app)?;
    {
        let channel = channel.clone();
        let tasks = task_manager.clone();
        // The listener lives as long as the registry: the unsubscriber is not kept.
        let _ = params
            .provider_health
            .on_credential_bench(Rc::new(move |event| {
                let (channel, tasks, event) = (channel.clone(), tasks.clone(), event.clone());
                start(async move {
                    let sender: Rc<dyn IChannelSender> = channel;
                    if let Err(error) =
                        announce_credential_bench(sender.as_ref(), tasks.as_ref(), &event).await
                    {
                        sb_rt::uncaught(sb_rt::Thrown(error.message));
                    }
                });
                Ok(())
            }));
    }
    if let Some(identity) = &params.identity_manager {
        let identity = identity.clone();
        task_manager.on("task:created", move |_| {
            identity.borrow_mut().increment_tasks();
            Ok(())
        });
    }

    let mut auto_updater = None;
    if config.auto_update.enabled {
        let updater = match &deps.create_auto_updater {
            Some(create) => create(
                config.clone(),
                params.activity_registry.clone(),
                background_executor.clone(),
            ),
            None => Rc::new(AutoUpdater::new(
                (&config.auto_update).into(),
                params.activity_registry.clone(),
                Rc::new(ExecutorActivity((*background_executor).clone())),
                params.machine.clone(),
                AutoUpdaterOptions::default(),
            )),
        };
        let registry = params.activity_registry.clone();
        let notified = channel.clone();
        let idle_timeout_min = config.auto_update.idle_timeout_min;
        updater.set_notify_fn(move |message: &JsString| {
            let safe = match sanitize_secrets(message.clone()) {
                Ok(safe) => safe,
                // The throw leaves the notify callback: nothing is sent.
                Err(error) => {
                    sb_rt::uncaught(sb_rt::Thrown(error.message));
                    return;
                }
            };
            let idle_window_ms = idle_timeout_min * 60.0 * 1000.0;
            for chat in select_update_notice_chats(&registry, idle_window_ms) {
                let (channel, safe) = (notified.clone(), safe.clone());
                start(async move {
                    // Failures are swallowed (`.catch(() => {})`).
                    match channel.send_system_message(&chat.chat_id, &safe) {
                        Some(sent) => {
                            let _ = sent.await;
                        }
                        None => {
                            let _ = channel.send_markdown(&chat.chat_id, &safe, None).await;
                        }
                    }
                });
            }
        });
        updater
            .init()
            .await
            .map_err(|error| AppError::new(error.to_string()))?;
        updater.schedule_checks();
        auto_updater = Some(updater);
    }

    let project_scope_fingerprint = match &deps.create_project_scope_fingerprint {
        Some(create) => Some(create(&project_root)),
        None => sb_learning::learning::project_scope::create_project_scope_fingerprint(Some(
            &project_root,
        )),
    };

    let command_handler = match &deps.create_command_handler {
        Some(create) => create(CommandHandlerParams {
            task_manager: task_manager.clone(),
            channel: channel.clone(),
            provider_manager: params.provider_manager.clone(),
            dm_policy: params.dm_policy.clone(),
            user_profile_store: params.user_profile_store.clone(),
            soul_loader: params.soul_loader.clone(),
            runtime_artifact_manager: params.runtime_artifact_manager.clone(),
            project_scope_fingerprint: project_scope_fingerprint.clone(),
            autonomous_default_enabled: config.autonomous_default_enabled,
            autonomous_default_hours: config.autonomous_default_hours,
        }),
        None => CommandHandler::new(CommandHandlerDeps {
            task_manager: task_manager.clone(),
            channel: Rc::new(CommandChannel(channel.clone())),
            provider_manager: Some(params.provider_manager.clone()),
            dm_policy: Some(params.dm_policy.clone()),
            user_profile_store: params.user_profile_store.clone().map(|store| store as _),
            soul_loader: Some(params.soul_loader.clone()),
            runtime_artifact_manager: params
                .runtime_artifact_manager
                .clone()
                .map(|manager| manager as _),
            project_scope_fingerprint: project_scope_fingerprint.clone(),
            heartbeat_loop: None,
            chat_work: params.chat_work.clone(),
            options: CommandHandlerOptions {
                autonomous_default_enabled: Some(config.autonomous_default_enabled),
                autonomous_default_hours: Some(config.autonomous_default_hours),
                // Chat channels that dispatch commands without the portal's gate learn who may
                // control the instance from their own allowlists.
                instance_authority: Some(chat_instance_authority(
                    chat_channel_access_from_config(&config),
                    Some(Rc::new(ChannelStanding(channel.clone()))),
                )),
            },
        }),
    };
    // "Full autonomy please" is `/autonomous on` in words: it asks the rule the command does.
    params
        .orchestrator
        .set_command_gate(command_handler.clone());
    if let Some(router) = &params.provider_router {
        command_handler.set_provider_router(router.clone());
    }
    command_handler.set_project_path(&project_root);

    let adapter: Rc<dyn sb_contracts::channels::channel_interface::IChannelAdapter> =
        channel.clone();
    let message_router = match &deps.create_message_router {
        Some(create) => create(MessageRouterParams {
            task_manager: task_manager.clone(),
            command_handler: command_handler.clone(),
            channel: adapter.clone(),
            startup_notices: params.startup_notices.clone(),
            burst_window_ms: config.tasks.message_burst_window_ms,
            max_burst_messages: config.tasks.message_burst_max_messages,
        }),
        None => MessageRouter::new(
            task_manager.clone(),
            command_handler.clone(),
            Some(channel.clone()),
            &params.startup_notices,
            MessageRouterOptions {
                burst_window_ms: config.tasks.message_burst_window_ms,
                max_burst_messages: config.tasks.message_burst_max_messages,
                metrics: params.metrics.clone(),
            },
            params.chat_work.clone(),
        ),
    };

    // The owner's device limits are not the campaign layer's to lose: a worker's
    // unity_install_player is held to them whether or not that layer comes up.
    let device_settings = DeviceSettings {
        device_id: config.campaign.device_id.clone(),
        allow_provisioning_updates: config.campaign.allow_provisioning_updates,
    };
    if let Some(held) = &params.held_tools {
        hold_to_owner_limits(held.as_ref(), &device_settings);
    }

    // The campaign layer is wired best-effort: it never blocks the boot.
    let mut campaign_manager: Option<Rc<CampaignManager>> = None;
    let wired: Result<(), AppError> = async {
        yield_now().await;
        let campaign_storage = Rc::new(
            CampaignStorage::new(
                params.db.clone(),
                &db_path("campaigns.db"),
                CampaignStorageOptions { read_only: false },
            )
            .map_err(|error| AppError::new(error.to_string()))?,
        );
        yield_now().await;
        yield_now().await;
        let scope = &config.campaign;
        let providers = params.provider_manager.clone();
        let health = params.provider_health.clone();
        let planner = Rc::new(CampaignPlanner::new(
            Some(chosen_provider(providers.clone(), WorkloadType::Planning)?),
            Some(config.streaming_enabled),
            health.clone(),
        ));
        // A provider that claims vision on its own capabilities, never the fallback chain.
        let vision_provider =
            chosen_vision_provider(providers.clone())?.map(|seat| VisionProvider {
                provider: seat.provider,
                name: seat.name,
            });
        let after_send = channel.clone();
        let messenger = make_campaign_messenger(
            channel.clone(),
            Rc::new(move || broadcast_build_status(&after_send)),
        );
        // The newest gameplay frame travels with the delivery report when the channel can
        // carry files.
        let attach: Option<Attach> = channel.rich_messaging().map(|_| {
            let channel = channel.clone();
            let attach: Attach = Rc::new(move |chat_id: String, attachment| {
                let channel = channel.clone();
                Box::pin(async move {
                    match channel.rich_messaging() {
                        Some(rich) => rich.send_attachment(&chat_id, attachment).await,
                        None => Ok(()),
                    }
                })
            });
            attach
        });
        // The independent second opinion on every delivery report.
        let reviewer_env = params.machine.host.clone();
        // The CLI is looked up once, on first use.
        let spawn = make_codex_spawn(None, reviewer_env.clone(), Rc::new(SystemSpawnSync));
        let independent_reviewer: IndependentReviewer = Rc::new(move |root: String, prompt| {
            let host: Rc<dyn Host> = reviewer_env.clone();
            let spawn = spawn.clone();
            Box::pin(async move {
                let options = CodexRunOptions {
                    project_root: root,
                    prompt,
                    ..CodexRunOptions::default()
                };
                Ok(run_codex_second_opinion(options, spawn, host).await)
            })
        });
        let tools = params.tools.clone();
        let style = Rc::new(sb_unity::agents::style::style_analysis::StyleAnalysis::new(
            Some(chosen_provider(providers.clone(), WorkloadType::Analysis)?),
            Some(config.streaming_enabled),
        ));
        let healthy = health.clone();
        let writers: Rc<dyn WriterProviderSource> = Rc::new(Writers(providers.clone()));
        #[cfg(any(test, feature = "test-hooks"))]
        let writers = match &deps.wrap_writer_source {
            Some(wrap) => wrap(writers),
            None => writers,
        };
        let acceptance_author = Rc::new(AcceptanceAuthor::new(AcceptanceAuthorOptions {
            providers: writers,
            configured: scope.acceptance_writer.as_ref().map(|w| ConfiguredWriter {
                provider: w.provider.clone(),
                model: w.model.clone(),
            }),
            is_healthy: Rc::new(move |name: &str| healthy.is_available(name)),
            streaming: Some(config.streaming_enabled),
        }));
        let env: Env = params.machine.env.clone();
        #[cfg(any(test, feature = "test-hooks"))]
        let (seen_planner, seen_style, seen_author, seen_storage) = (
            planner.clone(),
            style.clone(),
            acceptance_author.clone(),
            campaign_storage.clone(),
        );
        #[cfg(any(test, feature = "test-hooks"))]
        let seen_vision = vision_provider.as_ref().map(|seat| seat.provider.clone());
        let options = CampaignManagerOptions {
            storage: campaign_storage,
            planner,
            implementation_revive_delay_ms: None,
            vision_provider,
            task_manager: task_manager.clone(),
            messenger,
            attach,
            independent_reviewer: Some(independent_reviewer),
            project_root: project_root.clone(),
            // The delivery gate asks the compiler, not the agent's report.
            verify_compile: tools.clone().map(make_verify_compile),
            receipts_expected: Some(tools.is_some()),
            // The campaign builds the player itself and reads the tool's own verdict.
            build_player: tools.clone().map(make_build_player),
            run_player: tools.clone().map(make_run_player),
            device_installer: tools.clone().map(|tools| {
                make_device_installer(
                    tools,
                    params.held_tools.as_deref().unwrap_or(&NothingHeld),
                    device_settings.clone(),
                    Some(Rc::new(build_evidence_from_tool_result)),
                )
            }),
            // The final sprint's suite proof is a run the campaign makes itself.
            run_playmode_suite: tools
                .clone()
                .map(|tools| whole_playmode_suite(make_run_playmode_suite(tools))),
            style_analysis: Some(style),
            scope_gate_mode: Some(scope.scope_gate),
            max_requirement_rows: Some(scope.max_requirement_rows),
            acceptance_author: Some(acceptance_author),
            run_acceptance_suite: tools.clone().map(make_run_playmode_suite),
            max_milestone_attempts: None,
            max_draft_attempts: None,
            approval_timeout_ms: None,
            retry_adoption_grace_ms: None,
            completed_settle_delay_ms: None,
            milestone_time_box_ms: None,
            project_lock_timeout_ms: None,
            delivery_resume_delay_ms: None,
            health,
            env,
            db: params.db.clone(),
            random: Rc::new(sb_channels::channels::message_queue::math_random),
        };
        #[cfg(any(test, feature = "test-hooks"))]
        let seen = (
            options.max_requirement_rows,
            options.run_acceptance_suite.clone(),
            options.device_installer.clone(),
        );
        let manager = CampaignManager::new(options);
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(observe) = &deps.observe_campaign {
            let (max_requirement_rows, run_acceptance_suite, device_installer) = seen;
            observe(CampaignBuilt {
                manager: manager.clone(),
                planner: seen_planner,
                style_analysis: seen_style,
                acceptance_author: seen_author,
                vision_provider: seen_vision,
                storage: seen_storage,
                max_requirement_rows,
                run_acceptance_suite,
                device_installer,
            });
        }
        campaign_manager = Some(manager.clone());
        manager.attach_events();
        // Each campaign task's runs are held to its own GDD.
        let design_docs = manager.clone();
        background_executor.set_campaign_design_docs(Rc::new(move |campaign_id: &str| {
            design_docs
                .design_doc_of(campaign_id)
                .map_err(sb_campaign::Error::into_app)
        }));
        message_router.set_campaign_manager(manager.clone());
        // Re-attach campaigns that were mid-sprint when the process last stopped.
        let resumed = manager.clone();
        start(async move {
            if let Err(error) = resumed.resume_active().await {
                let _ = logger.warn(
                    "Campaign resume failed",
                    meta([("error", error.into_app().message.as_str().into())]),
                );
            }
        });
        let _ = logger.info("Campaign layer initialized", None);
        Ok(())
    }
    .await;
    if let Err(error) = wired {
        let _ = logger.warn(
            "Campaign layer disabled",
            meta([("error", error.message.as_str().into())]),
        );
    }

    // Real-tree guardian: the detect-and-fix loop for the project the user opens.
    let mut real_tree_guardian: Option<Rc<RealTreeGuardian>> = None;
    if let Some(tools) = params.tools.clone()
        && !project_root.is_empty()
    {
        yield_now().await;
        let tasks = task_manager.clone();
        let speaker = channel.clone();
        let messenger: GuardianMessenger = Rc::new(move |chat_id: String, text: JsString| {
            let (tasks, channel) = (tasks.clone(), speaker.clone());
            Box::pin(async move {
                // Notices go to wherever a person most recently talked.
                let target = tasks
                    .find_latest_user_chat()
                    .map_err(sb_tasks::Error::into_app)?
                    .map_or(chat_id, |chat| chat.chat_id);
                let safe = sanitize_secrets(text).map_err(|e| AppError::new(e.message))?;
                channel.send_markdown(&target, &safe, None).await?;
                broadcast_build_status(&channel);
                Ok(())
            })
        });
        let guardian = Rc::new(RealTreeGuardian::new(RealTreeGuardianOptions {
            task_manager: task_manager.clone(),
            project_root: project_root.clone(),
            verify: make_guardian_verify(tools.clone()),
            play: Some(make_guardian_play(tools)),
            messenger: Some(messenger),
            chat_id: None,
            interval_ms: None,
            now: None,
            first_check_delay_ms: None,
            write_back_check_delay_ms: None,
        }));
        // Every lease written back into the project earns a prompt verdict.
        let noted = guardian.clone();
        background_executor.set_workspace_committed_listener(Some(Rc::new(move |info| {
            noted.note_write_back(&format!("write-back of {}", info.task_id));
            Ok(())
        })));
        guardian.start();
        let _ = logger.info("Real-tree guardian started", None);
        real_tree_guardian = Some(guardian);
    }

    // `/campaign`, `/measure`, `/guardian` on every channel; the campaign card on the portal.
    command_handler.set_campaign_manager(
        campaign_manager
            .clone()
            .map(|m| Rc::new(CampaignSource(m)) as Rc<dyn CampaignStatusSource>),
    );
    command_handler.set_real_tree_guardian(
        real_tree_guardian
            .clone()
            .map(|g| Rc::new(GuardianSource(g)) as Rc<dyn GuardianStatusSource>),
    );
    // The future is not polled: it only says that the channel has a status card.
    if channel.broadcast_build_status().is_some() {
        yield_now().await;
        channel.set_build_status_provider(status_provider(
            campaign_manager.clone(),
            real_tree_guardian.clone(),
            project_root.clone(),
        ));
    }

    let progress_reporter = match &deps.create_progress_reporter {
        Some(create) => create(
            adapter,
            task_manager.clone(),
            config.clone(),
            params.run_responses.clone(),
        ),
        None => ProgressReporter::new(
            adapter,
            task_manager.clone(),
            Some(config.interaction.clone()),
            Some(
                sb_engine::agent_core::engine::setup::run_context::progress_language(
                    config.language.as_str(),
                ),
            ),
            params.run_responses.clone(),
        ),
    };

    Ok(TaskRuntimeStageResult {
        daemon_event_bus,
        task_storage,
        background_executor,
        task_manager,
        auto_updater,
        project_scope_fingerprint,
        command_handler,
        message_router,
        progress_reporter,
        campaign: campaign_manager.clone(),
        campaign_manager: campaign_manager
            .map(|m| m as Rc<dyn sb_contracts::traits::CampaignControl>),
        real_tree_guardian,
    })
}

/// The stand-in for a registry nobody can hold limits on.
struct NothingHeld;

impl HoldTarget for NothingHeld {
    fn tool(&self, _name: &str) -> Option<Rc<dyn ITool>> {
        None
    }

    fn replace_tool(&self, _tool: &Rc<dyn ITool>, _held: Rc<dyn ITool>) {}
}

fn status_provider(
    campaign: Option<Rc<CampaignManager>>,
    guardian: Option<Rc<RealTreeGuardian>>,
    project_root: String,
) -> Rc<dyn Any> {
    let provider: sb_web::channels::web::channel::BuildStatusProvider =
        Rc::new(move |measure: bool| {
            let campaign = campaign.clone();
            let guardian = guardian.clone();
            let project_root = project_root.clone();
            Box::pin(async move {
                let status = build_build_status(BuildStatusInput {
                    campaign: match &campaign {
                        Some(manager) => manager
                            .describe_status(None)
                            .map_err(sb_campaign::Error::into_app)?,
                        None => None,
                    },
                    guardian: guardian.as_ref().map(|guardian| guardian.snapshot()),
                    project_root: Some(project_root),
                    measure,
                    // Read from its row on every status, so a restarted daemon serves the same
                    // package.
                    delivery_packages: campaign
                        .as_ref()
                        .map(|manager| manager.describe_delivery_packages(None, None)),
                    measurer: None,
                    now: None,
                })
                .await
                .map_err(|error| AppError::new(error.message.to_string()))?;
                // The original's provider returns the promise of `buildBuildStatus` from an
                // async arrow: taking it over costs two more turns before the caller goes on.
                yield_now().await;
                yield_now().await;
                Ok(status.to_value())
            })
        });
    Rc::new(provider)
}
