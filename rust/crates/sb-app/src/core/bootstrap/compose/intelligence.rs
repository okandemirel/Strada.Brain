//! `bootstrap.ts` 1262-1560: the session stores, runtime intelligence, the supervisor and the
//! dependencies every orchestrator that runs a chat turn is given.

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::ComplexityThreshold;
use sb_contracts::AppError;
use sb_contracts::core::bootstrap_disposables::BootstrapDisposables as _;
use sb_contracts::core::event_bus::LearningEvent;
use sb_goals::goals::decompose::prompt::FallibleSection;
use sb_js::JsString;
use sb_log::logger::Logger;
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_providers::agents::providers::model_intelligence::{
    ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_rt::Emit;
use sb_rt::TimerHandle;
use sb_verify::agents::autonomy::project_inventory::describe_project_inventory;

use super::host::BootHost;
use super::providers::ProvidersPhase;
use super::tools::{ToolsPhase, resolve_agent_core, with_skills};
use crate::core::bootstrap::framework_sync::PromptGeneratorSlot;
use crate::core::bootstrap_profile_flush::{
    ClosedPersistence, FlushedProfiles, keep_profiles_flushed,
};
use crate::core::bootstrap_stages::bootstrap_stages_types::{
    RuntimeIntelligenceStageDeps, RuntimeIntelligenceStageResult, SessionRuntimeStageResult,
};
use crate::core::bootstrap_stages::stage_finalization::{
    RuntimeIntelligenceParams, initialize_runtime_intelligence_stage,
};
use crate::core::bootstrap_stages::stage_runtime::runtime_state::{
    SessionMemory, SessionRuntimeParams, initialize_session_runtime_stage,
};
use crate::core::bootstrap_stages::stage_supervisor::{
    StageDecomposer, SupervisorStageParams, SupervisorStageResult, initialize_supervisor_stage,
};
use crate::core::bootstrap_wiring::BootstrapDisposables;
use crate::core::promise::resolved;
use sb_rt::yield_now;

/// The framework prompt generator as the stages built before it ask for it.
pub type LateGenerator = Rc<RefCell<Option<PromptGeneratorSlot>>>;

/// `getFrameworkPromptGenerator()?.buildFrameworkKnowledgeSection() ?? null`.
fn framework_knowledge(late: LateGenerator) -> FallibleSection {
    Rc::new(move || {
        let slot = late.borrow().clone();
        let Some(generator) = slot.and_then(|slot| slot.borrow().clone()) else {
            return Ok(None);
        };
        generator
            .build_framework_knowledge_section()
            .map_err(|error| AppError::new(error.to_string()))
    })
}

pub struct RunDependencies {
    pub session: SessionRuntimeStageResult,
    pub intelligence: RuntimeIntelligenceStageResult,
    /// Cleared by the clean shutdown; the disposables only run when the boot fails.
    pub dynamic_profiles_flush: Option<TimerHandle>,
    pub supervisor: SupervisorStageResult,
    pub shared: SharedOrchestratorDeps,
}

/// Runs from the session stores to the shared dependencies.
pub async fn compose_run_dependencies(
    phase: &ProvidersPhase,
    tools: &ToolsPhase,
    host: &Rc<BootHost>,
    disposables: &Rc<BootstrapDisposables>,
    framework: LateGenerator,
    logger: &'static Logger,
) -> Result<RunDependencies, AppError> {
    let config = &phase.config;
    let session = initialize_session_runtime_stage(
        SessionRuntimeParams {
            config: config.clone(),
            logger,
            memory_manager: phase
                .memory
                .clone()
                .map(|memory| memory as Rc<dyn SessionMemory>),
            providers: phase.provider_init.manager.clone(),
            env: (*host.env).clone(),
            module_dir: host.module_dir.clone(),
        },
        &Default::default(),
    )
    .await?;
    // The caller hears of an async stage's end one turn after it.
    yield_now().await;
    let soul = session.soul_loader.clone();
    disposables.push(
        "soulLoader",
        Box::new(move || {
            soul.shutdown();
            resolved(Ok(()))
        }),
    );

    let intelligence = initialize_runtime_intelligence_stage(
        RuntimeIntelligenceParams {
            config: config.clone(),
            logger,
            provider_manager: phase.provider_init.manager.clone(),
            learning_storage: phase.learning.storage.clone(),
            db: host.db.clone(),
            provider_health: host.provider_health.clone(),
        },
        &RuntimeIntelligenceStageDeps {
            create_model_intelligence_service: Some(model_intelligence(host)),
            ..Default::default()
        },
    )
    .await;
    yield_now().await;
    if let Some(service) = intelligence.model_intelligence.clone() {
        disposables.push(
            "modelIntelligence",
            Box::new(move || {
                service.shutdown();
                resolved(Ok(()))
            }),
        );
    }
    let dynamic_profiles_flush = intelligence.dynamic_profiles.clone().map(|profiles| {
        keep_profiles_flushed(
            profiles as Rc<dyn FlushedProfiles>,
            intelligence
                .dynamic_profile_persistence
                .clone()
                .map(|persistence| persistence as Rc<dyn ClosedPersistence>),
            &**disposables,
        )
    });

    let project = config.unity_project_path.clone();
    let notices = phase.startup_notices.clone();
    let supervisor = initialize_supervisor_stage(
        SupervisorStageParams {
            config: config.clone(),
            logger,
            provider_manager: phase.provider_init.manager.clone(),
            goal_decomposer: tools
                .goals
                .goal_decomposer
                .clone()
                .map(|decomposer| decomposer as Rc<dyn StageDecomposer>),
            goal_storage: tools.goals.goal_storage.clone().map(|storage| storage as _),
            get_framework_knowledge: Some(framework_knowledge(framework)),
            // Measured when the plan is written, not at boot.
            get_project_inventory: Some(Rc::new(move || {
                describe_project_inventory(&project, None)
                    .ok()
                    .flatten()
                    .map(JsString::from)
            })),
            on_degraded: Some(Rc::new(move |notice: &str| {
                notices.borrow_mut().push(notice.to_owned());
            })),
            health: host.provider_health.clone(),
        },
        &Default::default(),
    );

    let agent_core = resolve_agent_core(&host.env, &phase.tool_registry, logger)?;

    let learning = &phase.learning;
    let deps = SharedOrchestratorDeps {
        event_emitter: learning
            .event_bus
            .clone()
            .map(|bus| Rc::new(bus) as Rc<dyn Emit<LearningEvent>>),
        instinct_retriever: phase.runtime_state.instinct_retriever.clone(),
        metrics: Some(phase.metrics.clone()),
        rate_limiter: phase.rate_limiter.clone(),
        metrics_recorder: phase.runtime_state.metrics_recorder.clone(),
        trajectory_replay_retriever: phase.runtime_state.trajectory_replay_retriever.clone(),
        learning_pipeline: learning.pipeline.clone(),
        error_learning_hooks: learning
            .error_learning_hooks
            .clone()
            .map(|hooks| hooks as _),
        intervention_engine: learning.intervention_engine.clone(),
        model_intelligence: intelligence
            .model_intelligence
            .clone()
            .map(|service| service as _),
        consensus_manager: intelligence.consensus_manager.clone(),
        confidence_estimator: intelligence.confidence_estimator.clone(),
        runtime_artifact_manager: phase.runtime_state.runtime_artifact_manager.clone(),
        autonomous_default_enabled: Some(config.autonomous_default_enabled),
        autonomous_default_hours: Some(config.autonomous_default_hours),
        interaction_config: Some(config.interaction.clone()),
        task_config: Some(config.tasks.clone()),
        supervisor_complexity_threshold: Some(
            match config.supervisor.complexity_threshold.as_str() {
                "moderate" => ComplexityThreshold::Moderate,
                _ => ComplexityThreshold::Complex,
            },
        ),
        conformance_enabled: Some(config.conformance_enabled),
        conformance_framework_paths_only: Some(config.conformance_framework_paths_only),
        loop_fingerprint_threshold: Some(config.loop_fingerprint_threshold),
        loop_fingerprint_window: Some(config.loop_fingerprint_window),
        loop_density_threshold: Some(config.loop_density_threshold),
        loop_density_window: Some(config.loop_density_window),
        loop_max_recovery_episodes: Some(config.loop_max_recovery_episodes),
        loop_stale_analysis_threshold: Some(config.loop_stale_analysis_threshold),
        loop_hard_cap_replan: Some(config.loop_hard_cap_replan),
        loop_hard_cap_block: Some(config.loop_hard_cap_block),
        progress_assessment_enabled: Some(config.progress_assessment_enabled),
        on_skill_created: None,
        get_skill_entries: None,
        capability_registry: agent_core.capability_registry.clone(),
        capability_adapters: agent_core.capability_adapters,
    };
    let shared = with_skills(deps, &tools.skill_manager);

    Ok(RunDependencies {
        session,
        intelligence,
        dynamic_profiles_flush,
        supervisor,
        shared,
    })
}

type MakeService = Box<dyn Fn(f64, &str) -> Rc<ModelIntelligenceService>>;

/// The service over the host's `fetch`.
fn model_intelligence(host: &Rc<BootHost>) -> MakeService {
    let http = host.http.clone();
    let db = host.db.clone();
    Box::new(move |refresh_hours, provider_sources_path| {
        ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
            refresh_hours: Some(refresh_hours),
            provider_sources_path: Some(provider_sources_path.to_owned()),
            http: Some(http.clone()),
            db: Some(db.clone()),
        })
    })
}

#[cfg(test)]
#[path = "intelligence_knowledge_tests.rs"]
mod tests;
