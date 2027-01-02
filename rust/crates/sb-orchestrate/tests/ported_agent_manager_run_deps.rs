//! The cases of `agents/multi/agent-manager-run-deps.test.ts`: the manager building the real
//! orchestrator, read through the surfaces a run uses. Where the original reads a private field
//! of the orchestrator, the case reads the option it was built from. The blocks that read source
//! text get the same check on the construction sites of the port; bootstrap's root orchestrator
//! is not ported, so what compares with its option list is left (see `ported-tests.txt`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod agent_manager_support;

use std::cell::RefCell;
use std::rc::Rc;

use agent_manager_support::{Fx, route, run, submitted};
use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, EngineShell, Orchestrator, OrchestratorOptions, WorkerToolMetadata,
};
use sb_budget::budget::budget_config_store::BudgetConfigUpdate;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_contracts::tasks::command_handler::ChatCaller;
use sb_contracts::tasks::types::TaskCommand;
use sb_contracts::traits::{CommandGate, ErrorLessons, ErrorLessonsOnBeforeErrorAnalysisResult};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_engine::agent_core::runner::runner_factory::AgentCoreHooks;
use sb_js::json::Object;
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusManager, DEFAULT_CONSENSUS_CONFIG,
};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_learning::learning::storage::learning_storage::LearningStorage;
use sb_orchestrate::agents::multi::agent_manager::{
    AgentManager, AgentOrchestrator, SharedOrchestratorDeps, ToolRegistryLike,
    agent_orchestrator_factory,
};
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::{
    ModelCapabilitySnapshot, ModelIntelligenceLookup,
};
use sb_providers::agents::providers::selection::model_selector::PickedProviders;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::metrics::metrics_recorder::MetricsRecorder;
use sb_records::metrics::metrics_storage::MetricsStorage;
use sb_rt::Emit;
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_testkit::test_helpers::{ResponseOverrides, create_mock_provider};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

struct Providers(Rc<dyn IAIProvider>);

impl PickedProviders for Providers {}

impl RoutingProviders for Providers {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
}

impl EngineProviderManager for Providers {}

/// A Strada.MCP-shaped tool: only the registry knows anything about it.
struct McpTool(&'static str);

#[async_trait::async_trait(?Send)]
impl IToolBase for McpTool {
    fn name(&self) -> String {
        self.0.to_owned()
    }
    fn description(&self) -> String {
        format!("{} (Strada.MCP)", self.0)
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult::default())
    }
}

impl ITool for McpTool {}

/// A registry with the two Unity writers, the editor closed.
struct Registry(Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>);

impl Registry {
    fn new() -> Rc<Self> {
        let mut map = LinkedHashMap::new();
        map.insert(
            "unity_open_scene".to_owned(),
            WorkerToolMetadata {
                read_only: Some(false),
                requires_bridge: Some(true),
                available: Some(false),
                availability_reason: Some("Unity bridge disconnected".to_owned()),
                ..WorkerToolMetadata::default()
            },
        );
        map.insert(
            "unity_set_transform".to_owned(),
            WorkerToolMetadata {
                read_only: Some(false),
                requires_bridge: Some(true),
                ..WorkerToolMetadata::default()
            },
        );
        Rc::new(Registry(Rc::new(RefCell::new(map))))
    }
}

impl ToolRegistryLike for Registry {
    fn get_all_tools(&self) -> Vec<Rc<dyn ITool>> {
        vec![
            Rc::new(McpTool("unity_open_scene")),
            Rc::new(McpTool("unity_set_transform")),
        ]
    }
    fn get_metadata_map(&self) -> Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>> {
        self.0.clone()
    }
}

/// `TASK_BACKGROUND_EPOCH_MAX_ITERATIONS=10`, no auto-continue, 50 000 interactive tokens.
fn shared_deps() -> SharedOrchestratorDeps {
    let mut task_config = DEFAULT_TASK_CONFIG.clone();
    task_config.background_epoch_max_iterations = 10.0;
    task_config.background_auto_continue = false;
    task_config.background_max_epochs = 1.0;
    task_config.interactive_token_budget = 50_000.0;
    SharedOrchestratorDeps {
        task_config: Some(task_config),
        autonomous_default_enabled: Some(false),
        autonomous_default_hours: Some(24.0),
        supervisor_complexity_threshold: Some(ComplexityThreshold::Moderate),
        conformance_enabled: Some(true),
        conformance_framework_paths_only: Some(true),
        progress_assessment_enabled: Some(true),
        ..SharedOrchestratorDeps::default()
    }
}

struct Built {
    manager: Rc<AgentManager>,
    /// The options of each orchestrator the manager built.
    options: Rc<RefCell<Vec<Hooks>>>,
}

/// The hooks a run is built with.
struct Hooks(SharedOrchestratorDeps);

impl Hooks {
    fn of(o: &OrchestratorOptions) -> Self {
        Hooks(SharedOrchestratorDeps {
            event_emitter: o.event_emitter.clone(),
            instinct_retriever: o.instinct_retriever.clone(),
            metrics: o.metrics.clone(),
            rate_limiter: o.rate_limiter.clone(),
            metrics_recorder: o.metrics_recorder.clone(),
            learning_pipeline: o.learning_pipeline.clone(),
            error_learning_hooks: o.error_learning_hooks.clone(),
            intervention_engine: o.intervention_engine.clone(),
            trajectory_replay_retriever: o.trajectory_replay_retriever.clone(),
            consensus_manager: o.consensus_manager.clone(),
            confidence_estimator: o.confidence_estimator.clone(),
            model_intelligence: o.model_intelligence.clone(),
            supervisor_complexity_threshold: o.supervisor_complexity_threshold,
            conformance_framework_paths_only: o.conformance_framework_paths_only,
            ..SharedOrchestratorDeps::default()
        })
    }
}

fn build(fx: &Fx, registry: Rc<Registry>, shared: SharedOrchestratorDeps) -> Built {
    let options: Rc<RefCell<Vec<Hooks>>> = Rc::default();
    let kept = options.clone();
    let manager = fx.manager_with(|o| {
        o.config.max_concurrent = 4.0;
        o.provider_manager = Rc::new(Providers(Rc::new(create_mock_provider(
            ResponseOverrides::default(),
        ))));
        o.tool_registry = registry;
        o.project_path = format!("{}/project", fx.base());
        o.require_confirmation = true;
        o.strada_deps.core_installed = true;
        o.memory_config.dimensions = 8.0;
        o.shared_orchestrator_deps = shared;
        let product = agent_orchestrator_factory();
        o.create_orchestrator = Rc::new(move |options: OrchestratorOptions| {
            kept.borrow_mut().push(Hooks::of(&options));
            product(options)
        });
    });
    Built { manager, options }
}

/// One chat message through the background submitter: the orchestrator it ran on.
async fn chat_turn(fx: &Fx, built: &Built, chat: &str) -> Rc<Orchestrator> {
    let (submitter, calls) = submitted();
    built.manager.set_background_task_submitter(submitter);
    route(&built.manager, fx.msg(chat, "open the main scene")).await;
    let orchestrator: Rc<dyn AgentOrchestrator> = calls.borrow()[0].2.clone();
    orchestrator.engine().unwrap()
}

fn cost_cap(orchestrator: &Rc<Orchestrator>) -> f64 {
    EngineShell(orchestrator.clone())
        .create_agent_core_port()
        .unwrap()
        .seed
        .cost_cap_usd
}

/// The command handler's owner rule.
struct Owner;

#[async_trait::async_trait(?Send)]
impl CommandGate for Owner {
    async fn command_gate(
        &self,
        _: ChatCaller,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
    ) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn handle(
        &self,
        _: String,
        _: TaskCommand,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    async fn handle_object_member(
        &self,
        _: String,
        _: &'static str,
        _: Vec<sb_js::JsString>,
        _: Option<String>,
        _: Option<String>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

/// Ten dollars a day, nine and a half already spent.
fn nearly_spent(fx: &Fx) -> Rc<sb_budget::budget::unified_budget_manager::UnifiedBudgetManager> {
    let unified = fx.unified();
    unified
        .update_config(&BudgetConfigUpdate {
            daily_limit_usd: Some(10.0),
            ..BudgetConfigUpdate::default()
        })
        .unwrap();
    unified
        .record_cost(
            9.5,
            BudgetSource::Daemon,
            &CostMetadata {
                model: Some("kimi-model".to_owned()),
                ..CostMetadata::default()
            },
        )
        .unwrap();
    unified
}

#[test]
fn classifies_a_registry_declared_unity_writer_as_a_write_that_runs_serially_and_hides_it_while_the_bridge_is_down()
 {
    run(async |fx| {
        let registry = Registry::new();
        let built = build(&fx, registry.clone(), shared_deps());
        let orchestrator = chat_turn(&fx, &built, "cli-local").await;
        for name in ["unity_open_scene", "unity_set_transform"] {
            assert!(
                orchestrator.is_write_operation_for_tests(name),
                "{name} is a write"
            );
            assert!(
                !orchestrator.is_parallel_safe_for_tests(name),
                "{name} runs serially"
            );
        }
        let offer = orchestrator.tool_offered_now("unity_open_scene");
        assert!(!offer.offered);
        assert_eq!(offer.reason.as_deref(), Some("Unity bridge disconnected"));

        // The registry's map is read live: the editor coming back offers the tool again.
        if let Some(entry) = registry.0.borrow_mut().get_mut("unity_open_scene") {
            entry.available = Some(true);
        }
        let offer = orchestrator.tool_offered_now("unity_open_scene");
        assert!(offer.offered);
        assert_eq!(offer.reason, None);
    });
}

#[test]
fn bounds_the_run_by_the_live_usd_headroom_and_the_operators_task_limits() {
    run(async |fx| {
        let unified = nearly_spent(&fx);
        let built = build(&fx, Registry::new(), shared_deps());
        built.manager.set_unified_budget_manager(unified);
        let orchestrator = chat_turn(&fx, &built, "cli-local").await;
        let port = EngineShell(orchestrator).create_agent_core_port().unwrap();
        assert!((port.seed.cost_cap_usd - 0.5).abs() < 1e-6);
        assert_eq!(port.seed.output_token_cap, 50_000.0);
        assert_eq!(
            port.port.get_background_epoch_iteration_limit().unwrap(),
            10.0
        );
        assert!(!port.port.can_auto_continue_background_epoch(1.0).unwrap());
    });
}

#[test]
fn wires_a_budget_manager_set_after_an_agent_is_already_live() {
    run(async |fx| {
        let built = build(&fx, Registry::new(), shared_deps());
        let orchestrator = chat_turn(&fx, &built, "cli-local").await;
        assert_eq!(cost_cap(&orchestrator), f64::INFINITY);
        built.manager.set_unified_budget_manager(nearly_spent(&fx));
        assert!((cost_cap(&orchestrator) - 0.5).abs() < 1e-6);
    });
}

#[test]
fn gives_each_agents_orchestrator_the_command_handlers_owner_rule() {
    run(async |fx| {
        let built = build(&fx, Registry::new(), shared_deps());
        let early = chat_turn(&fx, &built, "chat-before-handler").await;
        let gate: Rc<dyn CommandGate> = Rc::new(Owner);
        built.manager.set_command_handler(gate.clone());
        let late = chat_turn(&fx, &built, "chat-after-handler").await;
        assert!(!Rc::ptr_eq(&early, &late));
        for orchestrator in [early, late] {
            let held = orchestrator.command_gate_for_tests().unwrap();
            assert!(std::ptr::addr_eq(Rc::as_ptr(&held), Rc::as_ptr(&gate)));
        }
    });
}

struct Emitter;

impl Emit<LearningEvent> for Emitter {
    fn emit(&self, _: &LearningEvent) {}
}

struct Lessons;

#[async_trait::async_trait(?Send)]
impl ErrorLessons for Lessons {
    fn enable(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn disable(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn on_before_error_analysis(
        &self,
        _: ErrorContext,
    ) -> Result<ErrorLessonsOnBeforeErrorAnalysisResult, AppError> {
        Err(AppError::new("never asked"))
    }
    async fn on_after_error_resolution(&self, _: ResolutionContext) -> Result<(), AppError> {
        Ok(())
    }
    fn discard_exposure(&self, _: String) -> Result<(), AppError> {
        Ok(())
    }
}

struct Models;

#[async_trait::async_trait(?Send)]
impl ModelIntelligenceLookup for Models {
    fn get_model_info(&self, _: &str) -> Option<ModelCapabilitySnapshot> {
        None
    }
}

#[test]
fn hands_the_run_the_learning_intervention_trajectory_and_consensus_hooks_the_root_run_has() {
    agent_manager_support::logged();
    run(async |fx| {
        let db = sb_sqlite::Db::spawn().unwrap();
        let learning = LearningStorage::new(db.clone(), format!("{}/learning.db", fx.base()));
        learning.initialize().unwrap();
        let metrics = Rc::new(MetricsStorage::new(db, format!("{}/metrics.db", fx.base())));
        metrics.initialize().unwrap();
        let emitter: Rc<dyn Emit<LearningEvent>> = Rc::new(Emitter);
        let lessons: Rc<dyn ErrorLessons> = Rc::new(Lessons);
        let models: Rc<dyn ModelIntelligenceLookup> = Rc::new(Models);
        let mut shared = shared_deps();
        shared.event_emitter = Some(emitter);
        shared.instinct_retriever = Some(Rc::new(InstinctRetriever::new(
            PatternMatcher::new(learning.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions::default(),
        )));
        shared.metrics = Some(Rc::new(MetricsCollector::new()));
        shared.rate_limiter = Some(Rc::new(
            RateLimiter::new(RateLimitOptions::default(), None).unwrap(),
        ));
        shared.metrics_recorder = Some(Rc::new(MetricsRecorder::new(metrics)));
        shared.learning_pipeline = Some(Rc::new(
            LearningPipeline::new(
                learning.clone(),
                DEFAULT_LEARNING_CONFIG.clone(),
                None,
                None,
                None,
            )
            .unwrap(),
        ));
        shared.error_learning_hooks = Some(lessons);
        shared.intervention_engine = Some(Rc::new(InterventionEngine::new(learning.clone())));
        shared.trajectory_replay_retriever =
            Some(Rc::new(TrajectoryReplayRetriever::new(learning, None)));
        shared.consensus_manager = Some(Rc::new(
            ConsensusManager::new(
                DEFAULT_CONSENSUS_CONFIG,
                ProviderHealthRegistry::new(Default::default(), Default::default()),
            )
            .unwrap(),
        ));
        shared.confidence_estimator = Some(Rc::new(ConfidenceEstimator::new()));
        shared.model_intelligence = Some(models);

        let mut wanted = SharedOrchestratorDeps::default();
        macro_rules! keep {
            ($($field:ident),+) => {
                $(wanted.$field = shared.$field.clone();)+
            };
        }
        keep!(
            event_emitter,
            instinct_retriever,
            metrics,
            rate_limiter,
            metrics_recorder,
            learning_pipeline,
            error_learning_hooks,
            intervention_engine,
            trajectory_replay_retriever,
            consensus_manager,
            confidence_estimator,
            model_intelligence
        );
        let built = build(&fx, Registry::new(), shared);
        chat_turn(&fx, &built, "cli-local").await;
        let held = built.options.borrow();
        let held = &held[0].0;
        macro_rules! same {
            ($($field:ident),+) => {
                $(assert!(
                    Rc::ptr_eq(held.$field.as_ref().unwrap(), wanted.$field.as_ref().unwrap()),
                    stringify!($field)
                );)+
            };
        }
        same!(
            event_emitter,
            instinct_retriever,
            metrics,
            rate_limiter,
            metrics_recorder,
            learning_pipeline,
            error_learning_hooks,
            intervention_engine,
            trajectory_replay_retriever,
            consensus_manager,
            confidence_estimator,
            model_intelligence
        );
        assert!(matches!(
            held.supervisor_complexity_threshold,
            Some(ComplexityThreshold::Moderate)
        ));
        assert_eq!(held.conformance_framework_paths_only, Some(true));
    });
}

// ─── the construction sites ─────────────────────────────────────────────────

/// A source file of the port without its comments.
fn source(path: &str) -> String {
    let whole = std::fs::read_to_string(format!(
        "{}/src/agents/multi/{path}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    whole
        .lines()
        .map(|line| line.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn spreads_the_one_shared_deps_object_at_both_sites() {
    assert!(
        source("agent_manager/factory.rs").contains("opts.shared_orchestrator_deps.apply(&mut o)")
    );
}

#[test]
fn lists_in_root_only_only_options_the_root_really_has_and_the_agent_really_lacks() {
    let per_agent = source("agent_manager/factory.rs");
    for key in [
        "task_execution_store",
        "session_summarizer",
        "memory_db_path",
        "interrupted_goal_trees",
        "crash_recovery_context",
    ] {
        // The way an option is set at this site, so that a miss means something.
        assert!(per_agent.contains("o.memory_manager ="));
        assert!(!per_agent.contains(&format!("o.{key} =")), "{key}");
    }
}

#[test]
fn spreads_the_one_shared_deps_object_at_the_delegated_site() {
    assert!(
        source("delegation/delegation_manager/delegation_run.rs")
            .contains("opts.shared_orchestrator_deps.apply(&mut o)")
    );
}

#[test]
fn lists_in_delegate_exempt_only_options_the_root_really_has_and_the_delegate_really_lacks() {
    let delegated = source("delegation/delegation_manager/delegation_run.rs");
    for key in [
        "task_execution_store",
        "session_summarizer",
        "memory_db_path",
        "interrupted_goal_trees",
        "crash_recovery_context",
        "memory_manager",
        "embedding_provider",
        "re_retrieval_config",
        "goal_decomposer",
        "supervisor_brain",
        "dm_policy",
        "user_profile_store",
        "soul_loader",
        "get_identity_state",
    ] {
        assert!(delegated.contains("o.read_only ="));
        assert!(!delegated.contains(&format!("o.{key} =")), "{key}");
    }
}
