//! `bootstrap.ts` 2110-2544: the dashboard's daemon context, the message pipeline, the
//! workspace runtime, channel start-up and the shutdown handler.

use std::cell::RefCell;
use std::rc::Rc;

use sb_channels::channels::hub::hub_channel::HubMember;
use sb_contracts::AppError;
use sb_contracts::channels::channel_interface::WorkspaceBusEmitter;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::dashboard::workspace_events::{MonitorMoveTask, MonitorTaskRef, WorkspaceEvent};
use sb_js::JsString;
use sb_js::json::Value;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_rt::{Task, date_now, sleep, start};
use sb_speech::core::incoming_audio_transcription::transcribe_incoming_audio_message;
use sb_values::common::setup_contract::{PostSetupBootstrap, PostSetupBootstrapContext};
use sb_web::daemon::daemon_cli::DaemonContext;
use sb_web::dashboard::canvas_storage::CanvasStorage;
use sb_web::dashboard::server::DaemonWiring;
use sb_web::dashboard::task_workspace_bridge::TaskWorkspaceBridge;
use sb_web::dashboard::workspace_runtime_bridge::WorkspaceRuntimeBridge;

use super::agents::OrchestratorPhase;
use super::daemon::DaemonPhase;
use super::host::BootHost;
use super::intelligence::RunDependencies;
use super::providers::ProvidersPhase;
use super::tasks::TasksPhase;
use super::tools::ToolsPhase;
use super::vaults::VaultsPhase;
use crate::core::boot_report::{RefusedCopy, StradaMcpRuntimeStatusLike, VaultRetrieval};
use crate::core::bootstrap::task_feed::ManagerFeed;
use crate::core::bootstrap::workspace_runtime::{
    WorkspaceRuntimeParams, initialize_workspace_runtime,
};
use crate::core::bootstrap_profile_flush::{ClosedPersistence, FlushedProfiles};
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    DashboardPostBootStageDeps, StoppableServer,
};
use crate::core::bootstrap_stages::stage_finalization::{
    ChannelStartupParams, DashboardPostBootParams, finalize_channel_startup_stage,
    register_dashboard_post_boot_stage,
};
use crate::core::bootstrap_wiring::message_handler::{
    ChatBound, MessageHandlerParts, RouteRouter, RouteToAgent, Routing, Transcribe,
    UserActivitySink,
};
use crate::core::bootstrap_wiring::shutdown::{
    ShutdownOptions, async_step, create_shutdown_handler, sync_step,
};
use crate::core::bootstrap_wiring::{BootstrapDisposables, setup_cleanup, wire_message_handler};
use crate::core::promise::{resolved, started};
use crate::core::shutdown_handlers::ShutdownStep;
use sb_nodehost::core::strada_mcp_tool_loader::StradaMcpRuntimeStatus;
use sb_values::common::capability_contract::BootReport;
use sb_web::dashboard::monitor_bridge::Broadcast;

/// How long after setup the first delivery waits.
const POST_SETUP_BOOTSTRAP_DELAY_MS: f64 = 750.0;

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

/// Gives the dashboard the daemon, when the daemon ran and there is a dashboard.
pub fn give_dashboard_daemon(phase: &ProvidersPhase, tasks: &TasksPhase, daemon: &DaemonPhase) {
    let Some(dashboard) = &phase.dashboard else {
        return;
    };
    let config = &phase.config;
    let heartbeat = &daemon.heartbeat;
    dashboard.set_daemon_context(DaemonWiring {
        heartbeat_loop: Some(heartbeat.heartbeat_loop.clone() as _),
        registry: Some(heartbeat.trigger_registry.clone()),
        approval_queue: Some(heartbeat.approval_queue.clone()),
        webhook_triggers: Some(
            heartbeat
                .webhook_triggers
                .iter()
                .map(|(name, trigger)| (name.clone(), trigger.clone()))
                .collect(),
        ),
        webhook_secret: config.daemon.triggers.webhook_secret.clone(),
        webhook_rate_limit: Some(config.daemon.triggers.webhook_rate_limit.clone()),
        identity_manager: phase.runtime_state.identity_manager.clone(),
        capability_manifest: Some(
            sb_prompt::agents::context::strada_knowledge::build_capability_manifest(),
        ),
        startup_notices: Some(deduplicated(&phase.startup_notices.borrow())),
        daemon_storage: Some(heartbeat.daemon_storage.clone()),
        history_depth: Some(10.0),
        trigger_fire_retention_days: Some(config.daemon.trigger_fire_retention_days),
        auto_updater: tasks
            .runtime
            .auto_updater
            .clone()
            .map(|updater| updater as _),
        cli_context: Some(Rc::new(DaemonContext::clone(&daemon.context.borrow()))),
        ..Default::default()
    });
}

/// `[...new Set(notices)]`.
fn deduplicated(notices: &[String]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    for notice in notices {
        if !seen.contains(notice) {
            seen.push(notice.clone());
        }
    }
    seen
}

fn wire_messages(
    channel_type: &str,
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    tasks: &TasksPhase,
    agents: &OrchestratorPhase,
    daemon: Option<&DaemonPhase>,
    host: &Rc<BootHost>,
) {
    let orchestrator = agents.orchestrator.clone();
    let router: Rc<dyn RouteRouter> = Rc::new(tasks.runtime.message_router.clone());
    let agent_manager = daemon.and_then(|daemon| daemon.agents.agent_manager.clone());
    let routing = match agent_manager {
        Some(manager) => {
            manager.set_command_handler(tasks.runtime.command_handler.clone());
            let route: RouteToAgent = Rc::new(move |msg| {
                let routing = manager.clone().route_message(msg);
                Box::pin(async move { routing.await.map(drop) })
            });
            Routing::Agents { router, route }
        }
        None => Routing::Single(router),
    };
    let audio = host.audio.clone();
    let project_path = phase.config.unity_project_path.clone();
    let transcribe: Transcribe = Rc::new(move |msg, path| {
        let services = audio.clone();
        Box::pin(async move {
            transcribe_incoming_audio_message(services, msg, path)
                .await
                .map_err(|e| AppError::new(e.to_string()))
        })
    });
    let notes = vaults.note_writer.clone();
    wire_message_handler(
        phase.channel.clone(),
        MessageHandlerParts {
            routing,
            transcribe,
            orchestrator: Rc::new(orchestrator),
            learning_pipeline: phase
                .learning
                .pipeline
                .clone()
                .map(|pipeline| Rc::new(pipeline) as _),
            project_path,
            identity_manager: phase.runtime_state.identity_manager.clone(),
            heartbeat_loop: daemon
                .map(|daemon| daemon.heartbeat.heartbeat_loop.clone() as Rc<dyn UserActivitySink>),
            activity_registry: Some(phase.activity_registry.clone()),
            channel_type: Some(channel_type.to_owned()),
            notification_router: daemon
                .map(|daemon| Rc::new(daemon.notification_router.clone()) as Rc<dyn ChatBound>),
            digest_reporter: daemon
                .map(|daemon| Rc::new(daemon.digest_reporter.clone()) as Rc<dyn ChatBound>),
            dev_knowledge_note_writer: notes,
        },
    );
}

fn wire_channel_hooks(
    channel_type: &str,
    phase: &ProvidersPhase,
    agents: &OrchestratorPhase,
    daemon: Option<&DaemonPhase>,
    post_setup: Option<PostSetupBootstrap>,
) {
    if let (Some(bus), Some(pipeline)) = (&phase.learning.event_bus, &phase.learning.pipeline) {
        let bus = bus.clone();
        let port =
            sb_learning::learning::feedback::response_attribution::create_response_feedback_port(
                pipeline.get_response_attributions(),
                channel_type,
                Rc::new(move |event| {
                    bus.emit(
                        &sb_contracts::core::event_bus::LearningEvent::FeedbackReaction(event),
                    );
                }),
            );
        phase.channel.set_feedback_handler(Some(port));
    }

    let Some(bootstrap) = post_setup else {
        phase.channel.set_post_setup_bootstrap_handler(None);
        return;
    };
    let orchestrator = agents.orchestrator.clone();
    let policy = daemon.map(|daemon| daemon.heartbeat.security_policy.clone());
    phase.channel.set_post_setup_bootstrap_handler(Some(Rc::new(
        move |context: PostSetupBootstrapContext| {
            let orchestrator = orchestrator.clone();
            let policy = policy.clone();
            let bootstrap = bootstrap.clone();
            Box::pin(async move {
                sleep(POST_SETUP_BOOTSTRAP_DELAY_MS).await;
                let autonomy = bootstrap.autonomy.clone();
                orchestrator
                    .deliver_post_setup_bootstrap(context, bootstrap)
                    .await
                    .map_err(|e| e.into_app_error())?;
                if let Some(autonomy) = autonomy.filter(|autonomy| autonomy.enabled) {
                    let expires_at = autonomy.hours.map(|hours| date_now() + hours * 3_600_000.0);
                    if let Some(policy) = &policy {
                        policy.set_autonomous_override(true, expires_at);
                    }
                }
                Ok(())
            })
        },
    )));
}

struct RuntimeBridgeStop(WorkspaceRuntimeBridge);

impl StoppableServer for RuntimeBridgeStop {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.0.stop();
        resolved(Ok(()))
    }
}

struct TaskBridgeStop(TaskWorkspaceBridge);

impl StoppableServer for TaskBridgeStop {
    fn stop(self: Rc<Self>) -> Task<Result<(), String>> {
        self.0.stop();
        resolved(Ok(()))
    }
}

/// `channel.broadcastRaw`: the web channel has it, and so does the hub.
fn broadcaster(channel_type: &str, channel: &Rc<dyn HubMember>) -> Option<Broadcast> {
    let members = sb_values::channels::channel_spec::parse_channel_spec(Some(channel_type));
    if members.len() <= 1 && !members.iter().any(|member| member.as_str() == "web") {
        return None;
    }
    let channel = channel.clone();
    Some(Rc::new(move |message: String| {
        channel.broadcast_raw(&JsString::from(message.as_str()));
        Ok(())
    }))
}

fn start_workspace(
    channel_type: &str,
    phase: &ProvidersPhase,
    tools: &ToolsPhase,
    run: &RunDependencies,
    tasks: &TasksPhase,
    agents: &OrchestratorPhase,
    daemon: Option<&DaemonPhase>,
) -> WorkspaceBus {
    let orchestrator = agents.orchestrator.clone();
    let goal_storage = tools.goals.goal_storage.clone();
    let channel = phase.channel.clone();
    let agent_manager = daemon.and_then(|daemon| daemon.agents.agent_manager.clone());
    let brain = run.supervisor.supervisor_brain.clone();
    let dashboard = phase.dashboard.clone();
    // The bridges started here join the servers the teardown stops.
    let mut added: Vec<Rc<dyn StoppableServer>> = Vec::new();
    let bus = initialize_workspace_runtime(WorkspaceRuntimeParams {
        learning_event_bus: phase.learning.event_bus.clone(),
        daemon_event_bus: tasks.runtime.daemon_event_bus.clone(),
        broadcast: broadcaster(channel_type, &channel),
        orchestrator: &orchestrator,
        background_executor: Rc::new(tasks.runtime.background_executor.clone()),
        supervisor_brain: brain.map(|brain| Rc::new(brain) as _),
        dashboard: dashboard.map(|dashboard| Rc::new(dashboard) as _),
        agent_manager: agent_manager.map(|manager| Rc::new(manager) as _),
        stoppable_servers: Some(&mut added),
        channel_type: Some(channel_type.to_owned()),
        orchestrator_for_supervisor_bridge: Rc::new(orchestrator.clone()),
        goal_storage: goal_storage.clone(),
    });

    let runtime_bridge = WorkspaceRuntimeBridge::new(
        bus.clone(),
        goal_storage,
        ManagerFeed::new(tasks.runtime.task_manager.clone()),
    );
    runtime_bridge.start();
    added.push(Rc::new(RuntimeBridgeStop(runtime_bridge)));

    let task_bridge = TaskWorkspaceBridge::new(
        ManagerFeed::new(tasks.runtime.task_manager.clone()),
        bus.clone(),
    );
    task_bridge.start();
    added.push(Rc::new(TaskBridgeStop(task_bridge)));
    phase.stoppable_servers.borrow_mut().extend(added);
    bus
}

/// The workspace commands of a web client, typed. Only the commands the workspace listens for
/// have a form here: the others reach no listener.
fn workspace_command(name: &str, payload: &Value) -> Option<WorkspaceEvent> {
    let text = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_str)
            .map(|value| value.to_string_lossy())
    };
    let target = || MonitorTaskRef {
        root_id: text("rootId"),
        node_id: text("nodeId"),
        task_id: text("taskId"),
    };
    Some(match name {
        "monitor:retry_task" => WorkspaceEvent::MonitorRetryTask(target()),
        "monitor:resume_task" => WorkspaceEvent::MonitorResumeTask(target()),
        "monitor:cancel_task" => WorkspaceEvent::MonitorCancelTask(target()),
        "monitor:move_task" => WorkspaceEvent::MonitorMoveTask(MonitorMoveTask {
            root_id: text("rootId"),
            task_id: text("taskId"),
            node_id: text("nodeId"),
            from_column: text("fromColumn"),
            to_column: text("toColumn"),
            new_status: text("newStatus"),
            new_review_status: text("newReviewStatus"),
            review_status: text("reviewStatus"),
        }),
        _ => return None,
    })
}

fn connect_workspace_commands(phase: &ProvidersPhase, bus: &WorkspaceBus) {
    let bus = bus.clone();
    let emitter: WorkspaceBusEmitter = Rc::new(move |name, payload| {
        let delivered = bus.listener_count(name) > 0;
        if let Some(event) = workspace_command(name, &payload) {
            bus.emit(&event);
        }
        Some(delivered)
    });
    phase.channel.set_workspace_bus_emitter(Some(emitter));
}

fn primary_provider(chain: Option<&str>) -> Option<String> {
    let spec: Vec<u16> = chain?.encode_utf16().collect();
    sb_js::jsre::split(&spec, &sb_js::jsre::fixed(r"[>,\s]+", ""), None)
        .into_iter()
        .flatten()
        .find(|name| !name.is_empty())
        .map(|name| String::from_utf16_lossy(&name))
}

/// The loader's status as the boot report reads it.
fn runtime_status(status: StradaMcpRuntimeStatus) -> StradaMcpRuntimeStatusLike {
    let text = |value: Option<JsString>| value.map(|value| value.to_string_lossy());
    StradaMcpRuntimeStatusLike {
        installed: status.installed,
        source_path: status.source_path,
        version: status.version.as_str().map(|value| value.to_string_lossy()),
        tool_count: Some(status.tool_count as f64),
        resource_count: Some(status.resource_count as f64),
        prompt_count: Some(status.prompt_count as f64),
        bridge_configured: status.bridge_configured,
        bridge_connected: status.bridge_connected,
        bridge_state: status.bridge_state,
        available_tool_count: status.available_tool_count as f64,
        unavailable_tool_count: status.unavailable_tool_count as f64,
        active_editor_port: status.active_editor_port,
        active_editor_instance_id: status.active_editor_instance_id,
        active_editor_project_name: status.active_editor_project_name,
        editor_selection_source: status.editor_selection_source,
        editor_discovery_count: Some(status.editor_discovery_count),
        bridge_unavailable_reason: text(status.bridge_unavailable_reason),
        last_error: text(status.last_error),
        install_source: status.install_source.map(str::to_owned),
        refused_copy: status
            .refused_copy
            .map(|(path, reason)| RefusedCopy { path, reason }),
    }
}

fn open_canvas(
    phase: &ProvidersPhase,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Option<Rc<CanvasStorage>> {
    let dashboard = phase.dashboard.as_ref()?;
    let path = sb_js::path::join(&[&phase.config.memory.db_path, "canvas.db"]);
    let opened = host.db.open(&path).and_then(|handle| {
        CanvasStorage::new(host.db.clone(), handle.clone()).inspect_err(|_| {
            let _ = host.db.close(&handle);
        })
    });
    match opened {
        Ok(storage) => {
            let storage = Rc::new(storage);
            let closing = storage.clone();
            disposables.push(
                "canvasStorage",
                Box::new(move || resolved(closing.close().map_err(|e| e.to_string()))),
            );
            dashboard.set_canvas_storage(storage.clone());
            let _ = logger.info(
                "Canvas storage initialized",
                meta([("path", Value::from(path.as_str()))]),
            );
            Some(storage)
        }
        Err(error) => {
            let _ = logger.warn(
                "Canvas storage initialization failed, canvas endpoints degraded",
                meta([("error", Value::from(error.to_string().as_str()))]),
            );
            None
        }
    }
}

/// What the last range answers.
pub struct RuntimePhase {
    pub workspace_bus: WorkspaceBus,
    pub boot_report: BootReport,
    pub shutdown: ShutdownStep,
}

/// What the caller of `bootstrap` adds to the start of the channel.
#[derive(Default)]
pub struct ChannelOptions {
    pub daemon_mode: bool,
    pub before_channel_connect:
        Option<crate::core::bootstrap_stages::stage_finalization::BeforeConnect>,
    pub post_setup_bootstrap: Option<PostSetupBootstrap>,
}

#[allow(clippy::too_many_arguments)]
pub async fn compose_runtime(
    channel_type: &str,
    options: ChannelOptions,
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    tools: &ToolsPhase,
    run: &RunDependencies,
    agents: &OrchestratorPhase,
    tasks: &TasksPhase,
    daemon: Option<&DaemonPhase>,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    logger: &'static Logger,
) -> Result<RuntimePhase, AppError> {
    let config = phase.config.clone();
    wire_messages(channel_type, phase, vaults, tasks, agents, daemon, host);
    wire_channel_hooks(
        channel_type,
        phase,
        agents,
        daemon,
        options.post_setup_bootstrap,
    );

    let cleanup = setup_cleanup(agents.orchestrator.clone());
    let clearing = cleanup.clone();
    disposables.push(
        "cleanupInterval",
        Box::new(move || {
            clearing.clear();
            resolved(Ok(()))
        }),
    );

    let bus = start_workspace(channel_type, phase, tools, run, tasks, agents, daemon);

    let streaming = primary_provider(config.provider_chain.as_deref()).and_then(|name| {
        phase
            .provider_init
            .manager
            .get_provider_capabilities(&name, None)
            .map(|capabilities| capabilities.streaming)
    });

    let registered = sb_contracts::traits::VaultDirectory::list(&vaults.vault_registry)?;
    let mut semantic = false;
    for vault in &registered {
        if let Some(answer) = vault.retrieval_is_semantic()
            && answer?
        {
            semantic = true;
            break;
        }
    }
    let params = ChannelStartupParams {
        before_channel_connect: options.before_channel_connect,
        channel: phase.channel.clone(),
        logger,
        config: config.clone(),
        channel_type: channel_type.to_owned(),
        daemon_mode: options.daemon_mode,
        provider_healthy: phase.provider_init.health_check_passed,
        embedding_status: phase.embedding_status.clone(),
        deployment_wired: daemon
            .is_some_and(|daemon| daemon.context.borrow().deployment_executor.is_some()),
        alerting_wired: false,
        backup_wired: false,
        strada_mcp_runtime: phase
            .tool_registry
            .get_strada_mcp_runtime_status()
            .map_err(|e| AppError::new(e.to_string()))?
            .map(runtime_status),
        strada_mcp_load_failure: phase.tool_registry.get_strada_mcp_load_failure(),
        strada_deps: Some((*phase.strada_deps).clone()),
        primary_provider_supports_streaming: streaming,
        supervisor_wired: Some(run.supervisor.supervisor_brain.is_some()),
        multi_agent_wired: daemon.is_some_and(|daemon| daemon.agents.agent_manager.is_some()),
        delegation_wired: daemon.is_some_and(|daemon| daemon.agents.delegation_manager.is_some()),
        vault_retrieval: Some(VaultRetrieval {
            registered: registered.len() as f64,
            semantic,
            pending: registered.is_empty().then_some(true),
        }),
        startup_notices: phase.startup_notices.clone(),
        env: (*host.env).clone(),
        module_dir: host.module_dir.clone(),
    };
    let boot_report = started(async move { finalize_channel_startup_stage(params).await }).await?;

    if let (Some(dashboard), Some(identity)) =
        (&phase.dashboard, &phase.runtime_state.identity_manager)
        && !dashboard.has_identity_manager()
    {
        dashboard.set_daemon_context(DaemonWiring {
            identity_manager: Some(identity.clone()),
            startup_notices: Some(deduplicated(&phase.startup_notices.borrow())),
            auto_updater: tasks
                .runtime
                .auto_updater
                .clone()
                .map(|updater| updater as _),
            ..Default::default()
        });
    }

    let daemon_context = daemon.map(|daemon| daemon.context.clone());
    register_dashboard_post_boot_stage(
        DashboardPostBootParams {
            dashboard: phase.dashboard.clone(),
            agent_manager: daemon.and_then(|daemon| daemon.agents.agent_manager.clone()),
            agent_budget_tracker: daemon
                .and_then(|daemon| daemon.agents.agent_budget_tracker.clone()),
            daemon_context,
            tool_registry: phase.tool_registry.clone(),
            task_manager: tasks.runtime.task_manager.clone(),
            orchestrator: agents.orchestrator.clone(),
            soul_loader: run.session.soul_loader.clone(),
            config: config.clone(),
            provider_manager: phase.provider_init.manager.clone(),
            user_profile_store: run.session.user_profile_store.clone(),
            embedding_status: Rc::new(RefCell::new(phase.embedding_status.clone())),
            strada_deps: (*phase.strada_deps).clone(),
            boot_report: boot_report.clone(),
            provider_router: run.intelligence.provider_router.clone(),
        },
        &DashboardPostBootStageDeps {
            flatten_config: Some(Box::new({
                let host = host.clone();
                move |config| (host.config_object)(config)
            })),
        },
    )?;

    let canvas = open_canvas(phase, host, disposables, logger);
    if let Some(dashboard) = &phase.dashboard {
        dashboard.set_project_root(config.unity_project_path.clone());
    }
    connect_workspace_commands(phase, &bus);

    let options = shutdown_options(
        phase, vaults, tools, run, agents, tasks, daemon, host, canvas,
    );
    let options = ShutdownOptions {
        cleanup_interval: Some(cleanup),
        ..options
    };
    let shutdown = create_shutdown_handler(options, host.exit.clone())
        .map_err(|e| AppError::new(e.to_string()))?;
    Ok(RuntimePhase {
        workspace_bus: bus,
        boot_report,
        shutdown,
    })
}

#[allow(clippy::too_many_arguments)]
fn shutdown_options(
    phase: &ProvidersPhase,
    vaults: &VaultsPhase,
    tools: &ToolsPhase,
    run: &RunDependencies,
    agents: &OrchestratorPhase,
    tasks: &TasksPhase,
    daemon: Option<&DaemonPhase>,
    host: &Rc<BootHost>,
    canvas: Option<Rc<CanvasStorage>>,
) -> ShutdownOptions {
    let channel = phase.channel.clone();
    let mut o = ShutdownOptions::new(async_step(move || {
        let channel = channel.clone();
        async move { channel.disconnect().await.map_err(|e| e.message) }
    }));
    let runtime = &tasks.runtime;

    let router = runtime.message_router.clone();
    o.message_router = Some(sync_step(move || {
        router.dispose();
        Ok(())
    }));
    let reporter = runtime.progress_reporter.clone();
    o.progress_reporter = Some(sync_step(move || {
        reporter.dispose();
        Ok(())
    }));
    if let Some(updater) = runtime.auto_updater.clone() {
        o.auto_updater = Some(sync_step(move || {
            updater.shutdown();
            Ok(())
        }));
    }
    let soul = run.session.soul_loader.clone();
    o.soul_loader = Some(sync_step(move || {
        soul.shutdown();
        Ok(())
    }));
    if let Some(daemon) = daemon {
        let digest = daemon.digest_reporter.clone();
        o.digest_reporter = Some(sync_step(move || {
            digest.stop();
            Ok(())
        }));
        let notifications = daemon.notification_router.clone();
        o.notification_router = Some(sync_step(move || {
            notifications.stop();
            Ok(())
        }));
        if let Some(delegation) = daemon.agents.delegation_manager.clone() {
            o.delegation_manager = Some(async_step(move || {
                let stopping = delegation.shutdown(None);
                async move { stopping.await.map(drop).map_err(|e| e.to_string()) }
            }));
        }
        if let Some(manager) = daemon.agents.agent_manager.clone() {
            o.agent_manager = Some(async_step(move || {
                let stopping = manager.clone().shutdown();
                async move { stopping.await.map_err(|e| e.message) }
            }));
        }
        let heartbeat = daemon.heartbeat.heartbeat_loop.clone();
        o.heartbeat_loop = Some(async_step(move || {
            let stopping = (*heartbeat).clone().shutdown();
            async move { stopping.await.map_err(|e| e.to_string()) }
        }));
    }
    if let Some(chains) = agents.chain_manager.clone() {
        o.chain_manager = Some(sync_step(move || {
            chains.stop();
            Ok(())
        }));
    }
    if let Some(stop) = tasks.stop_guardian.clone() {
        o.real_tree_guardian = Some(sync_step(move || {
            stop();
            Ok(())
        }));
    }
    if let Some(campaign) = runtime.campaign.clone() {
        o.campaign_manager = Some(async_step(move || {
            let disposing = campaign.dispose();
            async move {
                disposing.map_err(|e| e.to_string())?.await;
                Ok(())
            }
        }));
    }
    let executor = runtime.background_executor.clone();
    o.background_executor = Some(async_step(move || {
        let stopping = (*executor).clone().shutdown();
        async move { stopping.await.map_err(|e| e.to_string()) }
    }));
    let manager = runtime.task_manager.clone();
    o.task_manager = Some(Box::new(move |reason| {
        manager
            .fail_active_tasks_on_shutdown(Some(reason))
            .map_err(|e| e.to_string())
    }));
    o.task_storage = Some(runtime.task_storage.clone() as _);
    let servers = phase.stoppable_servers.borrow().clone();
    o.has_stoppable_servers = true;
    o.stoppable_servers = servers
        .into_iter()
        .map(|server| {
            async_step(move || {
                let stopping = server.clone().stop();
                async move { stopping.await }
            })
        })
        .collect();

    if let Some(bus) = phase.learning.event_bus.clone() {
        o.event_bus = Some(async_step(move || {
            let bus = bus.clone();
            async move {
                bus.shutdown().await;
                Ok(())
            }
        }));
    }
    if let Some(queue) = phase.learning.learning_queue.clone() {
        o.learning_queue = Some(async_step(move || {
            let queue = queue.clone();
            async move {
                queue.shutdown(Default::default()).await;
                Ok(())
            }
        }));
    }
    if let Some(pipeline) = phase.learning.pipeline.clone() {
        o.learning_pipeline = Some(sync_step(move || {
            pipeline.stop();
            Ok(())
        }));
    }
    if let Some(storage) = phase.metrics_storage.clone() {
        o.metrics_storage = Some(sync_step(move || {
            storage.close().map_err(|e| e.to_string())
        }));
    }
    if let Some(storage) = tools.goals.goal_storage.clone() {
        o.goal_storage = Some(sync_step(move || {
            storage.close_shared().map_err(|e| e.to_string())
        }));
    }
    let providers = phase.provider_init.manager.clone();
    o.provider_manager = Some(sync_step(move || {
        providers.shutdown();
        Ok(())
    }));
    let registry = phase.tool_registry.clone();
    o.tool_registry = Some(sync_step(move || {
        registry.shutdown().map_err(|e| e.message)
    }));
    let connections = tools.mcp_connections.clone();
    o.mcp_connections = Some(async_step(move || {
        let connections = connections.clone();
        async move {
            for connection in connections {
                let _ = start(async move { connection.close().await }).await;
            }
            Ok(())
        }
    }));
    if let Some(service) = run.intelligence.model_intelligence.clone() {
        o.model_intelligence = Some(sync_step(move || {
            service.shutdown();
            Ok(())
        }));
    }
    o.dynamic_profiles_flush_interval = run.dynamic_profiles_flush.clone();
    if let Some(profiles) = run.intelligence.dynamic_profiles.clone() {
        o.dynamic_profiles = Some(async_step(move || {
            let flushing = FlushedProfiles::flush(profiles.clone());
            async move {
                flushing.await;
                Ok(())
            }
        }));
    }
    if let Some(persistence) = run.intelligence.dynamic_profile_persistence.clone() {
        o.dynamic_profile_persistence = Some(sync_step(move || {
            ClosedPersistence::close(&*persistence);
            Ok(())
        }));
    }
    if let Some(dashboard) = phase.dashboard.clone() {
        o.dashboard = Some(async_step(move || {
            let dashboard = dashboard.clone();
            async move { dashboard.stop().await }
        }));
    }
    let orchestrator = agents.orchestrator.clone();
    o.orchestrator = Some(async_step(move || {
        let disposing = orchestrator.dispose();
        async move {
            disposing.await;
            Ok(())
        }
    }));
    if let Some(pipeline) = phase.rag_pipeline.clone() {
        o.rag_pipeline = Some(async_step(move || {
            let pipeline = pipeline.clone();
            async move { pipeline.shutdown().await.map_err(|e| e.message) }
        }));
    }
    if let Some(memory) = phase.memory.clone() {
        o.memory_manager = Some(async_step(move || {
            let memory = memory.clone();
            let memory = memory.manager.clone();
            async move { memory.shutdown().await.map(drop).map_err(|e| e.message) }
        }));
    }
    if let Some(provider) = phase.cached_embedding_provider.clone() {
        o.cached_embedding_provider = Some(async_step(move || {
            let provider = provider.clone();
            async move { provider.shutdown().await.map_err(|e| e.message) }
        }));
    }
    let pipeline = phase.framework.pipeline.clone();
    o.framework_sync_pipeline = Some(async_step(move || {
        let running = pipeline.borrow_mut().take();
        async move {
            if let Some(pipeline) = running {
                pipeline.stop().await;
            }
            Ok(())
        }
    }));
    let store = phase.framework.store.clone();
    o.framework_store = Some(sync_step(move || match store.borrow().as_ref() {
        Some(store) => store.close().map_err(|e| e.to_string()),
        None => Ok(()),
    }));
    let vault_registry = vaults.vault_registry.clone();
    o.vault_registry = Some(async_step(move || {
        let registry = vault_registry.clone();
        async move {
            registry.dispose_all().await;
            Ok(())
        }
    }));
    if let Some(canvas) = canvas {
        o.canvas_storage = Some(sync_step(move || canvas.close().map_err(|e| e.to_string())));
    }
    o.uptime_interval = phase.runtime_state.uptime_interval.clone();
    if let Some(identity) = phase.runtime_state.identity_manager.clone() {
        o.identity_manager = Some(sync_step(move || {
            let mut identity = identity.borrow_mut();
            identity
                .record_shutdown()
                .and_then(|_| identity.close())
                .map_err(|e| e.to_string())
        }));
    }
    if let Some(checkpoints) = tasks.checkpoint_store.clone() {
        o.checkpoint_store = Some(sync_step(move || {
            checkpoints.close_shared().map_err(|e| e.to_string())
        }));
    }
    let learning = phase.learning.clone();
    if learning.storage.is_some() {
        o.learning_storage = Some(sync_step(move || match &learning.storage {
            Some(storage) => storage.close().map_err(|e| e.to_string()),
            None => Ok(()),
        }));
    }
    let health = host.provider_health.clone();
    let health_path = phase.provider_health_path.clone();
    o.provider_health = Some(sync_step(move || {
        health.save(&health_path);
        Ok(())
    }));
    let storage = tasks.daemon_storage.clone();
    o.daemon_storage = Some(sync_step(move || {
        storage.close().map_err(|e| e.to_string())
    }));
    o
}
