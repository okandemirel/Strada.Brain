//! `agents/multi/delegation/delegation-run-deps.test.ts`: the manager builds the delegate's
//! orchestrator with a chat turn's run dependencies. The real manager and orchestrator; the run
//! itself is stood in, and reads the orchestrator while it holds it. The last case reads
//! `core/bootstrap.ts`, which is not ported.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod delt1_runs;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use delt1_runs::learning::storage;
use delt1_runs::{Model, Rig, Say, Setup, run};
use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{
    ComplexityThreshold, EngineShell, FrameworkKnowledge, Orchestrator, VaultRegistry,
    WorkerToolMetadata,
};
use sb_budget::budget::budget_config_store::BudgetConfigUpdate;
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_budget::budget::unified_budget_manager::{
    BudgetEvent, BudgetEventBus, BudgetProcessOptions, UnifiedBudgetManager,
};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::agent_state::StepResult;
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::providers::provider_core_interface::ToolCall;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::hooks::error_learning_hooks::{ErrorContext, ResolutionContext};
use sb_contracts::learning::types::DEFAULT_LEARNING_CONFIG;
use sb_contracts::traits::{ErrorLessons, ErrorLessonsOnBeforeErrorAnalysisResult};
use sb_contracts::vault::vault_interface::{
    IVault, VaultFile, VaultFileKind, VaultFileLang, VaultKind, VaultQuery, VaultQueryResult,
    VaultStats, VaultSyncResult, VaultUpdate,
};
use sb_engine::agent_core::engine::port::TrajectoryCredit;
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, AgentRunner, TerminalStatus};
use sb_engine::agent_core::runner::runner_factory::AgentCoreHooks;
use sb_js::json::{Object, Value};
use sb_kernel::agent_core::routing::confidence_estimator::ConfidenceEstimator;
use sb_kernel::agent_core::routing::consensus_manager::{
    ConsensusManager, DEFAULT_CONSENSUS_CONFIG,
};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_learning::agents::instinct_retriever::{InstinctRetriever, InstinctRetrieverOptions};
use sb_learning::agents::trajectory_replay_retriever::TrajectoryReplayRetriever;
use sb_learning::learning::intervention::intervention_engine::InterventionEngine;
use sb_learning::learning::matching::pattern_matcher::{PatternMatcher, PatternMatcherOptions};
use sb_learning::learning::pipeline::learning_pipeline::facade::LearningPipeline;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegateOrchestrator, DelegationManager, LeaseSource, OrchestratorFactory,
};
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_prompt::agents::orchestrator_trajectory_replay::TrajectoryReplayParams;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::{
    ModelCapabilitySnapshot, ModelIntelligenceLookup,
};
use sb_rt::{Emit, Task};
use sb_tools::agents::tools::vault_graph_explore_tool::VaultGraphExploreTool;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ToolExecutionMode, ToolExecutionOptions,
};
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

const PROJECT: &str = "unity-project";
const SESSION: &str = "delegation-sub";

// ─── the stood-in run ───────────────────────────────────────────────────────

/// Handed the orchestrator and the options of a tool step over the run's own lease.
type During = Rc<dyn Fn(Rc<Orchestrator>, ToolExecutionOptions) -> LocalFuture<'static, ()>>;

struct Runner(Rc<Orchestrator>, During);

impl AgentRunner for Runner {
    fn run(
        &self,
        request: AgentRunRequest,
        _: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        let step = ToolExecutionOptions {
            mode: Some(ToolExecutionMode::Delegated),
            workspace_lease: request.workspace_lease,
            ..ToolExecutionOptions::default()
        };
        let during = (self.1)(self.0.clone(), step);
        Box::pin(async move {
            during.await;
            Ok(AgentRunResult {
                status: TerminalStatus::Completed,
                final_text: "done".into(),
                final_summary: "done".into(),
                reason: None,
                provider: "mock-provider".to_owned(),
                model: None,
                catalog_version: "mock-provider:mock-model".to_owned(),
                assignment_version: 0.0,
                workspace_id: None,
                touched_files: Vec::new(),
                tool_trace: Vec::new(),
                verification_results: Vec::new(),
                review_findings: Vec::new(),
                artifacts: Vec::new(),
                usage: None,
                terminal_state: None,
                cancel_reason: None,
            })
        })
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The real orchestrator, with its run stood in.
struct Held(Rc<Orchestrator>, During);

impl DelegateOrchestrator for Held {
    fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        self.0.set_unified_budget_manager(manager);
    }
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        self.0.seed_user_authorized_paths(chat_id, paths);
    }
    fn set_framework_prompt_generator(
        &self,
        _: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn select_runner(&self, _: RunnerMode) -> Result<Rc<dyn AgentRunner>, AppError> {
        Ok(Rc::new(Runner(self.0.clone(), self.1.clone())))
    }
    fn dispose(&self) -> Task<()> {
        Orchestrator::dispose(&self.0)
    }
}

// ─── the project, its tools and its lease ───────────────────────────────────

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

/// The two Unity writers, the editor closed.
fn metadata() -> LinkedHashMap<String, WorkerToolMetadata> {
    let writer = |available: Option<bool>, reason: Option<&str>| WorkerToolMetadata {
        read_only: Some(false),
        requires_bridge: Some(true),
        available,
        availability_reason: reason.map(str::to_owned),
        ..WorkerToolMetadata::default()
    };
    let mut map = delt1_runs::read_only(&["vault_graph_explore"]);
    map.insert(
        "unity_open_scene".to_owned(),
        writer(Some(false), Some("Unity bridge disconnected")),
    );
    map.insert("unity_set_transform".to_owned(), writer(None, None));
    map
}

struct Lease {
    source: String,
    path: String,
}

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "delegation-1".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.source.clone()
    }
    fn lease_root(&self) -> String {
        self.path.clone()
    }
    fn path(&self) -> String {
        self.path.clone()
    }
    fn label(&self) -> Option<String> {
        None
    }
    fn worker_id(&self) -> Option<String> {
        None
    }
    fn created_at(&self) -> f64 {
        0.0
    }
    async fn commit(&self) -> Result<WorkspaceCommitResult, AppError> {
        Ok(WorkspaceCommitResult {
            written: Vec::new(),
            conflicts: Vec::new(),
            refused_system_owned: None,
            refused_framework_package: None,
            removed: Vec::new(),
            deleted: Vec::new(),
            failed: Vec::new(),
            conflicts_quarantined_under: None,
            quarantined: 0.0,
            captures_pruned: None,
            commits_replayed: None,
            change_review: None,
        })
    }
    async fn release(&self) -> Result<(), AppError> {
        Ok(())
    }
}

struct Leases(Rc<Lease>);

impl LeaseSource for Leases {
    fn acquire_lease(
        &self,
        _: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let lease: Rc<dyn WorkspaceLease> = self.0.clone();
        Box::pin(async move { Ok(lease) })
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        Box::pin(async {})
    }
}

// ─── the manager under a case ───────────────────────────────────────────────

/// The run hooks of one orchestrator's options, and its `conformance_framework_paths_only`.
type Handed = Rc<RefCell<Vec<(SharedOrchestratorDeps, Option<bool>)>>>;

struct Case {
    rig: Rig,
    model: Rc<Model>,
    lease: Rc<Lease>,
    /// The options' hooks as the one orchestrator built was handed them.
    handed: Handed,
}

impl Case {
    fn new() -> Self {
        let rig = Rig::new(PROJECT);
        for dir in ["strada-workspaces/delegation-1", "strada-brain"] {
            std::fs::create_dir_all(rig.path(dir)).unwrap();
        }
        let lease = Rc::new(Lease {
            source: rig.path(PROJECT),
            path: rig.path("strada-workspaces/delegation-1"),
        });
        // The one call a case may make: the shell reviewer, which refuses.
        let model = Model::new(|_, _| Say::Text(r#"{"decision":"reject","reason":"no"}"#));
        Case {
            rig,
            model,
            lease,
            handed: Rc::default(),
        }
    }

    fn factory(&self, during: During) -> OrchestratorFactory {
        let (providers, handed) = (self.model.manager(), self.handed.clone());
        Rc::new(move |mut options| {
            options.provider_manager = providers.clone();
            let mut held = SharedOrchestratorDeps::default();
            macro_rules! keep {
                ($($field:ident),+) => {
                    $(held.$field = options.$field.clone();)+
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
            held.supervisor_complexity_threshold = options.supervisor_complexity_threshold;
            handed
                .borrow_mut()
                .push((held, options.conformance_framework_paths_only));
            let held: Rc<dyn DelegateOrchestrator> =
                Rc::new(Held(Orchestrator::new(options).unwrap(), during.clone()));
            Ok(held)
        })
    }

    fn manager(
        &self,
        shared: SharedOrchestratorDeps,
        vaults: Option<VaultRegistry>,
        during: During,
    ) -> Rc<DelegationManager> {
        let mut setup: Setup = self.rig.setup(PROJECT, &self.model);
        setup.parent_tools = vec![
            Rc::new(McpTool("unity_open_scene")),
            Rc::new(McpTool("unity_set_transform")),
            Rc::new(VaultGraphExploreTool::new()),
        ];
        setup.metadata = Rc::new(RefCell::new(metadata()));
        setup.shared = shared;
        setup.factory = self.factory(during);
        setup.vaults = vaults;
        setup.leases = Some(Rc::new(Leases(self.lease.clone())));
        self.rig.manager(setup)
    }

    async fn delegate(&self, manager: &Rc<DelegationManager>) {
        let project = self.rig.path(PROJECT);
        let mut asked = delt1_runs::request("code_review", "Review Anemometer");
        asked.tool_context = ToolContext {
            project_path: project.clone(),
            source_project_path: Some(project.clone()),
            working_directory: project,
            chat_id: Some("cli-local".to_owned()),
            user_id: Some("cli-user".to_owned()),
            ..ToolContext::default()
        };
        let done = manager.delegate(asked).await.unwrap();
        assert_eq!(done.content.to_string_lossy(), "done");
    }

    /// One delegation whose run is `during`; the run must have happened.
    async fn delegated(
        &self,
        shared: SharedOrchestratorDeps,
        vaults: Option<VaultRegistry>,
        during: impl Fn(Rc<Orchestrator>, ToolExecutionOptions) -> LocalFuture<'static, ()> + 'static,
    ) {
        let ran = Rc::new(Cell::new(false));
        let seen = ran.clone();
        let manager = self.manager(
            shared,
            vaults,
            Rc::new(move |orchestrator, step| {
                seen.set(true);
                during(orchestrator, step)
            }),
        );
        self.delegate(&manager).await;
        assert!(ran.get(), "the delegate never ran");
    }
}

/// Bootstrap's `createSharedOrchestratorDeps` with a marker value for every run hook.
fn shared_deps() -> SharedOrchestratorDeps {
    let mut task_config = DEFAULT_TASK_CONFIG.clone();
    task_config.background_epoch_max_iterations = 6.0;
    task_config.interactive_token_budget = 50_000.0;
    let mut shared = delt1_runs::hooks_off();
    shared.task_config = Some(task_config);
    shared.supervisor_complexity_threshold = Some(ComplexityThreshold::Moderate);
    shared.conformance_enabled = Some(true);
    shared.conformance_framework_paths_only = Some(true);
    shared.progress_assessment_enabled = Some(true);
    shared
}

fn nothing() -> LocalFuture<'static, ()> {
    Box::pin(async {})
}

fn seed_of(orchestrator: &Rc<Orchestrator>) -> (f64, f64, f64) {
    let core = EngineShell(orchestrator.clone())
        .create_agent_core_port()
        .unwrap();
    (
        core.seed.cost_cap_usd,
        core.seed.output_token_cap,
        core.port.get_background_epoch_iteration_limit().unwrap(),
    )
}

struct Quiet;

impl BudgetEventBus for Quiet {
    fn emit(&self, _: BudgetEvent) -> Result<(), AppError> {
        Ok(())
    }
}

#[test]
fn classifies_a_registry_declared_unity_writer_as_a_write_that_runs_serially_and_hides_it_while_the_bridge_is_down()
 {
    run(async || {
        let case = Case::new();
        case.delegated(shared_deps(), None, |orchestrator, _| {
            for name in ["unity_open_scene", "unity_set_transform"] {
                assert!(orchestrator.is_write_operation_for_tests(name), "{name}");
                assert!(!orchestrator.is_parallel_safe_for_tests(name), "{name}");
            }
            let closed = orchestrator.tool_offered_now("unity_open_scene");
            assert!(!closed.offered);
            assert_eq!(closed.reason.as_deref(), Some("Unity bridge disconnected"));
            assert!(orchestrator.tool_offered_now("unity_set_transform").offered);
            nothing()
        })
        .await;
    });
}

#[test]
fn bounds_the_delegated_run_by_the_operators_task_limits() {
    run(async || {
        let case = Case::new();
        case.delegated(shared_deps(), None, |orchestrator, _| {
            let (_, output_token_cap, epoch_limit) = seed_of(&orchestrator);
            assert_eq!(output_token_cap, 50_000.0);
            assert_eq!(epoch_limit, 6.0);
            nothing()
        })
        .await;
    });
}

#[test]
fn bounds_the_delegated_run_by_the_live_usd_headroom() {
    run(async || {
        let case = Case::new();
        case.rig.storage.migrate_budget_source().unwrap();
        let unified = Rc::new(UnifiedBudgetManager::new(
            Rc::new(delt1_runs::budget_store::DaemonStorage::open(
                &case.rig.path("budget.db"),
            )),
            Rc::new(Quiet),
            Some(Rc::new(|_: &str| None)),
            BudgetProcessOptions::default(),
        ));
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
                    model: Some("deepseek-chat".to_owned()),
                    ..CostMetadata::default()
                },
            )
            .unwrap();
        let cap = Rc::new(Cell::new(f64::NAN));
        let seen = cap.clone();
        let manager = case.manager(
            shared_deps(),
            None,
            Rc::new(move |orchestrator, _| {
                seen.set(seed_of(&orchestrator).0);
                nothing()
            }),
        );
        manager.set_unified_budget_manager(unified);
        case.delegate(&manager).await;
        assert!((cap.get() - 0.5).abs() < 1e-6, "{}", cap.get());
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
    run(async || {
        let case = Case::new();
        let learning = storage(&case.rig);
        let mut shared = shared_deps();
        shared.event_emitter = Some(Rc::new(Emitter));
        shared.instinct_retriever = Some(Rc::new(InstinctRetriever::new(
            PatternMatcher::new(learning.clone(), PatternMatcherOptions::default()),
            InstinctRetrieverOptions::default(),
        )));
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
        shared.error_learning_hooks = Some(Rc::new(Lessons));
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
        shared.model_intelligence = Some(Rc::new(Models));
        let wanted = shared.clone();
        case.delegated(shared, None, |_, _| nothing()).await;

        let handed = case.handed.borrow();
        let (held, framework_paths_only) = &handed[0];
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
        assert_eq!(*framework_paths_only, Some(true));
    });
}

struct Vault {
    id: &'static str,
    kind: VaultKind,
    root: String,
    asked: Rc<RefCell<Vec<&'static str>>>,
}

#[async_trait::async_trait(?Send)]
impl IVault for Vault {
    fn id(&self) -> String {
        self.id.to_owned()
    }
    fn kind(&self) -> VaultKind {
        self.kind
    }
    fn root_path(&self) -> String {
        self.root.clone()
    }
    async fn init(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn sync(&self) -> Result<VaultSyncResult, AppError> {
        Err(AppError::new("unused"))
    }
    async fn query(&self, _: VaultQuery) -> Result<VaultQueryResult, AppError> {
        self.asked.borrow_mut().push(self.id);
        Ok(VaultQueryResult {
            hits: Vec::new(),
            budget_used: 0.0,
            truncated: false,
        })
    }
    async fn stats(&self) -> Result<VaultStats, AppError> {
        Err(AppError::new("unused"))
    }
    async fn dispose(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn list_files(&self) -> Result<Vec<VaultFile>, AppError> {
        Ok([
            "Assets/Scripts/Anemometer.cs",
            "Assets/Scripts/Barometer.cs",
        ]
        .iter()
        .map(|path| VaultFile {
            path: (*path).to_owned(),
            blob_hash: String::new(),
            mtime_ms: 0.0,
            size: 0.0,
            lang: VaultFileLang::Csharp,
            kind: VaultFileKind::Source,
            indexed_at: 0.0,
        })
        .collect())
    }
    async fn read_file(&self, _: &str) -> Result<String, AppError> {
        Err(AppError::new("unused"))
    }
    fn on_update(&self, _: Rc<dyn Fn(VaultUpdate)>) -> Result<Rc<dyn Fn()>, AppError> {
        Ok(Rc::new(|| {}))
    }
}

#[test]
fn resolves_the_projects_vault_from_a_leased_delegate_for_its_tools_and_its_prompt() {
    run(async || {
        let case = Case::new();
        let asked: Rc<RefCell<Vec<&'static str>>> = Rc::default();
        let registry = VaultRegistry::new();
        for (id, kind, dir) in [
            ("unity:project", VaultKind::UnityProject, PROJECT),
            ("self:strada-brain", VaultKind::Self_, "strada-brain"),
        ] {
            let root = sb_log::node_fs::canonicalize(case.rig.path(dir)).unwrap();
            let vault: Rc<dyn IVault> = Rc::new(Vault {
                id,
                kind,
                root: root.to_string_lossy().into_owned(),
                asked: asked.clone(),
            });
            registry.register(vault, None).unwrap();
        }
        case.delegated(shared_deps(), Some(registry), |orchestrator, step| {
            Box::pin(async move {
                let mut input = Object::new();
                input.insert("query", "Anemometer");
                let results = orchestrator
                    .execute_tool_calls_for_tests(
                        SESSION,
                        vec![ToolCall {
                            id: "tc-1".into(),
                            name: "vault_graph_explore".to_owned(),
                            input: Value::Object(input),
                            provider_metadata: None,
                        }],
                        step,
                    )
                    .await
                    .unwrap();
                assert!(
                    results[0].is_error != Some(true),
                    "{}",
                    results[0].content.to_string_lossy()
                );
                let prompt = orchestrator.system_prompt().unwrap().to_string_lossy();
                assert!(prompt.contains("This project is indexed in the vault: 2 files"));
                assert!(!prompt.contains("NOT indexed in the vault"));
            })
        })
        .await;
        let asked = asked.borrow();
        assert!(!asked.is_empty());
        assert!(asked.iter().all(|id| *id == "unity:project"), "{asked:?}");
    });
}

#[test]
fn reviews_a_leased_delegates_shell_command_with_the_real_root_shell_exec_redirects_from() {
    run(async || {
        let case = Case::new();
        let project = case.rig.path(PROJECT);
        let other = case.rig.path("strada-brain");
        let leased = case.lease.path.clone();
        case.delegated(shared_deps(), None, move |orchestrator, step| {
            // The run was given the lease itself, not only its path as the project.
            assert_eq!(step.workspace_lease.as_ref().unwrap().path(), leased);
            let commands = [
                (format!("dotnet build {project}/Project.sln"), step.clone()),
                (format!("dotnet build {other}/Project.sln"), step),
            ];
            Box::pin(async move {
                // The reviewer refuses both. Only a command rooted in the project the lease was
                // cut from, which shell_exec redirects into the lease, is allowed over it.
                let mut approvals = Vec::new();
                for (command, step) in commands {
                    let mut input = Object::new();
                    input.insert("command", command.as_str());
                    let (approved, _) = orchestrator
                        .clone()
                        .review_write_for_tests(SESSION, "shell_exec", Value::Object(input), step)
                        .await
                        .unwrap();
                    approvals.push(approved);
                }
                assert_eq!(approvals, [true, false]);
            })
        })
        .await;
    });
}

#[test]
fn records_a_leased_delegates_trajectory_under_the_project_not_the_lease() {
    run(async || {
        let case = Case::new();
        let learning = storage(&case.rig);
        let mut shared = shared_deps();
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
        case.delegated(shared, None, |orchestrator, _| {
            orchestrator
                .record_in_run_trajectory_credit_for_tests(TrajectoryCredit {
                    chat_id: SESSION.to_owned(),
                    session_id: SESSION.to_owned(),
                    task_description: "Review Anemometer".into(),
                    success: true,
                    step_results: vec![StepResult {
                        tool_name: "file_read".to_owned(),
                        success: true,
                        summary: "read Anemometer.cs".into(),
                        timestamp: delt1_runs::now(),
                        error_category: None,
                        input_signature: None,
                        target_path: None,
                        command: None,
                    }],
                })
                .unwrap();
            nothing()
        })
        .await;
        learning.flush().unwrap();
        let (db, handle) = learning.get_database().unwrap();
        let recorded: Vec<String> = db
            .with(&handle, |c| {
                sb_sqlite::all(c, "SELECT project_id FROM trajectories", &[])
            })
            .unwrap()
            .into_iter()
            .map(|row| {
                row.get("project_id")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string_lossy()
            })
            .collect();
        assert_eq!(recorded, [case.rig.path(PROJECT)]);
    });
}

#[test]
fn builds_a_leased_delegates_replay_context_on_the_projects_world_not_the_leases() {
    run(async || {
        let case = Case::new();
        let project = case.rig.path(PROJECT);
        let lease = case.lease.path.clone();
        case.delegated(shared_deps(), None, move |orchestrator, _| {
            let (project, lease) = (project.clone(), lease.clone());
            Box::pin(async move {
                let context = orchestrator
                    .build_trajectory_replay_context(TrajectoryReplayParams {
                        chat_id: SESSION.to_owned(),
                        ..TrajectoryReplayParams::default()
                    })
                    .await
                    .unwrap();
                let summary = context.project_world_summary.unwrap().to_string_lossy();
                assert!(summary.contains(&format!("root={project}")), "{summary}");
                assert!(!summary.contains(&lease), "{summary}");
            })
        })
        .await;
    });
}
