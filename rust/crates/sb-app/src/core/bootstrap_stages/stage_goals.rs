//! Boot stages: goals and the crash context, the tool registry, tool chain synthesis.

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::memory::manager::IMemoryManager;
use sb_contracts::rag::traits::IRAGPipeline;
use sb_goals::goals::decompose::decomposer::{DecomposerSettings, GoalDecomposer};
use sb_goals::goals::goal_resume::detect_interrupted_trees;
use sb_goals::goals::goal_storage::GoalStorage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_learning::learning::chains::chain_detector::ChainDetector;
use sb_learning::learning::chains::chain_manager::{ChainManager, ChainManagerDeps, ChainToolHost};
use sb_learning::learning::chains::chain_synthesizer::ChainSynthesizer;
use sb_learning::learning::chains::chain_validator::{
    ChainValidator, ChainValidatorDeps, OnChainDeprecated, UpdateInstinctStatus,
};
use sb_learning::learning::chains::tool::ToolRegistry as ChainToolRegistry;
use sb_learning::learning::pipeline::learning_pipeline::LearningPipeline;
use sb_learning::learning::pipeline::learning_queue::{EnqueueOptions, LearningQueue};
use sb_learning::learning::scoring::confidence_scorer::{ConfidenceScorer, ConfidenceScorerConfig};
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::Meta;
use sb_log::logger::Logger;
use sb_log::runtime_paths::Env;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::identity::crash_recovery::build_crash_recovery_context;
use sb_records::identity::identity_state::IdentityStateManager;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_retrieval::vault::vault_registry::VaultRegistry;
use sb_rt::{Bus, BusListener, Handled, yield_now};
use sb_sqlite::Db;
use sb_tools::agents::tools::learning_stats::{AggregationSource, LearningStatsSource};
use sb_toolset::core::tool_registry::{
    DegradedSink, IdentityStateSource, ToolRegistry, ToolRegistryOptions,
};
use sb_turn::agents::providers::selection::chosen_provider::{BootProviders, chosen_provider};

use super::bootstrap_stages_types::{
    GoalContextStageDeps, GoalContextStageResult, ToolChainStageDeps, ToolChainStageResult,
    ToolRegistryStageDeps,
};
use crate::core::promise::{resolved, started};

fn meta<const N: usize>(pairs: [(&str, Value); N]) -> Option<Meta> {
    Some(pairs.into_iter().collect())
}

pub struct GoalContextParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    /// The decomposer is held from boot, so its planning model is asked for per call.
    pub providers: Rc<dyn BootProviders>,
    pub identity_manager: Option<Rc<IdentityStateManager>>,
    /// The database thread of the goal store.
    pub db: Db,
    pub health: ProviderHealthRegistry,
    pub env: Rc<Env>,
}

pub fn initialize_goal_context_stage(
    params: GoalContextParams,
    deps: &GoalContextStageDeps,
) -> Result<GoalContextStageResult, AppError> {
    let logger = params.logger;
    let mut goal_storage = None;
    let mut goal_decomposer = None;
    let provider = chosen_provider(params.providers, WorkloadType::Planning)?;
    let outcome: Result<(), String> = (|| {
        let db_path = sb_js::path::join(&[params.config.memory.db_path.as_str(), "goals.db"]);
        let mut storage = match &deps.create_goal_storage {
            Some(create) => create(&db_path)?,
            None => GoalStorage::new(params.db.clone(), db_path.as_str()),
        };
        // The store stands even when it cannot be opened: detection asks it below.
        let opened = storage.initialize();
        let storage = Rc::new(storage);
        goal_storage = Some(storage.clone());
        opened.map_err(|error| error.to_string())?;
        storage
            .prune_old_trees(None)
            .map_err(|error| error.to_string())?;
        let max_depth = params.config.goal_max_depth;
        goal_decomposer = Some(match &deps.create_goal_decomposer {
            Some(create) => create(provider.clone(), max_depth)?,
            None => GoalDecomposer::new(
                Some(provider.clone()),
                params.health.clone(),
                params.env.clone(),
                DecomposerSettings {
                    max_depth,
                    streaming_enabled: Some(params.config.streaming_enabled),
                    ..DecomposerSettings::default()
                },
            ),
        });
        let _ = logger.info(
            "GoalDecomposer initialized",
            meta([
                ("dbPath", db_path.as_str().into()),
                ("maxDepth", max_depth.into()),
            ]),
        );
        Ok(())
    })();
    if let Err(error) = outcome {
        let _ = logger.warn(
            "GoalDecomposer initialization failed",
            meta([("error", error.into())]),
        );
    }

    let mut interrupted_goal_trees = Vec::new();
    // The crash notice reads an empty list as "0 goal trees were interrupted"; a detection that
    // never ran or threw took no count.
    let mut measured = false;
    if let Some(storage) = &goal_storage {
        let detected = match &deps.detect_interrupted_trees {
            Some(detect) => detect(storage),
            None => detect_interrupted_trees(storage).map_err(|error| error.to_string()),
        };
        match detected {
            Ok(trees) => {
                interrupted_goal_trees = trees;
                measured = true;
                if !interrupted_goal_trees.is_empty() {
                    let _ = logger.info(
                        "Detected interrupted goal trees",
                        meta([("count", (interrupted_goal_trees.len() as f64).into())]),
                    );
                }
            }
            Err(error) => {
                let _ = logger.warn(
                    "Interrupted goal-tree detection failed",
                    meta([("error", error.into())]),
                );
            }
        }
    }

    let mut crash_context = None;
    if let Some(identity) = &params.identity_manager {
        let was_crash = identity.was_crash();
        let state = identity.get_state();
        let trees = measured.then(|| interrupted_goal_trees.clone());
        crash_context = match &deps.build_crash_recovery_context {
            Some(build) => build(was_crash, &state, trees),
            None => build_crash_recovery_context(was_crash, &state, trees),
        };
        if let Some(crash) = &crash_context {
            let trees: Value = if crash.interrupted_trees_measured {
                (crash.interrupted_trees.len() as f64).into()
            } else {
                "unknown".into()
            };
            let _ = logger.warn(
                "Unclean shutdown detected",
                meta([
                    ("downtimeMs", crash.downtime_ms.into()),
                    ("interruptedTrees", trees),
                    ("bootCount", crash.boot_count.into()),
                ]),
            );
        }
    }

    Ok(GoalContextStageResult {
        goal_storage,
        goal_decomposer,
        interrupted_goal_trees,
        crash_context,
    })
}

pub struct ToolRegistryParams {
    pub tool_registry: ToolRegistry,
    pub config: Rc<Config>,
    pub memory_manager: Option<Rc<dyn IMemoryManager>>,
    pub rag_pipeline: Option<Rc<dyn IRAGPipeline>>,
    pub metrics: Rc<MetricsCollector>,
    pub learning_storage: Option<LearningStorage>,
    pub metrics_storage: Option<Rc<MetricsStorage>>,
    pub vault_registry: Option<VaultRegistry>,
    pub get_identity_state: Option<IdentityStateSource>,
    /// Where a missing capability goes so the user hears about it.
    pub on_degraded: Option<DegradedSink>,
}

pub async fn initialize_tool_registry_stage(
    params: ToolRegistryParams,
    deps: ToolRegistryStageDeps,
) -> Result<(), AppError> {
    let options = ToolRegistryOptions {
        memory_manager: params.memory_manager,
        rag_pipeline: params.rag_pipeline,
        metrics_collector: Some(params.metrics),
        learning_storage: params
            .learning_storage
            .map(|storage| Rc::new(storage) as Rc<dyn LearningStatsSource>),
        metrics_storage: params
            .metrics_storage
            .map(|storage| storage as Rc<dyn AggregationSource>),
        vault_registry: params.vault_registry,
        get_identity_state: params.get_identity_state,
        get_daemon_status: deps.get_daemon_status,
        on_degraded: params.on_degraded,
    };
    let (registry, config) = (params.tool_registry, params.config);
    started(async move {
        registry
            .initialize(&config, options)
            .await
            .map_err(|error| AppError::new(error.to_string()))
    })
    .await
}

pub struct ToolChainParams {
    pub config: Rc<Config>,
    pub logger: &'static Logger,
    pub learning_storage: Option<LearningStorage>,
    pub learning_event_bus: Option<Bus<LearningEvent>>,
    pub learning_queue: Option<LearningQueue>,
    pub learning_pipeline: Option<Rc<LearningPipeline>>,
    pub tool_registry: Rc<dyn ChainToolRegistry>,
    pub provider_manager: Rc<dyn BootProviders>,
    pub orchestrator: Rc<dyn ChainToolHost>,
}

pub async fn initialize_tool_chain_stage(
    params: ToolChainParams,
    deps: &ToolChainStageDeps,
) -> ToolChainStageResult {
    let logger = params.logger;
    let none = ToolChainStageResult {
        chain_manager: None,
    };
    if !params.config.tool_chain.enabled {
        return none;
    }
    let (Some(storage), Some(bus)) = (
        params.learning_storage.clone(),
        params.learning_event_bus.clone(),
    ) else {
        return none;
    };

    match build_tool_chain(params, deps, storage, bus).await {
        Ok(manager) => {
            let _ = logger.info("Tool chain synthesis initialized", None);
            ToolChainStageResult {
                chain_manager: Some(manager),
            }
        }
        Err(error) => {
            let _ = logger.warn(
                "Tool chain synthesis initialization failed",
                meta([("error", error.message.into())]),
            );
            none
        }
    }
}

async fn build_tool_chain(
    params: ToolChainParams,
    deps: &ToolChainStageDeps,
    storage: LearningStorage,
    bus: Bus<LearningEvent>,
) -> Result<Rc<ChainManager>, AppError> {
    let chain_config = params.config.tool_chain.clone();
    let shared = Rc::new(storage.clone());
    let detector = match &deps.create_chain_detector {
        Some(create) => create(storage.clone()),
        None => Rc::new(ChainDetector::new(shared.clone(), chain_config.clone())),
    };
    let synthesizer = match &deps.create_chain_synthesizer {
        Some(create) => create(storage.clone()),
        None => Rc::new(ChainSynthesizer::new(
            shared.clone(),
            params.tool_registry.clone(),
            Rc::new(bus.clone()),
            chain_config.clone(),
        )),
    };
    synthesizer.set_provider(chosen_provider(
        params.provider_manager.clone(),
        WorkloadType::Analysis,
    )?);

    // Named before it exists: the validator tells it of a deprecated chain.
    let late: Rc<RefCell<Option<Rc<ChainManager>>>> = Rc::default();
    let pipeline = params.learning_pipeline.clone();
    let update: UpdateInstinctStatus = Rc::new(move |instinct| match &pipeline {
        Some(pipeline) => pipeline
            .update_instinct_status(instinct)
            .map_err(|error| AppError::new(error.to_string())),
        None => Ok(()),
    });
    let told = late.clone();
    let deprecated: OnChainDeprecated = Rc::new(move |name: &JsString| {
        let manager = told.borrow().clone();
        match manager {
            Some(manager) => manager.handle_chain_deprecated(name),
            None => Ok(()),
        }
    });
    let validator_deps = ChainValidatorDeps {
        storage: shared.clone(),
        confidence_scorer: Rc::new(ConfidenceScorer::new(ConfidenceScorerConfig::default())),
        event_bus: Rc::new(bus.clone()),
        update_instinct_status: update,
        on_chain_deprecated: deprecated,
        max_age_days: chain_config.max_age_days,
    };
    let validator = match &deps.create_chain_validator {
        Some(create) => create(validator_deps),
        None => Rc::new(ChainValidator::new(validator_deps)),
    };

    let manager_deps = ChainManagerDeps {
        detector,
        synthesizer,
        tool_registry: params.tool_registry.clone(),
        learning_storage: shared,
        orchestrator: params.orchestrator.clone(),
        event_bus: Rc::new(bus.clone()),
        config: chain_config,
        chain_validator: Some(validator.clone()),
    };
    let manager = match &deps.create_chain_manager {
        Some(create) => create(manager_deps),
        None => Rc::new(ChainManager::new(manager_deps)),
    };
    *late.borrow_mut() = Some(manager.clone());

    manager.start()?;
    // `await chainManager.start()`: the listener below comes a tick later.
    yield_now().await;

    if let Some(queue) = params.learning_queue {
        let listener: BusListener<LearningEvent> = Rc::new(move |event| {
            if let LearningEvent::ChainExecuted(event) = event {
                let (validator, event) = (validator.clone(), event.clone());
                queue.enqueue(
                    Box::new(move || resolved(validator.handle_chain_executed(&event))),
                    EnqueueOptions::default(),
                );
            }
            Handled::Done(Ok(()))
        });
        bus.on("chain:executed", &listener);
    }

    Ok(manager)
}
