//! The stage results and the collaborators each stage is given
//! (`core/bootstrap-stages/bootstrap-stages-types.ts`).
//!
//! An optional factory is what the original writes as `deps.createX?.(..) ?? new X(..)`: none
//! means the stage builds the real thing.

// The factories are written out as the original declares them.
#![allow(clippy::type_complexity)]

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_budget::daemon::budget::budget_tracker::BudgetTracker;
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_interface::IChannelAdapter;
use sb_contracts::config::subsystem_config_types::DeploymentConfig;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::daemon::daemon_events::DaemonEvent;
use sb_contracts::daemon::daemon_types::{
    FileWatchTriggerDef, HeartbeatTriggerDef, ITrigger, TriggerMetadata,
};
use sb_contracts::goals::types::GoalTree;
use sb_contracts::rag::rag_interface::IRAGPipeline;
use sb_contracts::traits::CampaignControl;
use sb_daemon::daemon::dedup::trigger_deduplicator::TriggerDeduplicator;
use sb_daemon::daemon::deployment::deployment_executor::{
    DeploymentExecutor, DeploymentExecutorOptions,
};
use sb_daemon::daemon::heartbeat_loop::HeartbeatLoop;
use sb_daemon::daemon::real_tree_guardian::RealTreeGuardian;
use sb_daemon::daemon::resilience::circuit_breaker::CircuitBreaker;
use sb_daemon::daemon::security::approval_queue::ApprovalQueue;
use sb_daemon::daemon::security::daemon_security_policy::DaemonSecurityPolicy;
use sb_daemon::daemon::trigger_registry::TriggerRegistry;
use sb_daemon::daemon::triggers::deploy_trigger::DeployTrigger;
use sb_daemon::daemon::triggers::deploy_trigger::{DeploymentRunner, ReadinessSource};
use sb_daemon::daemon::triggers::webhook_trigger::WebhookTrigger;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::ConsensusManager;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_kernel::agent_core::routing::trajectory_phase_signal_retriever::TrajectoryPhaseSignalRetriever;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::chains::chain_detector::ChainDetector;
use sb_learning::learning::chains::chain_manager::ChainManager;
use sb_learning::learning::chains::chain_synthesizer::ChainSynthesizer;
use sb_learning::learning::chains::chain_validator::ChainValidator;
use sb_learning::learning::hooks::error_learning_hooks::ErrorLearningHooks;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, ScopeContext};
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::pipeline::learning_queue::LearningQueue;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_memory::memory::unified::consolidation_engine::ConsolidationEngineOptions;
use sb_memory::memory::unified::session_summarizer::SessionSummarizer;
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::agent_manager::AgentManager;
use sb_orchestrate::agents::multi::agent_manager::AgentManagerOptions;
use sb_orchestrate::agents::multi::agent_registry::AgentRegistry;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::DelegationManager;
use sb_orchestrate::agents::multi::delegation::delegation_manager::DelegationManagerOptions;
use sb_orchestrate::agents::multi::delegation::delegation_tool::DelegationParent;
use sb_orchestrate::agents::multi::delegation::delegation_tool::Delegator;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_prompt::agents::soul::soul_loader::{SoulLoader, SoulLoaderOptions};
use sb_providers::agents::providers::dynamic_behavioral_profiles::DynamicBehavioralProfileStore;
use sb_providers::agents::providers::dynamic_profile_persistence::SqliteDynamicProfilePersistence;
use sb_providers::agents::providers::model_intelligence::ModelIntelligenceService;
use sb_providers::agents::providers::provider_manager::ProviderManager;
use sb_providers::agents::providers::provider_model_catalog::ProviderModelCatalog;
use sb_providers::agents::providers::selection::probe_seats::ProbeSeats;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::{IdentityState, IdentityStateManager};
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_records::tasks::task_storage::TaskStorage;
use sb_security::security::auth::AuthManager;
use sb_security::security::dm_policy::DMPolicy;
use sb_security::security::rate_limiter::RateLimiter;
use sb_tasks::tasks::background_executor::{BackgroundExecutor, BackgroundExecutorOptions};
use sb_tasks::tasks::command_handler::CommandHandler;
use sb_tasks::tasks::message_router::MessageRouter;
use sb_tasks::tasks::progress_reporter::{ProgressReporter, StagedRunResponses};
use sb_tasks::tasks::task_manager::TaskManager;
use sb_web::daemon::daemon_cli::{DaemonConsolidation, DaemonReadiness};
use sb_web::dashboard::server::DashboardServer;

use crate::core::auto_updater::AutoUpdater;
use crate::core::chain_readiness::ChainReadinessVerdict;
use crate::core::channel_activity_registry::ChannelActivityRegistry;

/// The one identity manager of the process: the boot, the heartbeat loop and the uptime timer
/// change its counters.
pub type SharedIdentity = Rc<std::cell::RefCell<IdentityStateManager>>;

/// A promise of a boot step. `Err` is what the original throws.
pub type BootFuture<T> = Pin<Box<dyn Future<Output = Result<T, AppError>>>>;

/// The served catalog and the seats it lists, for model selection.
#[derive(Clone)]
pub struct ServedModels {
    pub catalog: Rc<ProviderModelCatalog>,
    pub seats: Rc<dyn ProbeSeats>,
}

/// What the providers stage gives. `M` is the provider manager; a test hands in another.
pub struct ProviderInitResult<M = ProviderManager> {
    pub manager: Rc<M>,
    pub notices: Vec<String>,
    pub health_check_passed: Option<bool>,
    pub served: Option<ServedModels>,
    /// Provider-chain verdict shared with setup save and `strada doctor`.
    pub chain_readiness: Option<ChainReadinessVerdict>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddingState {
    Disabled,
    Active,
    Degraded,
}

impl EmbeddingState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Active => "active",
            Self::Degraded => "degraded",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BootstrapEmbeddingStatus {
    pub state: EmbeddingState,
    pub rag_enabled: bool,
    pub configured_provider: String,
    pub configured_model: Option<String>,
    pub configured_dimensions: Option<f64>,
    pub resolved_provider_name: Option<String>,
    pub resolution_source: Option<String>,
    pub active_dimensions: Option<f64>,
    pub verified: bool,
    pub using_hash_fallback: bool,
    pub notice: Option<String>,
}

/// `E` is the cached embedding provider.
pub struct EmbeddingResolutionResult<E> {
    pub cached_provider: Option<Rc<E>>,
    pub notice: Option<String>,
    pub status: BootstrapEmbeddingStatus,
}

pub struct RagResult<E> {
    pub pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub cached_provider: Option<Rc<E>>,
    pub notice: Option<String>,
}

#[derive(Default)]
pub struct LearningResult {
    pub pipeline: Option<Rc<LearningPipeline>>,
    pub storage: Option<LearningStorage>,
    pub pattern_matcher: Option<Rc<PatternMatcher>>,
    /// The error-learning hooks, for the per-task engine to use.
    pub error_learning_hooks: Option<Rc<ErrorLearningHooks>>,
    pub event_bus: Option<sb_rt::Bus<LearningEvent>>,
    pub learning_queue: Option<Rc<LearningQueue>>,
    pub intervention_engine: Option<Rc<InterventionEngine>>,
    pub notices: Vec<String>,
}

pub struct ProviderRuntimeStageResult<M, Mem: ?Sized, Ch: ?Sized, E> {
    pub provider_init: ProviderInitResult<M>,
    pub memory_manager: Option<Rc<Mem>>,
    pub channel: Rc<Ch>,
    pub cached_embedding_provider: Option<Rc<E>>,
    pub embedding_status: BootstrapEmbeddingStatus,
    pub startup_notices: Vec<String>,
}

pub struct KnowledgeStageResult {
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub learning_result: LearningResult,
    pub startup_notices: Vec<String>,
}

/// A server the ops stage started: `stop(): Promise<void> | void`.
pub trait StoppableServer {
    fn stop(self: Rc<Self>) -> sb_rt::Task<Result<(), String>>;
}

pub struct OpsMonitoringStageResult {
    pub dashboard: Option<Rc<DashboardServer>>,
    pub stoppable_servers: Vec<Rc<dyn StoppableServer>>,
    pub rate_limiter: Option<Rc<RateLimiter>>,
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
}

#[derive(Default)]
pub struct RuntimeStateStageResult {
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
    pub identity_manager: Option<SharedIdentity>,
    pub uptime_interval: Option<sb_rt::TimerHandle>,
    pub runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    pub instinct_retriever: Option<Rc<InstinctRetriever>>,
    pub trajectory_replay_retriever: Option<Rc<TrajectoryReplayRetriever>>,
}

#[derive(Default)]
pub struct GoalContextStageResult {
    pub goal_storage: Option<Rc<GoalStorage>>,
    pub goal_decomposer: Option<Rc<GoalDecomposer>>,
    pub interrupted_goal_trees: Vec<GoalTree>,
    pub crash_context: Option<CrashRecoveryContext>,
}

pub struct SessionRuntimeStageResult {
    pub soul_loader: Rc<SoulLoader>,
    pub session_summarizer: Option<Rc<SessionSummarizer>>,
    pub user_profile_store: Option<Rc<UserProfileStore>>,
    pub task_execution_store: Option<Rc<TaskExecutionStore>>,
    pub dm_policy: Rc<DMPolicy>,
}

pub struct TaskRuntimeStageResult {
    pub daemon_event_bus: Option<sb_rt::Bus<DaemonEvent>>,
    pub task_storage: Rc<TaskStorage>,
    pub background_executor: Rc<BackgroundExecutor>,
    pub task_manager: Rc<TaskManager>,
    pub auto_updater: Option<Rc<AutoUpdater>>,
    pub project_scope_fingerprint: Option<sb_js::JsString>,
    pub command_handler: Rc<CommandHandler>,
    pub message_router: Rc<MessageRouter>,
    /// Kept so that shutdown can dispose it.
    pub progress_reporter: Rc<ProgressReporter>,
    pub campaign_manager: Option<Rc<dyn CampaignControl>>,
    /// The detect-and-fix loop for the real project tree.
    pub real_tree_guardian: Option<Rc<RealTreeGuardian>>,
    /// The same manager as `campaign_manager`, for what the composition root wires on it.
    pub campaign: Option<Rc<sb_campaign::campaign::campaign_manager::manager::CampaignManager>>,
}

pub struct DaemonTriggerStageResult {
    pub heartbeat_path: String,
    pub webhook_triggers: LinkedHashMap<String, Rc<WebhookTrigger>>,
}

pub struct DaemonHeartbeatStageResult {
    pub daemon_storage: Rc<DaemonStorage>,
    pub trigger_registry: Rc<TriggerRegistry>,
    pub budget_tracker: Rc<BudgetTracker>,
    pub approval_queue: Rc<ApprovalQueue>,
    pub security_policy: Rc<DaemonSecurityPolicy>,
    pub heartbeat_loop: Rc<HeartbeatLoop>,
    pub webhook_triggers: LinkedHashMap<String, Rc<WebhookTrigger>>,
    pub unified_budget_manager: Rc<UnifiedBudgetManager>,
}

#[derive(Default)]
pub struct MultiAgentDelegationStageResult {
    pub agent_manager: Option<Rc<AgentManager>>,
    pub agent_budget_tracker: Option<Rc<AgentBudgetTracker>>,
    pub delegation_manager: Option<Rc<DelegationManager>>,
}

#[derive(Default)]
pub struct MemoryConsolidationStageResult {
    pub consolidation_engine: Option<Rc<dyn DaemonConsolidation>>,
}

#[derive(Default)]
pub struct DeploymentStageResult {
    pub deployment_executor: Option<Rc<DeploymentExecutor>>,
    pub readiness_checker: Option<Rc<dyn DaemonReadiness>>,
    pub deploy_trigger: Option<DeployTrigger>,
}

#[derive(Default)]
pub struct RuntimeIntelligenceStageResult {
    pub model_intelligence: Option<Rc<ModelIntelligenceService>>,
    pub provider_router: Option<Rc<ProviderRouter>>,
    pub consensus_manager: Option<Rc<ConsensusManager>>,
    pub confidence_estimator: Option<Rc<ConfidenceEstimator>>,
    /// The telemetry-blended per-model profiles.
    pub dynamic_profiles: Option<Rc<DynamicBehavioralProfileStore>>,
    /// The SQLite handle behind them; closed on shutdown.
    pub dynamic_profile_persistence: Option<Rc<SqliteDynamicProfilePersistence>>,
}

#[derive(Default)]
pub struct ToolChainStageResult {
    pub chain_manager: Option<Rc<ChainManager>>,
}

/// The deployment readiness checker as the deploy stage uses it.
pub trait DeploymentReadinessCheckerContract: DaemonReadiness {
    fn validate_script_path(&self, script_path: &str) -> Result<(), AppError>;
    /// The checker as the deploy trigger takes it.
    fn source(self: Rc<Self>) -> Rc<dyn ReadinessSource>;
}

pub type DeploymentExecutorContract = Rc<DeploymentExecutor>;
pub type DeploymentTriggerContract = DeployTrigger;

/// The embedding provider as the stages take it.
pub type CachedEmbedding<E> = Option<Rc<E>>;

pub struct ProviderRuntimeStageDeps<M, Mem: ?Sized, Ch: ?Sized, E> {
    pub initialize_auth: Box<dyn Fn(&Config, &str) -> Result<Rc<AuthManager>, AppError>>,
    pub resolve_and_cache_embeddings:
        Box<dyn Fn(Rc<Config>) -> BootFuture<EmbeddingResolutionResult<E>>>,
    pub initialize_ai_provider: Box<dyn Fn(Rc<Config>) -> BootFuture<ProviderInitResult<M>>>,
    pub initialize_memory: Box<dyn Fn(Rc<Config>, Option<Rc<E>>) -> BootFuture<Option<Rc<Mem>>>>,
    pub initialize_channel: Box<dyn Fn(String, Rc<Config>, Rc<AuthManager>) -> BootFuture<Rc<Ch>>>,
    pub is_transient_embedding_verification_error: Box<dyn Fn(&str) -> bool>,
}

pub struct KnowledgeStageDeps<E> {
    pub initialize_rag: Box<dyn Fn(Rc<Config>, Option<Rc<E>>) -> BootFuture<RagResult<E>>>,
    pub initialize_learning: Box<
        dyn Fn(
            Rc<Config>,
            Option<Rc<E>>,
            Option<Rc<sb_config::config::strada_deps::StradaDepsStatus>>,
        ) -> BootFuture<LearningResult>,
    >,
}

pub struct OpsMonitoringStageDeps<Mem: ?Sized> {
    pub initialize_dashboard:
        Box<dyn Fn(Rc<Config>, Option<Rc<Mem>>) -> BootFuture<Option<Rc<DashboardServer>>>>,
    pub initialize_rate_limiter: Box<dyn Fn(&Config) -> Result<Option<Rc<RateLimiter>>, AppError>>,
}

#[derive(Default)]
pub struct RuntimeStateStageDeps {
    pub create_metrics_storage: Option<Box<dyn Fn(&str) -> Rc<MetricsStorage>>>,
    pub create_metrics_recorder: Option<Box<dyn Fn(Rc<MetricsStorage>) -> Rc<MetricsRecorder>>>,
    pub create_identity_manager: Option<Box<dyn Fn(&str, &str) -> SharedIdentity>>,
    pub create_runtime_artifact_manager:
        Option<Box<dyn Fn(LearningStorage) -> Rc<RuntimeArtifactManager>>>,
    pub create_instinct_retriever: Option<
        Box<
            dyn Fn(
                Rc<PatternMatcher>,
                ScopeContext,
                Option<LearningStorage>,
                Option<Rc<MetricsRecorder>>,
                Option<sb_learning::agents::instinct_retriever::OutcomeHook>,
            ) -> Rc<InstinctRetriever>,
        >,
    >,
    pub create_trajectory_replay_retriever:
        Option<Box<dyn Fn(LearningStorage) -> Rc<TrajectoryReplayRetriever>>>,
}

pub type DetectInterruptedTrees = Box<dyn Fn(&GoalStorage) -> Result<Vec<GoalTree>, String>>;
pub type BuildCrashRecoveryContext =
    Box<dyn Fn(bool, &IdentityState, Option<Vec<GoalTree>>) -> Option<CrashRecoveryContext>>;

#[derive(Default)]
pub struct GoalContextStageDeps {
    /// `Err` is what the factory throws.
    pub create_goal_storage: Option<Box<dyn Fn(&str) -> Result<GoalStorage, String>>>,
    pub create_goal_decomposer:
        Option<Box<dyn Fn(Rc<dyn IAIProvider>, f64) -> Result<Rc<GoalDecomposer>, String>>>,
    pub detect_interrupted_trees: Option<DetectInterruptedTrees>,
    pub build_crash_recovery_context: Option<BuildCrashRecoveryContext>,
}

#[derive(Default)]
pub struct ToolRegistryStageDeps {
    pub get_daemon_status: Option<sb_toolset::core::tool_registry::DaemonStatusSource>,
}

#[derive(Default)]
pub struct SessionRuntimeStageDeps {
    pub create_soul_loader: Option<Box<dyn Fn(&str, SoulLoaderOptions) -> Rc<SoulLoader>>>,
    pub create_session_summarizer:
        Option<Box<dyn Fn(Rc<dyn IAIProvider>, Rc<TaskExecutionStore>) -> Rc<SessionSummarizer>>>,
    pub create_dm_policy: Option<Box<dyn Fn() -> Rc<DMPolicy>>>,
}

#[derive(Default)]
pub struct TaskRuntimeStageDeps {
    pub create_task_storage: Option<Box<dyn Fn(&str) -> Rc<TaskStorage>>>,
    pub create_daemon_event_bus: Option<Box<dyn Fn() -> sb_rt::Bus<DaemonEvent>>>,
    pub create_background_executor:
        Option<Box<dyn Fn(BackgroundExecutorOptions) -> Rc<BackgroundExecutor>>>,
    pub create_task_manager:
        Option<Box<dyn Fn(Rc<TaskStorage>, Rc<BackgroundExecutor>) -> Rc<TaskManager>>>,
    pub create_auto_updater: Option<
        Box<
            dyn Fn(
                Rc<Config>,
                Rc<ChannelActivityRegistry>,
                Rc<BackgroundExecutor>,
            ) -> Rc<AutoUpdater>,
        >,
    >,
    pub create_project_scope_fingerprint: Option<Box<dyn Fn(&str) -> sb_js::JsString>>,
    pub create_command_handler: Option<Box<dyn Fn(CommandHandlerParams) -> Rc<CommandHandler>>>,
    pub create_message_router: Option<Box<dyn Fn(MessageRouterParams) -> Rc<MessageRouter>>>,
    pub create_progress_reporter: Option<
        Box<
            dyn Fn(
                Rc<dyn IChannelAdapter>,
                Rc<TaskManager>,
                Rc<Config>,
                Option<Rc<dyn StagedRunResponses>>,
            ) -> Rc<ProgressReporter>,
        >,
    >,
    /// For tests: what the campaign layer was built with, once it is built.
    #[cfg(any(test, feature = "test-hooks"))]
    pub observe_campaign: Option<Box<dyn Fn(CampaignBuilt)>>,
    /// For tests: stands around the provider source the acceptance writer picks from.
    #[cfg(any(test, feature = "test-hooks"))]
    pub wrap_writer_source: Option<WrapWriterSource>,
}

#[cfg(any(test, feature = "test-hooks"))]
pub type WrapWriterSource = Box<
    dyn Fn(
        Rc<dyn sb_acceptance::campaign::acceptance::writer_select::WriterProviderSource>,
    ) -> Rc<dyn sb_acceptance::campaign::acceptance::writer_select::WriterProviderSource>,
>;

/// The campaign manager and what the stage gave it.
#[cfg(any(test, feature = "test-hooks"))]
pub struct CampaignBuilt {
    pub manager: Rc<sb_campaign::campaign::campaign_manager::manager::CampaignManager>,
    pub planner: Rc<sb_campaign::campaign::campaign_planner::CampaignPlanner>,
    pub style_analysis: Rc<sb_unity::agents::style::style_analysis::StyleAnalysis>,
    pub acceptance_author: Rc<sb_acceptance::campaign::acceptance::author::AcceptanceAuthor>,
    pub vision_provider:
        Option<Rc<dyn sb_contracts::agents::providers::provider_interface::IAIProvider>>,
    pub storage: Rc<sb_acceptance::campaign::campaign_storage::CampaignStorage>,
    pub max_requirement_rows: Option<f64>,
    pub run_acceptance_suite: Option<sb_acceptance::campaign::scope_types::AcceptanceSuiteRunner>,
    pub device_installer: Option<Rc<dyn sb_acceptance::campaign::device_run::DeviceInstaller>>,
}

pub struct CommandHandlerParams {
    pub task_manager: Rc<TaskManager>,
    pub channel: Rc<dyn IChannelAdapter>,
    pub provider_manager: Rc<ProviderManager>,
    pub dm_policy: Rc<DMPolicy>,
    pub user_profile_store: Option<Rc<UserProfileStore>>,
    pub soul_loader: Rc<SoulLoader>,
    pub runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    pub project_scope_fingerprint: Option<sb_js::JsString>,
    pub autonomous_default_enabled: bool,
    pub autonomous_default_hours: f64,
}

pub struct MessageRouterParams {
    pub task_manager: Rc<TaskManager>,
    pub command_handler: Rc<CommandHandler>,
    pub channel: Rc<dyn IChannelAdapter>,
    pub startup_notices: Vec<String>,
    pub burst_window_ms: f64,
    pub max_burst_messages: f64,
}

pub type CreateCronTrigger = Box<dyn Fn(TriggerMetadata, &str, Option<&str>) -> Rc<dyn ITrigger>>;

#[derive(Default)]
pub struct DaemonTriggerStageDeps {
    pub read_file: Option<Box<dyn Fn(&str) -> std::io::Result<String>>>,
    pub parse_heartbeat_file: Option<
        Box<
            dyn Fn(
                &str,
                sb_daemon::daemon::heartbeat_parser::TimeConfig,
            ) -> Vec<HeartbeatTriggerDef>,
        >,
    >,
    pub create_cron_trigger: Option<CreateCronTrigger>,
    pub create_file_watch_trigger: Option<Box<dyn Fn(&FileWatchTriggerDef) -> Rc<dyn ITrigger>>>,
    pub create_webhook_trigger:
        Option<Box<dyn Fn(&str, &sb_js::JsString, Option<f64>) -> Rc<WebhookTrigger>>>,
}

#[derive(Default)]
pub struct DaemonHeartbeatStageDeps {
    /// `extends DaemonTriggerStageDeps`.
    pub triggers: DaemonTriggerStageDeps,
    pub create_daemon_storage: Option<Box<dyn Fn(&str) -> Rc<DaemonStorage>>>,
    pub create_trigger_registry: Option<Box<dyn Fn() -> Rc<TriggerRegistry>>>,
    pub create_budget_tracker: Option<Box<dyn Fn(Rc<DaemonStorage>, &Config) -> Rc<BudgetTracker>>>,
    pub create_approval_queue: Option<
        Box<
            dyn Fn(
                Rc<DaemonStorage>,
                f64,
                Option<Rc<dyn sb_rt::Emit<DaemonEvent>>>,
            ) -> Rc<ApprovalQueue>,
        >,
    >,
    pub create_security_policy: Option<
        Box<
            dyn Fn(
                Box<dyn Fn(&str) -> Option<bool>>,
                Rc<ApprovalQueue>,
                Vec<String>,
            ) -> Rc<DaemonSecurityPolicy>,
        >,
    >,
    pub create_trigger_deduplicator: Option<Box<dyn Fn(f64) -> Rc<TriggerDeduplicator>>>,
    pub create_heartbeat_loop: Option<Box<dyn Fn(HeartbeatLoopParts) -> Rc<HeartbeatLoop>>>,
}

pub struct HeartbeatLoopParts {
    pub trigger_registry: Rc<TriggerRegistry>,
    pub task_manager: Rc<TaskManager>,
    pub budget_tracker: Rc<BudgetTracker>,
    pub security_policy: Rc<DaemonSecurityPolicy>,
    pub approval_queue: Rc<ApprovalQueue>,
    pub daemon_storage: Rc<DaemonStorage>,
    pub identity_manager: Option<SharedIdentity>,
    pub daemon_event_bus: Rc<dyn sb_rt::Emit<DaemonEvent>>,
    pub config: Rc<Config>,
    pub deduplicator: Rc<TriggerDeduplicator>,
}

#[derive(Default)]
pub struct MultiAgentDelegationStageDeps {
    pub create_agent_registry:
        Option<Box<dyn Fn(sb_sqlite::Db, sb_sqlite::Handle) -> Rc<AgentRegistry>>>,
    pub create_agent_budget_tracker:
        Option<Box<dyn Fn(Rc<DaemonStorage>) -> Rc<AgentBudgetTracker>>>,
    pub create_agent_manager: Option<Box<dyn Fn(AgentManagerOptions) -> Rc<AgentManager>>>,
    pub create_delegation_log: Option<
        Box<dyn Fn(sb_sqlite::Db, sb_sqlite::Handle) -> Result<Rc<DelegationLog>, AppError>>,
    >,
    pub create_tier_router: Option<CreateTierRouter>,
    pub create_delegation_manager:
        Option<Box<dyn Fn(DelegationManagerOptions) -> Rc<DelegationManager>>>,
    pub create_delegation_tools: Option<CreateDelegationTools>,
    pub default_delegation_types:
        Option<Vec<sb_contracts::config::subsystem_config_types::DelegationTypeConfig>>,
}

pub type CreateTierRouter = Box<
    dyn Fn(
        &[(
            sb_contracts::config::subsystem_config_types::ModelTier,
            String,
        )],
        sb_sqlite::Db,
        sb_sqlite::Handle,
    ) -> Result<Rc<TierRouter>, AppError>,
>;

pub type CreateDelegationTools = Rc<
    dyn Fn(
        &[sb_contracts::config::subsystem_config_types::DelegationTypeConfig],
        &Rc<dyn Delegator>,
        &DelegationParent,
        f64,
        f64,
    ) -> Vec<Rc<dyn ITool>>,
>;

/// The consolidation engine as this stage and the heartbeat loop use it.
pub trait StageConsolidation: DaemonConsolidation {
    /// The log ids of the merges decided on character histograms.
    fn find_histogram_merges(&self) -> Result<Vec<String>, AppError>;
    fn cycles(self: Rc<Self>) -> Rc<dyn sb_daemon::daemon::heartbeat_loop::ConsolidationEngine>;
}

pub type CreateConsolidationEngine =
    Box<dyn Fn(ConsolidationEngineOptions) -> Result<Rc<dyn StageConsolidation>, AppError>>;

#[derive(Default)]
pub struct MemoryConsolidationStageDeps {
    pub create_memory_consolidation_engine: Option<CreateConsolidationEngine>,
}

pub type CreateReadinessChecker = Box<
    dyn Fn(DeploymentConfig, &str) -> Result<Rc<dyn DeploymentReadinessCheckerContract>, AppError>,
>;

pub type CreateDeploymentExecutor = Box<
    dyn Fn(
        DeploymentConfig,
        &str,
        sb_sqlite::Db,
        sb_sqlite::Handle,
        DeploymentExecutorOptions,
    ) -> Result<Rc<DeploymentExecutor>, AppError>,
>;

pub type CreateDeployTrigger = Box<
    dyn Fn(
        Rc<dyn ReadinessSource>,
        Rc<ApprovalQueue>,
        Rc<CircuitBreaker>,
        Rc<dyn DeploymentRunner>,
        DeploymentConfig,
    ) -> DeploymentTriggerContract,
>;

pub type RegisterDeployApprovalBridge =
    Box<dyn Fn(Rc<sb_rt::Bus<DaemonEvent>>, Rc<ApprovalQueue>, DeploymentTriggerContract)>;

#[derive(Default)]
pub struct DeploymentStageDeps {
    pub create_readiness_checker: Option<CreateReadinessChecker>,
    pub create_deployment_executor: Option<CreateDeploymentExecutor>,
    pub create_deploy_circuit_breaker: Option<Box<dyn Fn(f64, f64, f64) -> Rc<CircuitBreaker>>>,
    pub create_deploy_trigger: Option<CreateDeployTrigger>,
    pub register_deploy_approval_bridge: Option<RegisterDeployApprovalBridge>,
}

#[derive(Default)]
pub struct RuntimeIntelligenceStageDeps {
    pub create_model_intelligence_service:
        Option<Box<dyn Fn(f64, &str) -> Rc<ModelIntelligenceService>>>,
    pub create_trajectory_phase_signal_retriever:
        Option<Box<dyn Fn(LearningStorage) -> Rc<TrajectoryPhaseSignalRetriever>>>,
    pub create_provider_router: Option<
        Box<
            dyn Fn(
                Rc<ProviderManager>,
                Rc<Config>,
                Option<Rc<ModelIntelligenceService>>,
                Option<Rc<TrajectoryPhaseSignalRetriever>>,
                Option<Rc<DynamicBehavioralProfileStore>>,
            ) -> Rc<ProviderRouter>,
        >,
    >,
    pub create_consensus_manager: Option<Box<dyn Fn(&Config) -> Rc<ConsensusManager>>>,
    pub create_confidence_estimator: Option<Box<dyn Fn() -> Rc<ConfidenceEstimator>>>,
}

#[derive(Default)]
pub struct ToolChainStageDeps {
    pub create_chain_detector: Option<Box<dyn Fn(LearningStorage) -> Rc<ChainDetector>>>,
    pub create_chain_synthesizer: Option<Box<dyn Fn(LearningStorage) -> Rc<ChainSynthesizer>>>,
    pub create_chain_validator: Option<
        Box<
            dyn Fn(
                sb_learning::learning::chains::chain_validator::ChainValidatorDeps,
            ) -> Rc<ChainValidator>,
        >,
    >,
    pub create_chain_manager: Option<
        Box<
            dyn Fn(
                sb_learning::learning::chains::chain_manager::ChainManagerDeps,
            ) -> Rc<ChainManager>,
        >,
    >,
}

/// What a caller of `registerDashboardPostBootStage` may put in place of its own.
#[derive(Default)]
pub struct DashboardPostBootStageDeps {
    pub flatten_config: Option<Box<dyn Fn(&Config) -> sb_js::json::Object>>,
}
