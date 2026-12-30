//! `SharedOrchestratorDeps` of `agents/multi/agent-manager.ts`: the run dependencies the root
//! orchestrator was built with, for every other orchestrator that runs a chat turn. Here so that
//! the delegation manager and the agent manager both reach it.

use std::rc::Rc;

use sb_agent::agents::orchestrator::{ComplexityThreshold, OrchestratorOptions, SkillLoader};
use sb_config::config::config_types::types::tasks::{InteractionConfig, TaskConfig};
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::skills::types::SkillEntry;
use sb_contracts::traits::ErrorLessons;
use sb_kernel::agent_core::control::capability_guard::CapabilityAdapter;
use sb_kernel::agent_core::control::capability_registry::CapabilityRegistry;
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::ConsensusManager;
use sb_learning::agents::instinct_retriever::InstinctRetriever;
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::runtime_artifact_manager::RuntimeArtifactManager;
use sb_providers::agents::providers::provider_knowledge::ModelIntelligenceLookup;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_rt::Emit;
use sb_security::security::rate_limiter::RateLimiter;

/// Each field is the `OrchestratorOptions` field of the same name.
#[derive(Clone, Default)]
pub struct SharedOrchestratorDeps {
    pub event_emitter: Option<Rc<dyn Emit<LearningEvent>>>,
    pub metrics: Option<Rc<MetricsCollector>>,
    pub rate_limiter: Option<Rc<RateLimiter>>,
    pub metrics_recorder: Option<Rc<MetricsRecorder>>,
    pub instinct_retriever: Option<Rc<InstinctRetriever>>,
    pub trajectory_replay_retriever: Option<Rc<TrajectoryReplayRetriever>>,
    pub learning_pipeline: Option<Rc<LearningPipeline>>,
    pub error_learning_hooks: Option<Rc<dyn ErrorLessons>>,
    pub intervention_engine: Option<Rc<InterventionEngine>>,
    pub model_intelligence: Option<Rc<dyn ModelIntelligenceLookup>>,
    pub consensus_manager: Option<Rc<ConsensusManager>>,
    pub confidence_estimator: Option<Rc<ConfidenceEstimator>>,
    pub runtime_artifact_manager: Option<Rc<RuntimeArtifactManager>>,
    pub autonomous_default_enabled: Option<bool>,
    pub autonomous_default_hours: Option<f64>,
    pub interaction_config: Option<InteractionConfig>,
    pub task_config: Option<TaskConfig>,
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
    pub capability_registry: Option<Rc<CapabilityRegistry>>,
    pub capability_adapters: Option<hashlink::LinkedHashMap<String, Rc<dyn CapabilityAdapter>>>,
}

impl SharedOrchestratorDeps {
    /// `{ ...sharedOrchestratorDeps, ... }`: the caller sets its own options after this.
    pub fn apply(&self, options: &mut OrchestratorOptions) {
        macro_rules! copy {
            ($($field:ident),+ $(,)?) => {
                $(options.$field = self.$field.clone();)+
            };
        }
        copy!(
            event_emitter,
            metrics,
            rate_limiter,
            metrics_recorder,
            instinct_retriever,
            trajectory_replay_retriever,
            learning_pipeline,
            error_learning_hooks,
            intervention_engine,
            model_intelligence,
            consensus_manager,
            confidence_estimator,
            runtime_artifact_manager,
            autonomous_default_enabled,
            autonomous_default_hours,
            interaction_config,
            task_config,
            supervisor_complexity_threshold,
            conformance_enabled,
            conformance_framework_paths_only,
            loop_fingerprint_threshold,
            loop_fingerprint_window,
            loop_density_threshold,
            loop_density_window,
            loop_max_recovery_episodes,
            loop_stale_analysis_threshold,
            loop_hard_cap_replan,
            loop_hard_cap_block,
            progress_assessment_enabled,
            on_skill_created,
            get_skill_entries,
            capability_registry,
            capability_adapters,
        );
    }
}
