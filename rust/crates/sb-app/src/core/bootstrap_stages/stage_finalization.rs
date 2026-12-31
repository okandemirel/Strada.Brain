//! `bootstrap-stages/stage-finalization.ts`: runtime intelligence, the dashboard's late
//! services and the channel's start.

mod dashboard_views;

/// The product's dashboard adapters, for a test that serves the routes over them.
#[cfg(any(test, feature = "test-hooks"))]
pub use dashboard_views::{Providers, Router};

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::Orchestrator;
use sb_config::config::config_types::Config;
use sb_config::config::retired_settings::describe_retired_setting;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::providers::provider_source_registry::ProviderOfficialSnapshot;
use sb_contracts::agents::providers::provider_types::ProviderCatalogHealth;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::learning::types::Trajectory;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusConfig, ConsensusManager, DEFAULT_CONSENSUS_CONFIG,
};
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ProviderRouterOptions};
use sb_kernel::agent_core::routing::trajectory_phase_signal_retriever::{
    PhaseSignals, ReplayStorage, TrajectoryPhaseSignalRetriever,
};
use sb_learning::learning::storage::learning_storage::{LearningStorage, TrajectoryQuery};
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::{Env, RuntimePathOptions, resolve_runtime_paths};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::AgentManager;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::dynamic_behavioral_profiles::{
    DynamicBehavioralProfileStore, ProfilePersist,
};
use sb_providers::agents::providers::dynamic_profile_persistence::SqliteDynamicProfilePersistence;
use sb_providers::agents::providers::model_intelligence::{
    InitializeModelIntelligenceOptions, ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_providers::agents::providers::provider_catalog::Refreshing;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{ModelCatalogLookup, ProviderManager};
use sb_rt::{start, yield_now};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_toolset::core::tool_registry::{StradaMcpLoadFailure, ToolRegistry};
use sb_turn::agents::providers::selection::chosen_provider::chosen_provider;
use sb_web::daemon::daemon_cli::DaemonContext;
use sb_web::dashboard::server::{
    AgentServices, ConsolidationServices, DashboardServer, ExtendedServices,
};

use sb_values::common::capability_contract::BootReport;

use crate::core::boot_report::{
    CapabilitySnapshotOptions, EmbeddingState as ReportedEmbedding, EmbeddingStatusLike,
    McpLoadFailure, StradaMcpRuntimeStatusLike, SupervisorWired, Surroundings, VaultRetrieval,
    build_boot_report, summarize_boot_report,
};
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, DashboardPostBootStageDeps, EmbeddingState,
    RuntimeIntelligenceStageDeps, RuntimeIntelligenceStageResult,
};
use crate::core::gate_liveness::{probe_gate_liveness, summarize_gate_liveness};

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

/// The model intelligence service as the provider manager's model catalog.
struct Catalog(Rc<ModelIntelligenceService>);

impl ModelCatalogLookup for Catalog {
    fn get_provider_models(&self, provider: &str) -> Vec<String> {
        self.0
            .get_provider_models(provider)
            .into_iter()
            .map(|model| model.id)
            .collect()
    }

    fn get_provider_official_snapshot(&self, provider: &str) -> Option<ProviderOfficialSnapshot> {
        self.0.get_provider_official_snapshot(provider)
    }

    fn get_catalog_health(&self, provider: &str) -> Option<ProviderCatalogHealth> {
        Some(self.0.get_catalog_health(Some(provider)))
    }

    fn refresh(&self) -> Option<Refreshing> {
        let refreshing = start(self.0.clone().refresh());
        Some(start(async move { refreshing.await.map(Some) }))
    }

    fn is_stale(&self, _provider: &str) -> Option<bool> {
        Some(self.0.is_stale())
    }
}

/// The learning storage as the replay signals read it.
struct Replays(LearningStorage);

impl ReplayStorage for Replays {
    fn get_trajectories(&self, limit: f64) -> Result<Vec<Trajectory>, AppError> {
        Ok(self.0.get_trajectories(&TrajectoryQuery {
            since: None,
            limit: Some(limit),
        })?)
    }

    fn get_latest_trajectory_verdict_scores(
        &self,
        trajectory_ids: &[String],
    ) -> Result<Vec<(String, f64)>, AppError> {
        Ok(self
            .0
            .get_latest_trajectory_verdict_scores(trajectory_ids)?
            .into_iter()
            .map(|(id, verdict)| (id, verdict.score))
            .collect())
    }
}

pub struct RuntimeIntelligenceParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub provider_manager: Rc<ProviderManager>,
    pub learning_storage: Option<LearningStorage>,

    // What the original takes from the process.
    pub db: sb_sqlite::Db,
    pub provider_health: ProviderHealthRegistry,
}

pub async fn initialize_runtime_intelligence_stage(
    params: RuntimeIntelligenceParams,
    deps: &RuntimeIntelligenceStageDeps,
) -> RuntimeIntelligenceStageResult {
    let config = params.config.clone();
    let logger = params.logger;
    let settings = &config.model_intelligence;

    let mut model_intelligence = None;
    if settings.enabled {
        yield_now().await;
        let service = match &deps.create_model_intelligence_service {
            Some(create) => create(settings.refresh_hours, &settings.provider_sources_path),
            None => ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
                refresh_hours: Some(settings.refresh_hours),
                provider_sources_path: Some(settings.provider_sources_path.clone()),
                http: None,
                db: Some(params.db.clone()),
            }),
        };
        // Kept when the start fails: the original assigns before it awaits.
        model_intelligence = Some(service.clone());
        let started = start(service.clone().initialize(
            settings.db_path.clone(),
            InitializeModelIntelligenceOptions {
                refresh_on_initialize: Some(true),
            },
        ))
        .await;
        match started {
            Ok(()) => {
                params
                    .provider_manager
                    .set_model_catalog(Some(Rc::new(Catalog(service))));
                let _ = logger.info(
                    "ModelIntelligenceService initialized",
                    meta([
                        ("dbPath", settings.db_path.as_str().into()),
                        ("refreshHours", settings.refresh_hours.into()),
                    ]),
                );
            }
            Err(error) => {
                let _ = logger.warn(
                    "ModelIntelligenceService initialization failed",
                    meta([("error", error.message.as_str().into())]),
                );
            }
        }
    }

    // Persistence is best-effort: without it the profiles accumulate in memory only.
    yield_now().await;
    yield_now().await;
    yield_now().await;
    let dir = sb_js::path::dirname(&settings.db_path);
    let file = sb_js::path::join(&[&dir, "dynamic-profiles.db"]);
    let dynamic_profile_persistence =
        match SqliteDynamicProfilePersistence::new(params.db.clone(), &file) {
            Ok(persistence) => Some(Rc::new(persistence)),
            Err(error) => {
                let _ = logger.warn(
                    "Dynamic profile persistence unavailable — in-memory only",
                    meta([("error", error.message.as_str().into())]),
                );
                None
            }
        };
    let dynamic_profiles = Rc::new(DynamicBehavioralProfileStore::new(
        dynamic_profile_persistence
            .clone()
            .map(|persistence| persistence as Rc<dyn ProfilePersist>),
    ));
    let profiles = dynamic_profiles.clone();
    start(async move { profiles.initialize().await }).await;

    yield_now().await;
    yield_now().await;
    let retriever = params.learning_storage.clone().map(|storage| {
        match &deps.create_trajectory_phase_signal_retriever {
            Some(create) => create(storage),
            None => Rc::new(TrajectoryPhaseSignalRetriever::new(
                Rc::new(Replays(storage)),
                None,
            )),
        }
    });
    let preset = config.routing.preset;
    let provider_router = match &deps.create_provider_router {
        Some(create) => create(
            params.provider_manager.clone(),
            config.clone(),
            model_intelligence.clone(),
            retriever,
            Some(dynamic_profiles.clone()),
        ),
        None => Rc::new(ProviderRouter::new(
            params.provider_manager.clone(),
            routing_preset(preset),
            ProviderRouterOptions {
                model_intelligence: model_intelligence.clone().map(|service| service as Rc<_>),
                trajectory_phase_signal_retriever: retriever
                    .map(|retriever| retriever as Rc<dyn PhaseSignals>),
                dynamic_profiles: Some(dynamic_profiles.clone()),
                phase_switching: Some(config.routing.phase_switching),
                // A provider in cooldown does not win the route.
                provider_health: Some(Rc::new(params.provider_health.clone())),
            },
        )),
    };
    let _ = logger.info(
        "ProviderRouter initialized",
        meta([("preset", preset.as_str().into())]),
    );

    yield_now().await;
    let consensus = &config.consensus;
    let consensus_manager = match &deps.create_consensus_manager {
        Some(create) => Some(create(&config)),
        None => ConsensusManager::new(
            ConsensusConfig {
                mode: consensus.mode,
                threshold: consensus.threshold,
                ..DEFAULT_CONSENSUS_CONFIG
            },
            params.provider_health.clone(),
        )
        .ok()
        .map(Rc::new),
    };
    // Without a consensus manager the estimator is not reached.
    let mut confidence_estimator = None;
    if consensus_manager.is_some() {
        yield_now().await;
        confidence_estimator = Some(match &deps.create_confidence_estimator {
            Some(create) => create(),
            None => Rc::new(ConfidenceEstimator::new()),
        });
        let _ = logger.info(
            "ConsensusManager initialized",
            meta([("mode", consensus.mode.as_str().into())]),
        );
    }

    RuntimeIntelligenceStageResult {
        model_intelligence,
        provider_router: Some(provider_router),
        consensus_manager,
        confidence_estimator,
        dynamic_profiles: Some(dynamic_profiles),
        dynamic_profile_persistence,
    }
}

fn routing_preset(preset: sb_config::config::config_types::RoutingPreset) -> RoutingPreset {
    // The config admits the three names the router knows.
    RoutingPreset::parse(preset.as_str()).unwrap_or(RoutingPreset::Balanced)
}

pub struct DashboardPostBootParams {
    pub dashboard: Option<Rc<DashboardServer>>,
    pub agent_manager: Option<Rc<AgentManager>>,
    pub agent_budget_tracker: Option<Rc<AgentBudgetTracker>>,
    pub daemon_context: Option<Rc<RefCell<DaemonContext>>>,
    pub tool_registry: Rc<ToolRegistry>,
    pub task_manager: Rc<TaskManager>,
    pub orchestrator: Rc<Orchestrator>,
    pub soul_loader: Rc<SoulLoader>,
    pub config: Rc<Config>,
    pub provider_manager: Rc<ProviderManager>,
    pub user_profile_store:
        Option<Rc<sb_memory::memory::unified::user_profile_store::UserProfileStore>>,
    pub embedding_status: Rc<RefCell<BootstrapEmbeddingStatus>>,
    pub strada_deps: StradaDepsStatus,
    pub boot_report: BootReport,
    pub provider_router: Option<Rc<ProviderRouter>>,
}

/// `flattenConfig`: every leaf under its dotted name; an array is a leaf.
pub fn flatten_config(value: &Value) -> Object {
    fn walk(out: &mut Object, members: &Object, prefix: &str) {
        for (name, value) in members.iter() {
            let name = name.to_string_lossy();
            let key = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}.{name}")
            };
            match value {
                Value::Object(inner) => walk(out, inner, &key),
                leaf => {
                    out.insert(key, leaf.clone());
                }
            }
        }
    }
    let mut out = Object::new();
    if let Value::Object(members) = value {
        walk(&mut out, members, "");
    }
    out
}

pub fn register_dashboard_post_boot_stage(
    params: DashboardPostBootParams,
    deps: &DashboardPostBootStageDeps,
) -> Result<(), AppError> {
    let Some(dashboard) = params.dashboard else {
        return Ok(());
    };

    if let Some(manager) = params.agent_manager {
        dashboard.register_agent_services(AgentServices {
            agent_manager: Some(Rc::new(dashboard_views::Agents(manager))),
            agent_budget_tracker: params
                .agent_budget_tracker
                .map(|tracker| Rc::new(dashboard_views::AgentBudgets(tracker)) as Rc<_>),
        });
    }

    if let Some(context) = &params.daemon_context {
        let context = context.borrow();
        dashboard.register_consolidation_deployment_services(ConsolidationServices {
            consolidation_engine: context
                .consolidation_engine
                .clone()
                .map(|engine| Rc::new(dashboard_views::Consolidation(engine)) as Rc<_>),
            deployment_executor: context
                .deployment_executor
                .clone()
                .map(|executor| Rc::new(dashboard_views::Deployments(executor)) as Rc<_>),
            readiness_checker: context.readiness_checker.clone(),
        });
    }

    let flat = match &deps.flatten_config {
        Some(flatten) => flatten(&params.config),
        None => flatten_config(&params.config.to_value()),
    };

    let providers: Rc<ProviderManager> = params.provider_manager.clone();
    let llm_provider = chosen_provider(
        providers,
        sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType::Analysis,
    )?;
    dashboard.register_extended_services(ExtendedServices {
        tool_registry: Some(Rc::new(dashboard_views::Inventory(params.tool_registry))),
        task_manager: Some(Rc::new(dashboard_views::Tasks(params.task_manager))),
        orchestrator_sessions: Some(Rc::new(dashboard_views::Sessions(params.orchestrator))),
        soul_loader: Some(Rc::new(dashboard_views::Soul(params.soul_loader))),
        config_snapshot: Some(Rc::new(move || flat.clone())),
        llm_provider: Some(llm_provider),
        provider_manager: Some(Rc::new(dashboard_views::Providers(params.provider_manager))),
        user_profile_store: params.user_profile_store.map(|store| store as Rc<_>),
        embedding_status_provider: Some(Rc::new(dashboard_views::Embedding(
            params.embedding_status,
        ))),
        strada_deps: Some(params.strada_deps),
        boot_report: Some(params.boot_report),
    });

    if let Some(router) = params.provider_router {
        dashboard.set_provider_router(Rc::new(dashboard_views::Router(router)));
    }
    Ok(())
}

pub type BeforeConnect =
    Box<dyn FnOnce() -> sb_contracts::LocalFuture<'static, Result<(), AppError>>>;

pub struct ChannelStartupParams {
    pub before_channel_connect: Option<BeforeConnect>,
    pub channel: Rc<dyn IChannelAdapter>,
    pub logger: &'static Logger,
    pub config: Rc<Config>,
    pub channel_type: String,
    pub daemon_mode: bool,
    pub provider_healthy: Option<bool>,
    pub embedding_status: BootstrapEmbeddingStatus,
    pub deployment_wired: bool,
    pub alerting_wired: bool,
    pub backup_wired: bool,
    pub strada_mcp_runtime: Option<StradaMcpRuntimeStatusLike>,
    /// Why Strada.MCP did not load (refused by the trust gate, or threw).
    pub strada_mcp_load_failure: Option<StradaMcpLoadFailure>,
    /// The boot's dependency scan, for the Strada.Modules line.
    pub strada_deps: Option<StradaDepsStatus>,
    pub primary_provider_supports_streaming: Option<bool>,
    /// Whether a SupervisorBrain was actually constructed this boot.
    pub supervisor_wired: Option<bool>,
    pub multi_agent_wired: bool,
    pub delegation_wired: bool,
    /// What the vaults registered this boot actually retrieve with.
    pub vault_retrieval: Option<VaultRetrieval>,
    pub startup_notices: Rc<RefCell<Vec<String>>>,

    // What `resolveRuntimePaths` and the probe read of the process.
    pub env: Env,
    pub module_dir: String,
}

pub async fn finalize_channel_startup_stage(
    mut params: ChannelStartupParams,
) -> Result<BootReport, AppError> {
    let logger = params.logger;
    match params.before_channel_connect.take() {
        Some(before) => start(before()).await?,
        None => yield_now().await,
    }
    let channel = params.channel.clone();
    start(async move { channel.connect().await }).await?;
    let _ = logger.info("Strada Brain is running!", None);

    // Prove the gates fire before trusting them for a whole campaign.
    yield_now().await;
    match probe_gate_liveness(&params.env) {
        Ok(probes) => {
            let liveness = summarize_gate_liveness(&probes);
            let _ = logger.info(liveness.summary.as_str(), None);
            for dead in liveness.dead {
                let _ = logger.error(dead.as_str(), None);
                params.startup_notices.borrow_mut().push(dead);
            }
        }
        Err(detail) => {
            let _ = logger.error(
                "Gate liveness probe itself failed",
                meta([("error", detail.as_str().into())]),
            );
            params
                .startup_notices
                .borrow_mut()
                .push(format!("GATE DEAD: liveness probe crashed — {detail}"));
        }
    }

    // Multi-agent is built only in daemon mode.
    if params.config.agent.enabled && !params.multi_agent_wired {
        params.startup_notices.borrow_mut().push(if params.daemon_mode {
            "Multi-agent orchestration is enabled but was not built this boot; chats run on the single-agent path.".to_owned()
        } else {
            "Multi-agent orchestration and delegation are enabled (MULTI_AGENT_ENABLED=true) but are built only in daemon mode, and STRADA_DAEMON_ENABLED=false: chats run on the single-agent path, without per-chat agents or delegate tools.".to_owned()
        });
    }

    // A setting a release stopped reading is named here, not silently ignored.
    for name in params.config.retired_settings.iter().flatten() {
        params
            .startup_notices
            .borrow_mut()
            .push(describe_retired_setting(name));
    }

    let surroundings = Surroundings {
        env: params.env.clone(),
        module_dir: params.module_dir.clone(),
    };
    let install_root = resolve_runtime_paths(&RuntimePathOptions {
        env: Some(params.env.clone()),
        module_dir: Some(params.module_dir.clone()),
        ..RuntimePathOptions::default()
    })
    .install_root;
    let status = &params.embedding_status;
    let options = CapabilitySnapshotOptions {
        config: &params.config,
        surroundings,
        install_root: Some(install_root),
        channel_type: params.channel_type.clone(),
        channel_healthy: Some(params.channel.is_healthy()),
        daemon_mode: params.daemon_mode,
        provider_healthy: params.provider_healthy,
        embedding_status: Some(EmbeddingStatusLike {
            state: match status.state {
                EmbeddingState::Disabled => ReportedEmbedding::Disabled,
                EmbeddingState::Active => ReportedEmbedding::Active,
                EmbeddingState::Degraded => ReportedEmbedding::Degraded,
            },
            verified: status.verified,
            using_hash_fallback: status.using_hash_fallback,
            notice: status.notice.clone(),
        }),
        deployment_wired: params.deployment_wired,
        alerting_wired: params.alerting_wired,
        backup_wired: params.backup_wired,
        strada_mcp_runtime: params.strada_mcp_runtime.clone(),
        strada_mcp_load_failure: params.strada_mcp_load_failure.as_ref().map(|failure| {
            McpLoadFailure {
                refused: failure.refused,
                detail: JsString::to_string_lossy(&failure.detail),
            }
        }),
        strada_deps: params.strada_deps.as_ref(),
        primary_provider_supports_streaming: params.primary_provider_supports_streaming,
        supervisor_wired: params.supervisor_wired.map(|wired| {
            if wired {
                SupervisorWired::Yes
            } else {
                SupervisorWired::No
            }
        }),
        multi_agent_wired: Some(params.multi_agent_wired),
        delegation_wired: Some(params.delegation_wired),
        vault_retrieval: params.vault_retrieval,
    };
    let notices = params.startup_notices.borrow().clone();
    let report = build_boot_report(&options, Some(notices.clone()));

    let stages = report
        .stages
        .iter()
        .map(|stage| {
            let mut out = Object::new();
            out.insert("id", stage.id.as_str());
            out.insert("status", stage.status.as_str());
            Value::Object(out)
        })
        .collect();
    let _ = logger.info(
        "Boot report",
        meta([
            ("summary", summarize_boot_report(&report).as_str().into()),
            ("stages", Value::Array(stages)),
        ]),
    );
    let mut said = std::collections::HashSet::new();
    for notice in notices.iter().filter(|notice| said.insert(notice.as_str())) {
        let _ = logger.warn(format!("Startup notice: {notice}").as_str(), None);
    }

    Ok(report)
}
