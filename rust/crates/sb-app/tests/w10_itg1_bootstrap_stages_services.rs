//! `src/core/bootstrap-stages.test.ts`: the run's temp root, runtime intelligence and tool
//! chain synthesis. No request leaves the process: the catalogue fetches go to a stand-in.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;
#[path = "w10_itg1_bootstrap_stages_support/mod.rs"]
mod support;
#[path = "w10_boot3_support/mod.rs"]
mod w10_boot3_support;

use std::cell::RefCell;
use std::rc::Rc;

use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    RuntimeIntelligenceStageDeps, ToolChainStageDeps,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    RuntimeIntelligenceParams, initialize_runtime_intelligence_stage,
};
use sb_app::core::bootstrap_stages::stage_goals::{ToolChainParams, initialize_tool_chain_stage};
use sb_config::config::config_types::Config;
use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::{ChainExecutionEvent, LearningEvent};
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::learning::chains::chain_types::CompositeMetadata;
use sb_js::JsString;
use sb_kernel::agent_core::routing::provider_router::ProviderRouter;
use sb_learning::learning::chains::chain_manager::ChainManager;
use sb_learning::learning::chains::chain_synthesizer::ChainSynthesizer;
use sb_learning::learning::chains::chain_validator::ChainValidator;
use sb_learning::learning::pipeline::learning_queue::LearningQueue;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_log::Level;
use sb_providers::agents::providers::model_intelligence::{
    ModelIntelligenceService, ModelIntelligenceServiceOptions,
};
use sb_sqlite::Db;
use support::{global_logger, logged, messages, until};
use w10_boot3_support::{TempDir, resolved, run};

fn learning_storage(root: &str) -> LearningStorage {
    let storage = LearningStorage::new(Db::spawn().unwrap(), format!("{root}/learning.db"));
    storage.initialize().unwrap();
    storage
}

/// The configuration of the runtime-intelligence case, every database under `root`.
fn intelligence_config(root: &str) -> Config {
    let mut config = stage::config(root, &[]);
    config.model_intelligence.enabled = true;
    config.model_intelligence.db_path = format!("{root}/memory/model-intelligence.db");
    config.model_intelligence.provider_sources_path = format!("{root}/provider-sources.json");
    config
}

/// The original guards its own `makeConfig`: the stages open real files under these paths.
#[test]
fn opens_its_stage_databases_inside_the_run_s_temp_root_not_the_checkout() {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let used = intelligence_config(&root);
    for path in [
        &stage::config(&root, &[]).memory.db_path,
        &used.memory.db_path,
        &used.model_intelligence.db_path,
    ] {
        assert!(
            std::path::Path::new(path).starts_with(&root),
            "{path} resolves outside {root}"
        );
    }
    let checkout = sb_log::node_fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert!(!std::path::Path::new(&root).starts_with(checkout.ancestors().nth(3).unwrap()));
}

type Made<T> = Rc<RefCell<Option<Rc<T>>>>;

fn same<T>(made: &Made<T>, got: Option<&Rc<T>>) -> bool {
    Rc::ptr_eq(made.borrow().as_ref().unwrap(), got.unwrap())
}

#[test]
fn initializes_runtime_intelligence_routing_and_consensus_services() {
    run(async {
        global_logger();
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let logger = stage::logger(&root);
        let providers = providers::providers(&root, &["kimi"]);
        std::fs::create_dir_all(format!("{root}/memory")).unwrap();
        let config = Rc::new(intelligence_config(&root));
        assert!(
            providers
                .manager
                .get_model_catalog_freshness("kimi")
                .is_none()
        );

        let service: Made<ModelIntelligenceService> = Rc::default();
        let router: Made<ProviderRouter> = Rc::default();
        let consensus: Made<sb_kernel::agent_core::routing::consensus_manager::ConsensusManager> =
            Rc::default();
        let estimator: Made<
            sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator,
        > = Rc::default();
        let db = Db::spawn().unwrap();
        let deps = RuntimeIntelligenceStageDeps {
            create_model_intelligence_service: Some(Box::new({
                let (kept, wire, db) = (service.clone(), providers.wire.clone(), db.clone());
                move |refresh_hours, sources| {
                    let made = ModelIntelligenceService::new(ModelIntelligenceServiceOptions {
                        refresh_hours: Some(refresh_hours),
                        provider_sources_path: Some(sources.to_owned()),
                        http: Some(wire.clone()),
                        db: Some(db.clone()),
                    });
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_trajectory_phase_signal_retriever: None,
            create_provider_router: Some(Box::new({
                let kept = router.clone();
                move |manager, _, _, _, _| {
                    let made = Rc::new(ProviderRouter::new(
                        manager,
                        sb_contracts::agent_core::routing::routing_types::RoutingPreset::Balanced,
                        Default::default(),
                    ));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_consensus_manager: Some(Box::new({
                let (kept, health) = (consensus.clone(), providers.health.clone());
                move |_| {
                    let made = Rc::new(
                        sb_kernel::agent_core::routing::consensus_manager::ConsensusManager::new(
                            sb_kernel::agent_core::routing::consensus_manager::DEFAULT_CONSENSUS_CONFIG,
                            health.clone(),
                        )
                        .unwrap(),
                    );
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_confidence_estimator: Some(Box::new({
                let kept = estimator.clone();
                move || {
                    let made = Rc::new(
                        sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator::new(),
                    );
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
        };
        let result = initialize_runtime_intelligence_stage(
            RuntimeIntelligenceParams {
                config: config.clone(),
                logger,
                provider_manager: providers.manager.clone(),
                learning_storage: Some(learning_storage(&root)),
                db,
                provider_health: providers.health.clone(),
            },
            &deps,
        )
        .await;

        // `initialize(dbPath, { refreshOnInitialize: true })`: opened there, and fetched.
        assert!(std::path::Path::new(&config.model_intelligence.db_path).exists());
        let wire = providers.wire.clone();
        until("the catalogue refresh", || !wire.asked.borrow().is_empty()).await;
        // The manager was given the catalogue.
        assert!(
            providers
                .manager
                .get_model_catalog_freshness("kimi")
                .is_some()
        );
        assert!(same(&service, result.model_intelligence.as_ref()));
        assert!(same(&router, result.provider_router.as_ref()));
        assert!(same(&consensus, result.consensus_manager.as_ref()));
        assert!(same(&estimator, result.confidence_estimator.as_ref()));
        let informed = logged(logger, Level::Info);
        let line = |message: &str, field: &str| {
            informed
                .iter()
                .any(|(m, meta)| m == message && meta.contains(field))
        };
        assert!(
            line("ProviderRouter initialized", r#""preset":"balanced""#),
            "{informed:?}"
        );
        assert!(
            line("ConsensusManager initialized", r#""mode":"auto""#),
            "{informed:?}"
        );
        // The profiles sit beside the catalogue, under the same root.
        assert!(std::path::Path::new(&format!("{root}/memory/dynamic-profiles.db")).exists());
        if let Some(persistence) = &result.dynamic_profile_persistence {
            persistence.close();
        }
        providers.manager.shutdown();
    });
}

/// A tool registry and a tool host with no tools.
struct NoTools;

impl sb_learning::learning::chains::tool::ToolRegistry for NoTools {
    fn has(&self, _: &JsString) -> bool {
        false
    }
    fn get(&self, _: &JsString) -> Option<Rc<dyn ITool>> {
        None
    }
    fn get_metadata(&self, _: &JsString) -> Option<ToolMetadata> {
        None
    }
    fn register_or_update(&self, _: Rc<dyn ITool>, _: CompositeMetadata) -> Result<(), AppError> {
        Ok(())
    }
    fn unregister(&self, _: &JsString) -> bool {
        false
    }
    fn execute(
        &self,
        _: &JsString,
        _: sb_js::json::Object,
        _: ToolContext,
    ) -> sb_contracts::LocalFuture<'static, Result<ToolExecutionResult, AppError>> {
        Box::pin(std::future::ready(Err(AppError::new("no tool here"))))
    }
}

impl sb_learning::learning::chains::chain_manager::ChainToolHost for NoTools {
    fn add_tool(
        &self,
        _: Rc<dyn ITool>,
        _: Option<sb_learning::learning::chains::chain_manager::AddToolMetadata>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn remove_tool(&self, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn initializes_tool_chain_synthesis_and_wires_runtime_feedback() {
    run(async {
        global_logger();
        let dir = TempDir::new().unwrap();
        let root = resolved(&dir);
        let logger = stage::logger(&root);
        let providers = providers::providers(&root, &["kimi"]);
        let mut config = stage::config(&root, &[]);
        config.tool_chain.enabled = true;
        config.tool_chain.max_age_days = 30.0;
        config.tool_chain.detection_interval_ms = 120_000.0;
        let bus = sb_rt::Bus::<LearningEvent>::new(|_| {}, sb_rt::date_now);
        let queue = LearningQueue::default();

        let synthesizer: Made<ChainSynthesizer> = Rc::default();
        let validator: Made<ChainValidator> = Rc::default();
        let manager: Made<ChainManager> = Rc::default();
        let deps = ToolChainStageDeps {
            create_chain_detector: None,
            create_chain_synthesizer: Some(Box::new({
                let (kept, bus, config) =
                    (synthesizer.clone(), bus.clone(), config.tool_chain.clone());
                move |storage| {
                    let made = Rc::new(ChainSynthesizer::new(
                        Rc::new(storage),
                        Rc::new(NoTools),
                        Rc::new(bus.clone()),
                        config.clone(),
                    ));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_chain_validator: Some(Box::new({
                let kept = validator.clone();
                move |deps| {
                    let made = Rc::new(ChainValidator::new(deps));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
            create_chain_manager: Some(Box::new({
                let kept = manager.clone();
                move |deps| {
                    let made = Rc::new(ChainManager::new(deps));
                    *kept.borrow_mut() = Some(made.clone());
                    made
                }
            })),
        };
        let result = initialize_tool_chain_stage(
            ToolChainParams {
                config: Rc::new(config),
                logger,
                learning_storage: Some(learning_storage(&root)),
                learning_event_bus: Some(bus.clone()),
                learning_queue: Some(queue.clone()),
                learning_pipeline: None,
                tool_registry: Rc::new(NoTools),
                provider_manager: providers.manager.clone(),
                orchestrator: Rc::new(NoTools),
            },
            &deps,
        )
        .await;

        assert!(
            synthesizer
                .borrow()
                .as_ref()
                .unwrap()
                .wired_provider()
                .is_some()
        );
        assert!(
            messages(logger, Level::Info).contains(&"Tool chain synthesis initialized".to_owned())
        );
        // Started: the stage awaited the manager's start, which logs it.
        assert!(
            messages(sb_log::logger::get_logger().unwrap(), Level::Info)
                .contains(&"ChainManager started".to_owned())
        );
        assert!(bus.listener_count("chain:executed") >= 1);
        // A job that never ends holds the queue, so that what is enqueued stays in it.
        queue.enqueue(Box::new(sb_rt::Task::pending), Default::default());
        sb_rt::yield_now().await;
        let queued = queue.stats().queued;
        bus.emit(&LearningEvent::ChainExecuted(ChainExecutionEvent {
            chain_name: "demo".to_owned(),
            success: true,
            step_results: Vec::new(),
            total_duration_ms: 1.0,
            timestamp: 1.0,
            parallel_branches: None,
            cancelled_steps: None,
            rollback_report: None,
            forward_recovery: None,
        }));
        assert_eq!(queue.stats().queued, queued + 1.0);
        assert!(same(&manager, result.chain_manager.as_ref()));
        manager.borrow().as_ref().unwrap().stop();
        providers.manager.shutdown();
    });
}
