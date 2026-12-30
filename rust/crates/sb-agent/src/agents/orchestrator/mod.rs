//! `agents/orchestrator.ts`: the shell over sb-turn and sb-engine. This unit ports its first
//! half; what the second half owns is in [`ag2`].

// Until W8-AG2 lands, much of this half has its only callers there.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_codeintel::agents::dotnet_project_presence::DotnetProjectPresence;
use sb_config::config::config_types::types::memory::ReRetrievalConfig;
use sb_config::config::config_types::types::strada::StradaDependencyConfig;
use sb_config::config::config_types::types::tasks::{InteractionConfig, TaskConfig};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::providers::provider_core_interface::ToolDefinition;
use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::IChannelSender;
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::dashboard::workspace_bus::WorkspaceBus;
use sb_contracts::goals::types::GoalTree;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::{IEmbeddingProvider, IRAGPipeline};
use sb_contracts::skills::types::SkillEntry;
use sb_contracts::tasks::types::GoalContext;
use sb_contracts::traits::{CommandGate, ErrorLessons, MonitorSink, NodeSupervisor, TaskControl};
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
use sb_learning::learning::feedback::response_attribution::RunWarning;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_memory::memory::unified::session_summarizer::SessionSummarizer;
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_memory::memory::unified::user_profile_store::UserProfileStore;
use sb_prompt::agents::orchestrator_context_builder::ArtifactLedger;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::chat_scope::ChatScopedStorage;
use sb_records::checkpoint_store::TaskCheckpointStore;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::identity::crash_recovery::CrashRecoveryContext;
use sb_records::identity::identity_state::IdentityState;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
/// The type of `OrchestratorOptions::vault_registry`, for a crate that only passes it on.
pub use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::agent_core::control::clock::Clock;
use sb_rt::{Emit, Task};
use sb_security::security::dm_policy::DMPolicy;
use sb_security::security::rate_limiter::RateLimiter;
use sb_security::security::user_authorized_paths::AuthorizedStore;
use sb_session::agents::orchestrator_session_manager::{Session, SessionManager};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions, UsageHandler,
};
use sb_verify::agents::autonomy::interaction_policy::InteractionPolicyStateMachine;

pub mod ag2;
mod base_prompt;
mod compaction;
mod dependency_setup;
mod engine_bridge;
mod engine_shell;
mod feedback;
mod interactive_driver;
mod multimodal;
mod path_grants;
mod recovery;
mod run_scope;
mod shell;
mod shell_turn;
mod supervisor_admission;
mod synthesis;
#[cfg(any(test, feature = "test-hooks"))]
mod test_access;
mod tool_breaker;
mod tool_execution;
mod tool_view;
mod turn_call;

pub use base_prompt::FrameworkKnowledge;
pub use dependency_setup::AskUserClarification;
pub use dependency_setup::is_install_consent;
pub use engine_shell::EngineShell;
pub use multimodal::{DEFAULT_IMAGE_PROMPT, build_user_content};
pub use recovery::{CheckpointParams, Resubmission};
pub use run_scope::TaskExecutionContext;
pub use shell::{ComplexityThreshold, OrchestratorOptions, Routing, SkillLoadVerdict, SkillLoader};
pub use supervisor_admission::{
    ActivationHandler, SupervisorAdmissionDecision, SupervisorAdmissionRequest,
};
pub use tool_breaker::{BreakerVerdict, Measured, ScopeLabel};
pub use tool_view::{Offer, WorkerToolMetadata};

/// The channel as the class is given it: it sends, and says what else it can do.
pub trait OrchestratorChannel: IChannelSender + Channel {}

impl<T: IChannelSender + Channel + ?Sized> OrchestratorChannel for T {}

/// The personas a prompt can name in ordinary words, beside the profiles the soul has.
pub(crate) const NATURAL_LANGUAGE_BUILTIN_PERSONAS: [&str; 4] =
    ["default", "formal", "casual", "minimal"];

/// What one call's gate chain reads from its batch.
pub(crate) struct ToolCallGateContext {
    pub chat_id: String,
    pub mode: ToolExecutionMode,
    pub options: ToolExecutionOptions,
    pub tool_context: ToolContext,
    pub goal_context: Option<GoalContext>,
}

/// The mode as the original writes it.
pub(crate) fn mode_name(mode: ToolExecutionMode) -> &'static str {
    match mode {
        ToolExecutionMode::Interactive => "interactive",
        ToolExecutionMode::Background => "background",
        ToolExecutionMode::Delegated => "delegated",
    }
}

/// The verdict of the review of a write a tool manages itself.
#[derive(Clone, Debug)]
pub(crate) struct SelfManagedWriteReview {
    pub approved: bool,
    pub reason: Option<String>,
}

/// Self-improvement tools pass the phase write gate: they have guards of their own.
pub const SELF_IMPROVEMENT_TOOLS: [&str; 1] = ["create_skill"];
pub const TYPING_INTERVAL_MS: f64 = 4000.0;
/// How much of a tool result reaches the debug log.
pub const TOOL_RESULT_LOG_PREVIEW: usize = 300;
/// A failed result gets more room than a successful one.
pub const TOOL_FAILURE_LOG_PREVIEW: usize = 1200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SupervisorAdmissionReason {
    Eligible,
    MultimodalPassthrough,
    Busy,
    LowComplexity,
    NotDecomposable,
    SupervisorOff,
    Unavailable,
    SupervisorError,
}

impl SupervisorAdmissionReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::MultimodalPassthrough => "multimodal_passthrough",
            Self::Busy => "busy",
            Self::LowComplexity => "low_complexity",
            Self::NotDecomposable => "not_decomposable",
            Self::SupervisorOff => "supervisor_off",
            Self::Unavailable => "unavailable",
            Self::SupervisorError => "supervisor_error",
        }
    }
}

/// `interactionPolicy`, shared with the session manager.
#[derive(Default)]
pub struct SharedInteractionPolicy(pub RefCell<InteractionPolicyStateMachine>);

/// The fields of the class; the second half fills and reads some of them.
pub struct Orchestrator {
    /// The environment values, `.env` laid over the process environment.
    pub(crate) env: Rc<sb_log::runtime_paths::Env>,
    /// The records of chat work a judged write is kept in; the run's own store when unset.
    pub(crate) chat_work: Option<sb_turn::agents::orchestrator_write_gate::ChatWork>,
    /// `channel.canRequestConfirmation?`.
    pub(crate) can_request_confirmation:
        Option<sb_turn::agents::orchestrator_write_gate::CanAskChat>,
    pub(crate) vault_write_hook: RefCell<Option<Rc<sb_retrieval::vault::write_hook::WriteHook>>>,
    pub(crate) vault_registry: Option<VaultRegistry>,
    pub(crate) vault_write_hook_budget_ms: f64,
    pub(crate) provider_manager: Rc<dyn EngineProviderManager>,
    /// The tools of the run, by name, in insertion order.
    pub(crate) tools: RefCell<LinkedHashMap<String, Rc<dyn ITool>>>,
    pub(crate) tool_schema_budget_logged: Cell<bool>,
    pub(crate) context_window_warned: RefCell<HashSet<String>>,
    pub(crate) tool_share_warned: RefCell<HashSet<String>>,
    pub(crate) tool_definitions: RefCell<Vec<ToolDefinition>>,
    pub(crate) tool_metadata_by_name: RefCell<LinkedHashMap<String, WorkerToolMetadata>>,
    /// The registry's own metadata map, for availability that changes during a run.
    pub(crate) live_tool_metadata: Option<Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>>,
    pub(crate) channel: Rc<dyn OrchestratorChannel>,
    pub(crate) project_path: String,
    /// The project's real root; differs from `project_path` when rooted in a lease.
    pub(crate) source_project_path: String,
    pub(crate) read_only: bool,
    pub(crate) require_confirmation: bool,
    pub(crate) memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub(crate) metrics: Option<Rc<MetricsCollector>>,
    pub(crate) rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub(crate) rate_limiter: Option<Rc<RateLimiter>>,
    pub(crate) default_language: String,
    pub(crate) stream_initial_timeout_ms: f64,
    pub(crate) stream_stall_timeout_ms: f64,
    pub(crate) streaming_enabled: bool,
    pub(crate) agent_core_clock: Rc<dyn Clock>,
    pub(crate) capability_registry: Option<Rc<CapabilityRegistry>>,
    pub(crate) capability_adapters: Option<LinkedHashMap<String, Rc<dyn CapabilityAdapter>>>,
    pub(crate) session_manager: Rc<SessionManager>,
    /// Paths the user named, per chat; shared with sub-agents' orchestrators.
    pub(crate) authorized_paths_by_chat: Rc<RefCell<AuthorizedStore>>,
    pub(crate) dotnet_project_presence: RefCell<Option<DotnetProjectPresence>>,
    pub(crate) base_system_prompt: RefCell<JsString>,
    /// The project vault state the vault hint in the base prompt was built from.
    pub(crate) vault_hint_state: RefCell<Option<String>>,
    pub(crate) get_identity_state: Option<Rc<dyn Fn() -> IdentityState>>,
    pub(crate) crash_recovery_context: Option<CrashRecoveryContext>,
    pub(crate) strada_deps: RefCell<Option<StradaDepsStatus>>,
    pub(crate) strada_config: Option<StradaDependencyConfig>,
    pub(crate) deps_setup_complete: Cell<bool>,
    /// Install prompts awaiting an answer, keyed by chat and person.
    pub(crate) pending_deps_prompt: RefCell<HashSet<String>>,
    pub(crate) pending_modules_prompt: RefCell<HashSet<String>>,
    pub(crate) interaction_policy: Rc<SharedInteractionPolicy>,
    pub(crate) instinct_retriever: Option<Rc<InstinctRetriever>>,
    pub(crate) trajectory_replay_retriever: Option<Rc<TrajectoryReplayRetriever>>,
    pub(crate) event_emitter: Option<Rc<dyn Emit<LearningEvent>>>,
    pub(crate) metrics_recorder: Option<Rc<MetricsRecorder>>,
    pub(crate) learning_pipeline: Option<Rc<LearningPipeline>>,
    pub(crate) error_learning_hooks: Option<Rc<dyn ErrorLessons>>,
    pub(crate) intervention_engine: Option<Rc<InterventionEngine>>,
    pub(crate) current_session_instinct_ids: Rc<RefCell<LinkedHashMap<String, Vec<String>>>>,
    /// The warn-tier rules that fired in each run.
    pub(crate) run_warnings: RefCell<LinkedHashMap<String, Vec<RunWarning>>>,
    pub(crate) goal_decomposer: Option<Rc<GoalDecomposer>>,
    pub(crate) re_retrieval_config: Option<ReRetrievalConfig>,
    pub(crate) embedding_provider: Option<Rc<dyn IEmbeddingProvider>>,
    pub(crate) goal_storage: RefCell<Option<Rc<GoalStorage>>>,
    pub(crate) active_goal_trees: Rc<RefCell<LinkedHashMap<String, GoalTree>>>,
    pub(crate) pending_resume_trees: Rc<RefCell<LinkedHashMap<String, Vec<GoalTree>>>>,
    pub(crate) resume_offer_shown: RefCell<HashSet<String>>,
    pub(crate) task_manager: RefCell<Option<Rc<dyn TaskControl>>>,
    pub(crate) workspace_bus: RefCell<Option<WorkspaceBus>>,
    /// Keeps the workspace code events in the order the tool results were processed.
    pub(crate) workspace_code_event_queue: RefCell<Task<()>>,
    pub(crate) monitor_lifecycle: RefCell<Option<Rc<dyn MonitorSink>>>,
    /// Consecutive `ask_user` blocks, keyed by run scope.
    pub(crate) ask_user_block_counts: RefCell<LinkedHashMap<String, f64>>,
    pub(crate) tool_consecutive_errors: RefCell<tool_breaker::Breakers>,
    pub(crate) soul_loader: Option<Rc<SoulLoader>>,
    pub(crate) dm_policy: Rc<DMPolicy>,
    pub(crate) command_gate: RefCell<Option<Rc<dyn CommandGate>>>,
    /// Recent verdicts of the owner rule on directive sentences: refused, and when.
    pub(crate) directive_verdicts: RefCell<LinkedHashMap<String, (bool, f64)>>,
    pub(crate) session_summarizer: Option<Rc<SessionSummarizer>>,
    pub(crate) user_profile_store: Option<Rc<UserProfileStore>>,
    pub(crate) autonomous_default_enabled: bool,
    pub(crate) autonomous_default_hours: f64,
    pub(crate) interaction_config: InteractionConfig,
    pub(crate) task_config: TaskConfig,
    pub(crate) unified_budget_manager: RefCell<Option<shell::BudgetWiring>>,
    /// The provider, model and declared window each session's next call was planned for.
    pub(crate) context_call_plans: RefCell<Vec<(std::rc::Weak<RefCell<Session>>, ContextCallPlan)>>,
    pub(crate) checkpoint_store: RefCell<Option<Rc<TaskCheckpointStore>>>,
    /// The last channel, user and conversation seen per chat.
    pub(crate) last_routing_by_chat: RefCell<LinkedHashMap<String, shell::Routing>>,
    /// Chats whose checkpoint is being replayed.
    pub(crate) resume_in_flight: RefCell<HashSet<String>>,
    pub(crate) task_execution_store: Option<Rc<TaskExecutionStore>>,
    pub(crate) runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    pub(crate) provider_router: Option<Rc<ProviderRouter>>,
    pub(crate) model_intelligence: Option<
        Rc<dyn sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup>,
    >,
    pub(crate) consensus_manager: Option<Rc<ConsensusManager>>,
    pub(crate) confidence_estimator: Option<Rc<ConfidenceEstimator>>,
    pub(crate) task_classifier: TaskClassifier,
    pub(crate) on_usage: Option<UsageHandler>,
    pub(crate) task_context: ChatScopedStorage<TaskExecutionContext>,
    pub(crate) supervisor_brain: Option<Rc<dyn NodeSupervisor>>,
    pub(crate) active_supervisor_scopes: RefCell<HashSet<String>>,
    pub(crate) supervisor_complexity_threshold: shell::ComplexityThreshold,
    pub(crate) conformance_enabled: Option<bool>,
    pub(crate) conformance_framework_paths_only: Option<bool>,
    pub(crate) loop_fingerprint_threshold: Option<f64>,
    pub(crate) loop_fingerprint_window: Option<f64>,
    pub(crate) loop_density_threshold: Option<f64>,
    pub(crate) loop_density_window: Option<f64>,
    pub(crate) loop_max_recovery_episodes: Option<f64>,
    pub(crate) loop_stale_analysis_threshold: Option<f64>,
    pub(crate) loop_hard_cap_replan: Option<f64>,
    pub(crate) loop_hard_cap_block: Option<f64>,
    pub(crate) progress_assessment_enabled: bool,
    /// Cap on iterations for delegated sub-agents.
    pub(crate) max_iterations: Option<f64>,
    /// Open task scopes per chat and run; run state is released when the outermost one ends.
    pub(crate) active_run_scopes: RefCell<LinkedHashMap<String, u32>>,
    pub(crate) runtime_artifact_matches: Rc<RefCell<ArtifactLedger>>,
    pub(crate) framework_prompt_generator: RefCell<Option<Rc<dyn FrameworkKnowledge>>>,
    /// Fired after every tool execution so the task watchdog sees activity.
    pub(crate) on_liveness: RefCell<Option<Rc<dyn Fn()>>>,
    pub(crate) on_skill_created: Option<shell::SkillLoader>,
    pub(crate) get_skill_entries: Option<Rc<dyn Fn() -> Vec<SkillEntry>>>,
    pub(crate) provider_health:
        sb_providers::agents::providers::provider_health::ProviderHealthRegistry,
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) test_hooks: ag2::TestHooks,
}

/// The call a session's next provider turn was planned for.
#[derive(Clone, Debug, Default)]
pub struct ContextCallPlan {
    pub provider_name: String,
    pub model_id: Option<String>,
    pub declared_window: f64,
}
