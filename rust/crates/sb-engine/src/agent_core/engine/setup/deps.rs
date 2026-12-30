//! `SetupDeps`: the services and settings the prologue reads beyond the reflection slice.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::rag::traits::IEmbeddingProvider;
use sb_contracts::traits::{ErrorLessons, MonitorSink};
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_memory::memory::unified::user_profile_store::{AutonomousModeStore, UserProfileStore};
use sb_prompt::agents::context::strada_knowledge::prompt_sections::vault::ProjectVault;
use sb_prompt::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use sb_prompt::agents::orchestrator_text_utils::identity::IdentityLinkResolver;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy;
use sb_verify::agents::autonomy::control_loop_tracker::ToolMetadata;

use crate::agent_core::engine::reflection::ReflectionDeps;
use crate::agent_core::engine::render::ProfileStore;
use crate::agent_core::runner::orchestrator_port::AgentRunSetupInput;

/// The `userProfileStore` as the prologue uses it: the one the render slice reads.
pub trait SetupProfileStore: ProfileStore {
    fn touch_last_seen(&self, identity_key: &str) -> Result<(), AppError>;
    fn identity_links(&self) -> &dyn IdentityLinkResolver;
    fn autonomous_modes(&self) -> &dyn AutonomousModeStore;
}

impl SetupProfileStore for UserProfileStore {
    fn touch_last_seen(&self, identity_key: &str) -> Result<(), AppError> {
        UserProfileStore::touch_last_seen(self, identity_key)
            .map_err(|e| AppError::new(e.to_string()))
    }
    fn identity_links(&self) -> &dyn IdentityLinkResolver {
        self
    }
    fn autonomous_modes(&self) -> &dyn AutonomousModeStore {
        self
    }
}

/// The documented loop-detection settings, handed to the run's control-loop tracker.
#[derive(Clone, Copy, Debug, Default)]
pub struct LoopThresholds {
    pub fingerprint_threshold: Option<f64>,
    pub fingerprint_window: Option<f64>,
    pub density_threshold: Option<f64>,
    pub density_window: Option<f64>,
    pub max_recovery_episodes: Option<f64>,
    pub stale_analysis_threshold: Option<f64>,
    pub hard_cap_replan: Option<f64>,
    pub hard_cap_block: Option<f64>,
}

/// The vaults of `vaultRegistry.list()`.
pub type VaultList = Rc<dyn Fn() -> Vec<Rc<dyn ProjectVault>>>;

/// The session's instinct ids by run, shared with the orchestrator.
pub type SessionInstinctIds = Rc<RefCell<LinkedHashMap<String, Vec<String>>>>;

pub trait SetupDeps: ReflectionDeps {
    /// `ProviderHealthRegistry.getInstance()`.
    fn provider_health(&self) -> ProviderHealthRegistry;
    fn setup_profile_store(&self) -> Option<Rc<dyn SetupProfileStore>>;
    fn soul_loader(&self) -> Option<Rc<SoulLoader>>;
    fn vault_registry(&self) -> Option<VaultList> {
        None
    }
    fn embedding_provider(&self) -> Option<Rc<dyn IEmbeddingProvider>> {
        None
    }
    fn instinct_retriever(&self) -> Option<InstinctRetriever>;
    fn model_intelligence(&self) -> Option<Rc<dyn ModelIntelligenceLookup>> {
        None
    }
    fn autonomous_default_enabled(&self) -> bool;
    fn autonomous_default_hours(&self) -> f64;
    fn conformance_enabled(&self) -> Option<bool> {
        None
    }
    fn conformance_framework_paths_only(&self) -> Option<bool> {
        None
    }
    fn loop_thresholds(&self) -> LoopThresholds {
        LoopThresholds::default()
    }
    fn current_session_instinct_ids(&self) -> SessionInstinctIds;
    /// Read at each use: it is set after the engine is built.
    fn monitor_lifecycle(&self) -> Option<Rc<dyn MonitorSink>>;
    /// Read at each use: it is re-assigned at runtime.
    fn strada_deps(&self) -> Option<sb_config::config::strada_deps::StradaDepsStatus>;
    fn project_path(&self) -> Option<String> {
        None
    }
    fn get_context_builder_context(&self) -> Rc<ContextBuilderDeps>;
    /// Whether a tool only reads, looked up in the tools held at the time of the question.
    /// Without it the run asks the metadata of the context it was set up with.
    fn live_tool_read_only(&self) -> Option<ToolMetadata> {
        None
    }
    fn build_fresh_run_session(
        &self,
        request: &AgentRunSetupInput,
        query_text: &JsString,
        supports_vision: bool,
    ) -> Result<SessionRef, AppError>;
    fn build_fixed_supervisor_execution_strategy(
        &self,
        prompt: &JsString,
        identity_key: &str,
        provider_name: &str,
        model_id: Option<&str>,
        provider: Rc<dyn IAIProvider>,
    ) -> Result<SupervisorExecutionStrategy, AppError>;
    fn maybe_update_user_profile_from_prompt(
        &self,
        chat_id: String,
        identity_key: String,
        query_text: JsString,
        user_id: Option<String>,
        channel_type: Option<String>,
    ) -> LocalFuture<'static, Result<(), AppError>>;
    /// At the run's teardown: stage a background run's final response.
    fn settle_run_response(
        &self,
        _chat_id: &str,
        _tool_exec_mode: crate::agent_core::engine::engine_deps::ToolExecutionMode,
    ) -> Result<(), AppError> {
        Ok(())
    }
    /// "This guidance is now in the prompt", at the moment it goes in.
    fn note_guidance_shown(
        &self,
        _chat_id: &str,
        _instinct_ids: &[String],
        _task_run_id: Option<&str>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    /// The error-learning hooks, when the host has a learning pipeline.
    fn error_learning_hooks(&self) -> Option<Rc<dyn ErrorLessons>> {
        None
    }
    /// Run teardown of the learning pipeline's per-run credit ledger. `success` is the run's
    /// verdict where it is known.
    fn clear_run_instinct_credits(
        &self,
        chat_id: &str,
        success: Option<bool>,
        task_run_id: Option<&str>,
    ) -> Result<(), AppError>;
    /// `session.lastJournalSnapshot` as the session holds it.
    fn journal_snapshot_of(&self, session: &SessionRef) -> Option<Value> {
        session.borrow().last_journal_snapshot.clone()
    }
}
