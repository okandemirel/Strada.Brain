//! The composition root (`core/bootstrap.ts`).

pub mod compose;
pub mod framework_sync;
pub mod host_orchestrator;
pub mod initializers;
pub mod node_bridge;
pub mod task_feed;
pub mod workspace_runtime;

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_log::logger::create_logger;
use sb_values::common::capability_contract::BootReport;
use sb_values::common::setup_contract::PostSetupBootstrap;

use self::compose::daemon::{LateHeartbeat, compose_daemon};
use self::compose::host::BootHost;
use self::compose::intelligence::LateGenerator;
use self::compose::runtime::{ChannelOptions, compose_runtime, give_dashboard_daemon};
use crate::core::bootstrap_stages::stage_agents::RegistryView;
use crate::core::bootstrap_stages::stage_finalization::BeforeConnect;
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::channel_activity_registry::ChannelActivityRegistry;
use crate::core::shutdown_handlers::ShutdownStep;
use sb_orchestrate::agents::multi::agent_manager::ToolRegistryLike as _;

/// What the caller of `bootstrap` chooses. The DI container of the original is not among them.
pub struct BootstrapOptions {
    pub channel_type: String,
    pub config: Rc<sb_config::config::config_types::Config>,
    pub daemon_mode: bool,
    pub before_channel_connect: Option<BeforeConnect>,
    pub post_setup_bootstrap: Option<PostSetupBootstrap>,
}

/// The running application.
pub struct BootstrapResult {
    pub orchestrator: Rc<sb_agent::agents::orchestrator::Orchestrator>,
    pub message_router: Rc<sb_tasks::tasks::message_router::MessageRouter>,
    pub channel: Rc<dyn IChannelAdapter>,
    pub heartbeat_loop: Option<Rc<sb_daemon::daemon::heartbeat_loop::HeartbeatLoop>>,
    pub daemon_context: Option<Rc<RefCell<sb_web::daemon::daemon_cli::DaemonContext>>>,
    pub agent_manager: Option<Rc<sb_orchestrate::agents::multi::agent_manager::AgentManager>>,
    pub activity_registry: Rc<ChannelActivityRegistry>,
    pub auto_updater: Option<Rc<crate::core::auto_updater::AutoUpdater>>,
    pub boot_report: BootReport,
    pub workspace_bus: WorkspaceBus,
    pub shutdown: ShutdownStep,
}

/// Builds and starts the application. A boot that fails releases what it had made.
pub async fn bootstrap(
    options: BootstrapOptions,
    host: Rc<BootHost>,
) -> Result<BootstrapResult, AppError> {
    let disposables = Rc::new(BootstrapDisposables::new());
    match compose_all(options, host, disposables.clone()).await {
        Ok(result) => Ok(result),
        Err(error) => {
            disposables.teardown().await;
            Err(error)
        }
    }
}

async fn compose_all(
    options: BootstrapOptions,
    host: Rc<BootHost>,
    disposables: Rc<BootstrapDisposables>,
) -> Result<BootstrapResult, AppError> {
    let BootstrapOptions {
        channel_type,
        config,
        daemon_mode,
        before_channel_connect,
        post_setup_bootstrap,
    } = options;
    let logger = create_logger(config.log_level.as_str(), &config.log_file)
        .map_err(|e| AppError::new(e.to_string()))?;
    let phase = compose::providers::compose_providers(
        channel_type.clone(),
        config,
        host.clone(),
        disposables.clone(),
        logger,
    )
    .await?;
    let vaults = compose::vaults::compose_vaults(&phase, &host, &disposables, logger).await;

    // The status tool is built before the loop it asks.
    let late_heartbeat = LateHeartbeat::default();
    let asked = late_heartbeat.clone();
    let tools = compose::tools::compose_tools(
        &phase,
        &vaults,
        &host,
        &disposables,
        Rc::new(move || {
            let running = asked.borrow().clone();
            running
                .map(|running| running.get_daemon_status().map(Into::into))
                .transpose()
                .map_err(|e| AppError::new(e.to_string()))
        }),
        logger,
    )
    .await?;
    let agent_core = compose::tools::resolve_agent_core(&host.env, &phase.tool_registry, logger)?;
    let framework = LateGenerator::default();
    let run = compose::intelligence::compose_run_dependencies(
        &phase,
        &tools,
        agent_core,
        &host,
        &disposables,
        framework.clone(),
        logger,
    )
    .await?;
    let live_metadata = RegistryView::new(phase.tool_registry.clone()).get_metadata_map();
    let agents = compose::agents::compose_orchestrator(
        &phase,
        &vaults,
        &tools,
        &run,
        live_metadata,
        &host,
        &disposables,
        framework.clone(),
        logger,
    )
    .await?;
    let tasks = compose::tasks::compose_tasks(
        daemon_mode,
        &channel_type,
        &phase,
        &vaults,
        &tools,
        &run,
        &agents,
        &host,
        &disposables,
        logger,
    )
    .await?;
    let daemon = if daemon_mode {
        let daemon = compose_daemon(
            &channel_type,
            &phase,
            &vaults,
            &tools,
            &run,
            &agents,
            &tasks,
            &host,
            &disposables,
            late_heartbeat,
            framework,
            logger,
        )
        .await?;
        give_dashboard_daemon(&phase, &tasks, &daemon);
        Some(daemon)
    } else {
        None
    };
    let runtime = compose_runtime(
        &channel_type,
        ChannelOptions {
            daemon_mode,
            before_channel_connect,
            post_setup_bootstrap,
        },
        &phase,
        &vaults,
        &tools,
        &run,
        &agents,
        &tasks,
        daemon.as_ref(),
        &host,
        &disposables,
        logger,
    )
    .await?;

    Ok(BootstrapResult {
        orchestrator: agents.orchestrator.clone(),
        message_router: tasks.runtime.message_router.clone(),
        channel: phase.channel.clone(),
        heartbeat_loop: daemon
            .as_ref()
            .map(|daemon| daemon.heartbeat.heartbeat_loop.clone()),
        daemon_context: daemon.as_ref().map(|daemon| daemon.context.clone()),
        agent_manager: daemon
            .as_ref()
            .and_then(|daemon| daemon.agents.agent_manager.clone()),
        activity_registry: phase.activity_registry.clone(),
        auto_updater: tasks.runtime.auto_updater.clone(),
        boot_report: runtime.boot_report,
        workspace_bus: runtime.workspace_bus,
        shutdown: runtime.shutdown,
    })
}
