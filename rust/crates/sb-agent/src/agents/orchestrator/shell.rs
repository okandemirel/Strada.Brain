//! Construction, the setters and what the other parts of the process read.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_budget::budget::events::BudgetConfigListener;
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::config_types::defaults::{
    DEFAULT_INTERACTION_CONFIG, DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS,
    DEFAULT_LLM_STREAM_STALL_TIMEOUT_MS, DEFAULT_TASK_CONFIG,
};
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::config_types::types::tasks::{InteractionConfig, TaskConfig};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_messages_interface::{ChannelType, IncomingMessage};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::skills::types::SkillEntry;
use sb_contracts::skills::types::SkillStatus;
use sb_contracts::traits::{CommandGate, ErrorLessons, MonitorSink, NodeSupervisor, TaskControl};
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::goals::goal_decomposer::GoalDecomposer;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_kernel::agent_core::control::capability_guard::CapabilityAdapter;
use sb_kernel::agent_core::control::capability_registry::CapabilityRegistry;
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::ConsensusManager;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_kernel::agent_core::routing::task_classifier::TaskClassifier;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_log::logger::Meta;
use sb_memory::memory::unified::session_summarizer::SessionSummarizer;
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_prompt::agents::orchestrator_context_builder::{
    ContextBuilderDeps, TaskExecutionContext as BuilderContext, ToolContextMetadata,
};
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::chat_scope::ChatScopedStorage;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::agent_core::control::clock::{Clock, SystemClock};
use sb_rt::{Emit, Task};
use sb_security::security::dm_policy::DMPolicy;
use sb_security::security::rate_limiter::RateLimiter;
use sb_security::security::user_authorized_paths::AuthorizedStore;
use sb_session::agents::orchestrator_session_manager::{
    InteractionPolicy, SessionManager, SessionManagerDeps,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;
use sb_verify::agents::autonomy::interaction_policy::InteractionGateState;

use super::OrchestratorChannel;
use super::run_scope::TaskExecutionContext;
use super::tool_view::WorkerToolMetadata;
use super::{Orchestrator, SharedInteractionPolicy};
use crate::error::AgentError;

impl InteractionPolicy for SharedInteractionPolicy {
    fn get(&self, chat_id: &str) -> Option<InteractionGateState> {
        self.0.borrow().get(chat_id).cloned()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComplexityThreshold {
    Moderate,
    #[default]
    Complex,
}

/// What `lastRoutingByChat` keeps.
#[derive(Clone, Debug)]
pub struct Routing {
    pub channel_type: ChannelType,
    pub user_id: String,
    pub conversation_id: Option<String>,
}

pub(crate) struct BudgetWiring {
    pub(crate) manager: Rc<UnifiedBudgetManager>,
    listener: BudgetConfigListener,
}

impl BudgetWiring {
    /// The unsubscribe function `onConfigUpdated` gave.
    fn unsubscribe(&self) {
        (self.manager.on_config_updated(self.listener.clone()))();
    }
}

/// What a hot load answers: `SkillHotLoadVerdict`, with the tools as the run can hold them.
#[derive(Clone)]
pub struct SkillLoadVerdict {
    pub status: SkillStatus,
    /// Directory the loaded entry came from.
    pub path: String,
    pub gate_reason: Option<String>,
    /// The tools this load registered.
    pub tools: Option<Vec<Rc<dyn ITool>>>,
}

/// `onSkillCreated`.
pub type SkillLoader =
    Rc<dyn Fn(String) -> LocalFuture<'static, Result<Option<SkillLoadVerdict>, AppError>>>;

pub const MAX_LAST_ROUTING_ENTRIES: usize = 1000;

/// What the constructor of the original takes.
pub struct OrchestratorOptions {
    pub provider_manager: Rc<dyn EngineProviderManager>,
    pub tools: Vec<Rc<dyn ITool>>,
    pub channel: Rc<dyn OrchestratorChannel>,
    pub project_path: String,
    /// The real project root when `project_path` is a leased copy of it.
    pub source_project_path: Option<String>,
    pub read_only: bool,
    pub require_confirmation: bool,
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub metrics: Option<Rc<MetricsCollector>>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub rate_limiter: Option<Rc<RateLimiter>>,
    pub default_language: Option<String>,
    pub stream_initial_timeout_ms: Option<f64>,
    pub stream_stall_timeout_ms: Option<f64>,
    pub streaming_enabled: Option<bool>,
    pub strada_deps: Option<StradaDepsStatus>,
    pub strada_config: Option<StradaDependencyConfig>,
    pub instinct_retriever: Option<Rc<InstinctRetriever>>,
    pub trajectory_replay_retriever: Option<Rc<TrajectoryReplayRetriever>>,
    pub event_emitter: Option<Rc<dyn Emit<LearningEvent>>>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
    pub learning_pipeline: Option<Rc<LearningPipeline>>,
    pub error_learning_hooks: Option<Rc<dyn ErrorLessons>>,
    pub intervention_engine: Option<Rc<InterventionEngine>>,
    pub goal_decomposer: Option<Rc<GoalDecomposer>>,
    pub interrupted_goal_trees: Vec<GoalTree>,
    pub get_identity_state: Option<Rc<dyn Fn() -> IdentityState>>,
    pub crash_recovery_context: Option<CrashRecoveryContext>,
    pub re_retrieval_config: Option<ReRetrievalConfig>,
    pub embedding_provider: Option<Rc<dyn IEmbeddingProvider>>,
    pub soul_loader: Option<Rc<SoulLoader>>,
    pub dm_policy: Option<Rc<DMPolicy>>,
    pub session_summarizer: Option<Rc<SessionSummarizer>>,
    pub user_profile_store: Option<Rc<UserProfileStore>>,
    /// Shared so a sub-agent inherits what the user named.
    pub authorized_paths_store: Option<Rc<RefCell<AuthorizedStore>>>,
    pub autonomous_default_enabled: Option<bool>,
    pub autonomous_default_hours: Option<f64>,
    pub interaction_config: Option<InteractionConfig>,
    pub task_config: Option<TaskConfig>,
    pub task_execution_store: Option<Rc<TaskExecutionStore>>,
    pub runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    /// The registry's own metadata map: kept, so availability is read as it is now.
    pub live_tool_metadata: Option<Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>>,
    /// Metadata handed over as a plain record: copied once.
    pub tool_metadata_record: Vec<(String, WorkerToolMetadata)>,
    pub provider_router: Option<Rc<ProviderRouter>>,
    pub model_intelligence: Option<Rc<dyn ModelIntelligenceLookup>>,
    pub consensus_manager: Option<Rc<ConsensusManager>>,
    pub confidence_estimator: Option<Rc<ConfidenceEstimator>>,
    pub on_usage: Option<UsageHandler>,
    pub memory_db_path: Option<String>,
    pub supervisor_brain: Option<Rc<dyn NodeSupervisor>>,
    pub supervisor_complexity_threshold: Option<ComplexityThreshold>,
    pub conformance_enabled: Option<bool>,
    pub conformance_framework_paths_only: Option<bool>,
    pub loop_fingerprint_threshold: Option<f64>,
    pub loop_fingerprint_window: Option<f64>,
    pub loop_density_threshold: Option<f64>,
    pub loop_density_window: Option<f64>,
    pub loop_max_recovery_episodes: Option<f64>,
    pub loop_stale_analysis_threshold: Option<f64>,
    pub loop_hard_cap_replan: Option<f64>,
    pub loop_hard_cap_block: Option<f64>,
    pub progress_assessment_enabled: Option<bool>,
    pub on_skill_created: Option<SkillLoader>,
    pub get_skill_entries: Option<Rc<dyn Fn() -> Vec<SkillEntry>>>,
    pub max_iterations: Option<f64>,
    pub vault_registry: Option<VaultRegistry>,
    /// `process.env`; empty when unset.
    pub env: Option<Rc<sb_log::runtime_paths::Env>>,
    pub chat_work: Option<sb_turn::agents::orchestrator_write_gate::ChatWork>,
    pub can_request_confirmation: Option<sb_turn::agents::orchestrator_write_gate::CanAskChat>,
    pub vault_write_hook_budget_ms: Option<f64>,
    pub agent_core_clock: Option<Rc<dyn Clock>>,
    pub capability_registry: Option<Rc<CapabilityRegistry>>,
    pub capability_adapters: Option<LinkedHashMap<String, Rc<dyn CapabilityAdapter>>>,
    /// `ProviderHealthRegistry.getInstance()`.
    pub provider_health: ProviderHealthRegistry,
    #[cfg(any(test, feature = "test-hooks"))]
    pub test_hooks: super::ag2::TestHooks,
}

impl OrchestratorOptions {
    /// The arguments the original requires; everything else absent.
    pub fn new(
        provider_manager: Rc<dyn EngineProviderManager>,
        tools: Vec<Rc<dyn ITool>>,
        channel: Rc<dyn OrchestratorChannel>,
        project_path: impl Into<String>,
        provider_health: ProviderHealthRegistry,
    ) -> Self {
        Self {
            provider_manager,
            tools,
            channel,
            project_path: project_path.into(),
            source_project_path: None,
            read_only: false,
            require_confirmation: false,
            memory_manager: None,
            metrics: None,
            rag_pipeline: None,
            rate_limiter: None,
            default_language: None,
            stream_initial_timeout_ms: None,
            stream_stall_timeout_ms: None,
            streaming_enabled: None,
            strada_deps: None,
            strada_config: None,
            instinct_retriever: None,
            trajectory_replay_retriever: None,
            event_emitter: None,
            metrics_recorder: None,
            learning_pipeline: None,
            error_learning_hooks: None,
            intervention_engine: None,
            goal_decomposer: None,
            interrupted_goal_trees: Vec::new(),
            get_identity_state: None,
            crash_recovery_context: None,
            re_retrieval_config: None,
            embedding_provider: None,
            soul_loader: None,
            dm_policy: None,
            session_summarizer: None,
            user_profile_store: None,
            authorized_paths_store: None,
            autonomous_default_enabled: None,
            autonomous_default_hours: None,
            interaction_config: None,
            task_config: None,
            task_execution_store: None,
            runtime_artifact_manager: None,
            live_tool_metadata: None,
            tool_metadata_record: Vec::new(),
            provider_router: None,
            model_intelligence: None,
            consensus_manager: None,
            confidence_estimator: None,
            on_usage: None,
            memory_db_path: None,
            supervisor_brain: None,
            supervisor_complexity_threshold: None,
            conformance_enabled: None,
            conformance_framework_paths_only: None,
            loop_fingerprint_threshold: None,
            loop_fingerprint_window: None,
            loop_density_threshold: None,
            loop_density_window: None,
            loop_max_recovery_episodes: None,
            loop_stale_analysis_threshold: None,
            loop_hard_cap_replan: None,
            loop_hard_cap_block: None,
            progress_assessment_enabled: None,
            on_skill_created: None,
            get_skill_entries: None,
            max_iterations: None,
            vault_registry: None,
            env: None,
            chat_work: None,
            can_request_confirmation: None,
            vault_write_hook_budget_ms: None,
            agent_core_clock: None,
            capability_registry: None,
            capability_adapters: None,
            provider_health,
            #[cfg(any(test, feature = "test-hooks"))]
            test_hooks: super::ag2::TestHooks::default(),
        }
    }
}

impl Orchestrator {
    pub fn new(opts: OrchestratorOptions) -> Result<Rc<Self>, AgentError> {
        let source_project_path = opts
            .source_project_path
            .unwrap_or_else(|| opts.project_path.clone());
        let mut pending_resume_trees: LinkedHashMap<String, Vec<GoalTree>> = LinkedHashMap::new();
        for tree in opts.interrupted_goal_trees {
            pending_resume_trees
                .entry(tree.session_id.clone())
                .or_insert_with(Vec::new)
                .push(tree);
        }
        let dm_policy = opts.dm_policy.unwrap_or_else(|| Rc::new(DMPolicy::new()));
        let interaction_policy = Rc::new(SharedInteractionPolicy::default());
        let active_goal_trees: Rc<RefCell<LinkedHashMap<String, GoalTree>>> = Rc::default();
        let pending_resume_trees = Rc::new(RefCell::new(pending_resume_trees));
        let mut tool_metadata = LinkedHashMap::new();
        if let Some(live) = &opts.live_tool_metadata {
            for (name, metadata) in live.borrow().iter() {
                tool_metadata.replace(name.clone(), metadata.clone());
            }
        }
        for (name, metadata) in opts.tool_metadata_record {
            tool_metadata.replace(name, metadata);
        }
        let deps_setup_complete = opts
            .strada_deps
            .as_ref()
            .is_none_or(|deps| deps.core_installed);

        let sessions_base = opts
            .memory_db_path
            .clone()
            .unwrap_or_else(|| sb_js::path::join(&[opts.project_path.as_str(), ".strada-memory"]));
        let session_manager = SessionManager::new(SessionManagerDeps {
            channel: opts.channel.clone(),
            interaction_policy: interaction_policy.clone(),
            active_goal_trees: active_goal_trees.clone(),
            pending_resume_trees: pending_resume_trees.clone(),
            memory_manager: opts.memory_manager.clone(),
            session_summarizer: opts.session_summarizer.clone().map(|s| {
                s as Rc<dyn sb_session::agents::orchestrator_session_manager::SessionSummarizer>
            }),
            re_retrieval_config: opts.re_retrieval_config.clone(),
            embedding_provider: opts.embedding_provider.clone(),
            rag_pipeline: opts.rag_pipeline.clone(),
            instinct_retriever: opts
                .instinct_retriever
                .clone()
                .map(|r| r as Rc<dyn sb_session::agents::memory_refresher::InsightSource>),
            event_emitter: opts.event_emitter.clone(),
            task_execution_store: opts.task_execution_store.clone().map(|s| {
                s as Rc<dyn sb_session::agents::orchestrator_session_manager::TaskExecutionStore>
            }),
            sessions_dir: Some(sb_js::path::join(&[sessions_base.as_str(), "sessions"])),
        })?;

        let this = Self {
            vault_registry: opts.vault_registry,
            env: opts.env.unwrap_or_default(),
            chat_work: opts.chat_work,
            can_request_confirmation: opts.can_request_confirmation,
            vault_write_hook: RefCell::new(None),
            vault_write_hook_budget_ms: opts.vault_write_hook_budget_ms.unwrap_or(200.0),
            provider_manager: opts.provider_manager,
            tools: RefCell::default(),
            tool_schema_budget_logged: Cell::new(false),
            context_window_warned: RefCell::new(HashSet::new()),
            tool_share_warned: RefCell::new(HashSet::new()),
            tool_definitions: RefCell::default(),
            tool_metadata_by_name: RefCell::new(tool_metadata),
            live_tool_metadata: opts.live_tool_metadata,
            channel: opts.channel,
            project_path: opts.project_path,
            source_project_path,
            read_only: opts.read_only,
            require_confirmation: opts.require_confirmation,
            memory_manager: opts.memory_manager,
            metrics: opts.metrics,
            rag_pipeline: opts.rag_pipeline,
            rate_limiter: opts.rate_limiter,
            default_language: opts.default_language.unwrap_or_else(|| "en".to_owned()),
            stream_initial_timeout_ms: opts
                .stream_initial_timeout_ms
                .unwrap_or(DEFAULT_LLM_STREAM_INITIAL_TIMEOUT_MS),
            stream_stall_timeout_ms: opts
                .stream_stall_timeout_ms
                .unwrap_or(DEFAULT_LLM_STREAM_STALL_TIMEOUT_MS),
            streaming_enabled: opts.streaming_enabled.unwrap_or(true),
            agent_core_clock: opts
                .agent_core_clock
                .unwrap_or_else(|| Rc::new(SystemClock::new())),
            capability_registry: opts.capability_registry,
            capability_adapters: opts.capability_adapters,
            session_manager,
            authorized_paths_by_chat: opts.authorized_paths_store.unwrap_or_default(),
            dotnet_project_presence: RefCell::new(None),
            base_system_prompt: RefCell::new(JsString::new()),
            vault_hint_state: RefCell::new(None),
            get_identity_state: opts.get_identity_state,
            crash_recovery_context: opts.crash_recovery_context,
            strada_deps: RefCell::new(None),
            strada_config: opts.strada_config,
            deps_setup_complete: Cell::new(false),
            pending_deps_prompt: RefCell::default(),
            pending_modules_prompt: RefCell::default(),
            interaction_policy,
            instinct_retriever: opts.instinct_retriever,
            trajectory_replay_retriever: opts.trajectory_replay_retriever,
            event_emitter: opts.event_emitter,
            metrics_recorder: opts.metrics_recorder,
            learning_pipeline: opts.learning_pipeline,
            error_learning_hooks: opts.error_learning_hooks,
            intervention_engine: opts.intervention_engine,
            current_session_instinct_ids: Rc::default(),
            run_warnings: RefCell::default(),
            goal_decomposer: opts.goal_decomposer,
            re_retrieval_config: opts.re_retrieval_config,
            embedding_provider: opts.embedding_provider,
            goal_storage: RefCell::new(None),
            active_goal_trees,
            pending_resume_trees,
            resume_offer_shown: RefCell::default(),
            task_manager: RefCell::new(None),
            workspace_bus: RefCell::new(None),
            workspace_code_event_queue: RefCell::new({
                let settled = Task::pending();
                settled.settle(());
                settled
            }),
            monitor_lifecycle: RefCell::new(None),
            ask_user_block_counts: RefCell::default(),
            tool_consecutive_errors: RefCell::default(),
            soul_loader: opts.soul_loader,
            dm_policy,
            command_gate: RefCell::new(None),
            directive_verdicts: RefCell::default(),
            session_summarizer: opts.session_summarizer,
            user_profile_store: opts.user_profile_store,
            autonomous_default_enabled: opts.autonomous_default_enabled.unwrap_or(false),
            autonomous_default_hours: opts.autonomous_default_hours.unwrap_or(24.0),
            interaction_config: opts
                .interaction_config
                .unwrap_or(DEFAULT_INTERACTION_CONFIG),
            task_config: opts.task_config.unwrap_or(DEFAULT_TASK_CONFIG),
            unified_budget_manager: RefCell::new(None),
            context_call_plans: RefCell::default(),
            checkpoint_store: RefCell::new(None),
            last_routing_by_chat: RefCell::default(),
            resume_in_flight: RefCell::default(),
            task_execution_store: opts.task_execution_store,
            runtime_artifact_manager: opts.runtime_artifact_manager,
            provider_router: opts.provider_router,
            model_intelligence: opts.model_intelligence,
            consensus_manager: opts.consensus_manager,
            confidence_estimator: opts.confidence_estimator,
            task_classifier: TaskClassifier,
            on_usage: opts.on_usage,
            task_context: ChatScopedStorage::<TaskExecutionContext>::new(),
            supervisor_brain: opts.supervisor_brain,
            active_supervisor_scopes: RefCell::default(),
            supervisor_complexity_threshold: opts
                .supervisor_complexity_threshold
                .unwrap_or_default(),
            conformance_enabled: opts.conformance_enabled,
            conformance_framework_paths_only: opts.conformance_framework_paths_only,
            loop_fingerprint_threshold: opts.loop_fingerprint_threshold,
            loop_fingerprint_window: opts.loop_fingerprint_window,
            loop_density_threshold: opts.loop_density_threshold,
            loop_density_window: opts.loop_density_window,
            loop_max_recovery_episodes: opts.loop_max_recovery_episodes,
            loop_stale_analysis_threshold: opts.loop_stale_analysis_threshold,
            loop_hard_cap_replan: opts.loop_hard_cap_replan,
            loop_hard_cap_block: opts.loop_hard_cap_block,
            progress_assessment_enabled: opts.progress_assessment_enabled.unwrap_or(true),
            max_iterations: opts.max_iterations,
            active_run_scopes: RefCell::default(),
            runtime_artifact_matches: Rc::default(),
            framework_prompt_generator: RefCell::new(None),
            on_liveness: RefCell::new(None),
            on_skill_created: opts.on_skill_created,
            get_skill_entries: opts.get_skill_entries,
            provider_health: opts.provider_health,
            #[cfg(any(test, feature = "test-hooks"))]
            test_hooks: opts.test_hooks,
        };

        for tool in opts.tools {
            this.register_tool(tool, None)?;
        }

        this.deps_setup_complete.set(deps_setup_complete);
        *this.strada_deps.borrow_mut() = opts.strada_deps;
        this.set_system_prompt(JsString::new());
        this.rebuild_base_system_prompt()?;

        // `new AgentEngine(..)` is [`super::EngineShell`], made when a port is.
        Ok(Rc::new(this))
    }

    pub fn set_liveness_callback(&self, callback: Rc<dyn Fn()>) {
        *self.on_liveness.borrow_mut() = Some(callback);
    }

    pub fn set_task_manager(&self, tm: Rc<dyn TaskControl>) {
        *self.task_manager.borrow_mut() = Some(tm);
    }

    pub fn set_workspace_bus(&self, bus: WorkspaceBus) {
        *self.workspace_bus.borrow_mut() = Some(bus);
    }

    /// Waits for the queued workspace code events (test and shutdown hook).
    pub async fn drain_workspace_code_events(&self) {
        let queue = self.workspace_code_event_queue.borrow().clone();
        queue.await;
    }

    pub fn set_monitor_lifecycle(&self, lifecycle: Rc<dyn MonitorSink>) {
        *self.monitor_lifecycle.borrow_mut() = Some(lifecycle);
    }

    pub fn set_goal_storage(&self, storage: Rc<GoalStorage>) {
        *self.goal_storage.borrow_mut() = Some(storage);
    }

    /// Writes the run's terminal status onto the goal tree active for its scope. Best-effort.
    pub fn settle_goal_tree(
        &self,
        conversation_scope: &str,
        status: &str,
    ) -> Result<(), AgentError> {
        let root_id = self
            .active_goal_trees
            .borrow()
            .get(conversation_scope)
            .map(|tree| tree.root_id.clone());
        let storage = self.goal_storage.borrow().clone();
        let (Some(root_id), Some(storage)) = (root_id, storage) else {
            return Ok(());
        };
        if let Err(err) = storage.update_tree_status(&root_id, status) {
            let mut meta = Meta::new();
            meta.insert("rootId", root_id.as_str());
            meta.insert("status", status);
            meta.insert("error", err.to_string());
            sb_log::get_logger()?.warn("Could not settle the goal tree", Some(meta))?;
        }
        Ok(())
    }

    /// Wires the live budget manager, replacing the listener of an earlier one.
    pub fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        if let Some(previous) = self.unified_budget_manager.borrow_mut().take() {
            previous.unsubscribe();
        }
        let listener: BudgetConfigListener = Rc::new(|config| {
            let mut meta = Meta::new();
            match config.interactive_token_budget {
                Some(budget) => meta.insert("interactiveTokenBudget", budget),
                None => meta.insert("interactiveTokenBudget", sb_js::json::Value::Null),
            };
            sb_log::get_logger()
                .map_err(|e| AppError::new(AgentError::from(e).message()))?
                .info(
                    "Budget config updated — orchestrator will read fresh interactive token budget",
                    Some(meta),
                )
                .map_err(|e| AppError::new(e.to_string()))
        });
        drop(manager.on_config_updated(listener.clone()));
        *self.unified_budget_manager.borrow_mut() = Some(BudgetWiring { manager, listener });
    }

    /// Releases the budget-config listener, for `dispose`.
    pub(crate) fn detach_budget_listener(&self) {
        if let Some(previous) = self.unified_budget_manager.borrow().as_ref() {
            previous.unsubscribe();
        }
    }

    pub fn set_task_checkpoint_store(&self, store: Rc<TaskCheckpointStore>) {
        *self.checkpoint_store.borrow_mut() = Some(store);
    }

    /// The owner rule `/autonomous on` and `/persona switch` answer to.
    pub fn set_command_gate(&self, gate: Option<Rc<dyn CommandGate>>) {
        *self.command_gate.borrow_mut() = gate;
        self.directive_verdicts.borrow_mut().clear();
    }

    /// Records the last channel, user and conversation of a chat, bounded.
    pub fn remember_routing(&self, chat_id: &str, msg: &IncomingMessage) {
        let mut routing = self.last_routing_by_chat.borrow_mut();
        routing.replace(
            chat_id.to_owned(),
            Routing {
                channel_type: msg.channel_type.clone(),
                user_id: msg.user_id.clone(),
                conversation_id: msg.conversation_id.clone(),
            },
        );
        // Insertion order: the oldest entry goes first.
        if routing.len() > MAX_LAST_ROUTING_ENTRIES {
            routing.pop_front();
        }
    }

    /// The system prompt; the rebuild only fails where there is no logger, and the built one
    /// stands then.
    pub(crate) fn current_system_prompt(&self) -> JsString {
        self.system_prompt()
            .unwrap_or_else(|_| self.base_system_prompt.borrow().clone())
    }

    pub fn get_context_builder_deps(self: &Rc<Self>) -> Result<ContextBuilderDeps, AgentError> {
        Ok(self.context_builder_deps_with(self.system_prompt()?))
    }

    pub(crate) fn context_builder_deps_with(
        self: &Rc<Self>,
        system_prompt: JsString,
    ) -> ContextBuilderDeps {
        let metadata = self
            .tool_metadata_by_name
            .borrow()
            .iter()
            .map(|(name, m)| {
                (
                    name.clone(),
                    ToolContextMetadata {
                        read_only: m.read_only,
                        control_plane_only: m.control_plane_only,
                        requires_bridge: m.requires_bridge,
                        available: m.available,
                    },
                )
            })
            .collect();
        let classify = self.clone();
        let context = self.clone();
        let tools = self.clone();
        ContextBuilderDeps {
            memory_manager: self.memory_manager.clone(),
            rag_pipeline: self.rag_pipeline.clone(),
            task_execution_store: self.task_execution_store.clone().map(|s| s as Rc<_>),
            soul_loader: self.soul_loader.clone().map(|s| s as Rc<_>),
            dm_policy: Some(self.dm_policy.clone()),
            active_goal_trees: Rc::new(RefCell::new(
                self.active_goal_trees
                    .borrow()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            )),
            project_path: self.project_path.clone(),
            default_language: self.default_language.clone(),
            system_prompt,
            task_classifier: Box::new(move |prompt| {
                Ok(classify.task_classifier.classify(&prompt.to_string_lossy()))
            }),
            tool_metadata_by_name: metadata,
            tool_definitions: self
                .tool_definitions
                .borrow()
                .iter()
                .map(|d| d.name.clone())
                .collect(),
            runtime_artifact_manager: self.runtime_artifact_manager.clone().map(|m| m as Rc<_>),
            trajectory_replay_retriever: self
                .trajectory_replay_retriever
                .clone()
                .map(|r| r as Rc<_>),
            get_task_execution_context: Some(Box::new(move || {
                context
                    .get_task_execution_context()
                    .map(|c| BuilderContext {
                        chat_id: c.chat_id.clone(),
                        task_run_id: c.task_run_id.clone(),
                    })
            })),
            runtime_artifact_matches: Some(self.runtime_artifact_matches.clone()),
            build_worker_tool_definitions: Some(Box::new(move |_task| {
                tools
                    .build_worker_tool_definitions()
                    .map(|d| d.into_iter().map(|d| d.name).collect())
                    .unwrap_or_default()
            })),
            skill_entries: self.get_skill_entries.as_ref().map(|get| get()),
        }
    }

    /// The active sessions (`/api/sessions`): last activity and message count, per chat.
    pub fn get_sessions(&self) -> Vec<(String, f64, usize)> {
        self.session_manager
            .sessions
            .borrow()
            .iter()
            .map(|(chat_id, session)| {
                let session = session.borrow();
                (
                    chat_id.clone(),
                    session.last_activity,
                    session.messages.len(),
                )
            })
            .collect()
    }
}
