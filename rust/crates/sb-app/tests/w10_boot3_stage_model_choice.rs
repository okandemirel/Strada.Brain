//! Ports of `core/bootstrap-stages/stage-model-choice.test.ts`: every place the boot stages
//! build asks the chooser. Each stage is run as bootstrap runs it, and what it built is used
//! with a chooser that records what it was asked.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot3_support;

#[path = "w10_boot3_support/agents.rs"]
mod agents;
#[path = "w10_boot3_support/providers.rs"]
mod providers;
#[path = "w10_boot3_support/stage.rs"]
mod stage;

use std::cell::RefCell;
use std::rc::Rc;

use sb_agent::agents::orchestrator::{Orchestrator, OrchestratorChannel, OrchestratorOptions};
use sb_app::core::bootstrap_stages::bootstrap_stages_types::{
    BootstrapEmbeddingStatus, DashboardPostBootStageDeps, EmbeddingState, GoalContextStageDeps,
    MemoryConsolidationStageDeps, SessionRuntimeStageDeps, StageConsolidation, ToolChainStageDeps,
};
use sb_app::core::bootstrap_stages::stage_agents::{
    ConsolidationLoop, ConsolidationMemory, MemoryConsolidationParams,
    initialize_memory_consolidation_stage,
};
use sb_app::core::bootstrap_stages::stage_finalization::{
    DashboardPostBootParams, register_dashboard_post_boot_stage,
};
use sb_app::core::bootstrap_stages::stage_goals::{
    GoalContextParams, ToolChainParams, initialize_goal_context_stage, initialize_tool_chain_stage,
};
use sb_app::core::bootstrap_stages::stage_runtime::runtime_state::{
    AgentDbStores, SessionMemory, SessionRuntimeParams, initialize_session_runtime_stage,
};
use sb_app::core::bootstrap_stages::stage_supervisor::{
    StageDecomposer, SupervisorProviders, SupervisorStageDeps, SupervisorStageParams,
    initialize_supervisor_stage,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, StopReason, ToolDefinition,
    UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::providers::provider_types::ProviderExecutionCandidate;
use sb_contracts::agents::supervisor::supervisor_types::WorkerExecutionEnvelope;
use sb_contracts::agents::tools::tool_core_interface::{ToolContext, ToolExecutionResult};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::core::tool_registry_types::ToolMetadata;
use sb_contracts::goals::types::{GoalNode, GoalStatus, GoalTree};
use sb_contracts::learning::chains::chain_types::CompositeMetadata;
use sb_contracts::memory::unified::unified_memory_interface::{
    QuantizationType, default_memory_config,
};
use sb_contracts::supervisor::supervisor_types::{NodeResult, NodeStatus, SupervisorContext};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_extensions::env::ProcessEnv;
use sb_extensions::skills::World;
use sb_goals::goals::decompose::decomposer::DecomposeOptions;
use sb_goals::goals::decompose::prompt::DecompositionContext;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, CapabilityTag, Preference, TaggedGoalNode,
};
use sb_js::JsString;
use sb_memory::memory::unified::agentdb_memory::AgentDbMemory;
use sb_orchestrate::supervisor::node_model_choice::NodeRun;
use sb_orchestrate::supervisor::supervisor_brain::{
    SupervisorBrain, SupervisorBrainOptions, SupervisorDecomposer,
};
use sb_orchestrate::supervisor::supervisor_verification::VerifierProviders;
use sb_prompt::agents::soul::soul_loader::SoulLoader;
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_chooser::{
    ChoiceRequest, ChoiceRole, ModelChooser, ModelPick, SeatModel, Standing,
};
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, ModelSelector, PickedProviders, assignment_of,
    install_model_selector,
};
use sb_records::dashboard::metrics::MetricsCollector;
use sb_records::tasks::task_storage::TaskStorage;
use sb_rt::Task;
use sb_tasks::tasks::task_manager::TaskManager;
use sb_turn::agents::providers::selection::chosen_provider::{
    BootProviders, VisionProviders, VisionSeat,
};
use sb_values::common::capability_contract::{BootReport, GoldenPath};
use sb_web::dashboard::server::{DashboardServer, DashboardServerOptions};
use sb_web::dashboard::server_types::Machine;
use w10_boot3_support::{TempDir, resolved, run};

type Provider = Rc<dyn IAIProvider>;

// ── the chooser ────────────────────────────────────────────────────────────

#[derive(Clone)]
struct Asked {
    request: ChoiceRequest,
    trial: bool,
}

#[derive(Default)]
struct Chooser {
    asked: RefCell<Vec<Asked>>,
    offer: Option<(&'static str, &'static str)>,
}

impl Chooser {
    fn answer(&self, request: &ChoiceRequest, trial: bool) -> Option<ModelPick> {
        self.asked.borrow_mut().push(Asked {
            request: request.clone(),
            trial,
        });
        self.offer.map(|(seat, model)| ModelPick {
            seat: seat.to_owned(),
            model: model.to_owned(),
            newcomer: true,
            account_listed_model: true,
            why: "test".to_owned(),
            ..ModelPick::default()
        })
    }

    /// `[kind, role, trial, vision]` of every request.
    fn asked(&self) -> Vec<(WorkloadType, ChoiceRole, bool, bool)> {
        self.asked
            .borrow()
            .iter()
            .map(|a| {
                let request = &a.request;
                (
                    request.kind,
                    request.role,
                    a.trial,
                    request.vision == Some(true),
                )
            })
            .collect()
    }

    /// `[kind, trial]` of every request.
    fn kinds(&self) -> Vec<(WorkloadType, bool)> {
        self.asked
            .borrow()
            .iter()
            .map(|a| (a.request.kind, a.trial))
            .collect()
    }
}

impl ModelChooser for Chooser {
    fn choose(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(self.answer(request, false))
    }
    fn trial(&self, request: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(self.answer(request, true))
    }
    fn standing(
        &self,
        _: WorkloadType,
        _: ChoiceRole,
        _: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "unproven".to_owned(),
            n: 0.0,
            price: None,
        })
    }
    fn stands(&self, _: Option<&ModelPick>, _: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

/// A selector over a recording chooser, installed until dropped.
struct Installed {
    chooser: Rc<Chooser>,
    uninstall: Box<dyn Fn()>,
}

impl Drop for Installed {
    fn drop(&mut self) {
        (self.uninstall)();
    }
}

fn install(offer: Option<(&'static str, &'static str)>) -> Installed {
    let chooser = Rc::new(Chooser {
        offer,
        ..Chooser::default()
    });
    let selector = ModelSelector::new(
        chooser.clone(),
        Box::new(|_| Ok(())),
        Rc::new(sb_rt::date_now),
    );
    Installed {
        chooser,
        uninstall: install_model_selector(Rc::new(selector)),
    }
}

// ── the providers ──────────────────────────────────────────────────────────

struct Model(String);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Model {
    fn name(&self) -> String {
        self.0.clone()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            vision: true,
            ..ProviderCapabilities::default()
        }
    }
    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Ok(ProviderResponse {
            text: r#"{"verdict":"approve"}"#.into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

fn model(name: &str) -> Provider {
    Rc::new(Model(name.to_owned()))
}

async fn say(target: &Provider) {
    target
        .chat(
            &JsString::from("system"),
            vec![ConversationMessage::User(UserMessage {
                content: UserContent::Text("hello".into()),
            })],
            Vec::new(),
            None,
        )
        .await
        .unwrap();
}

/// The original's manager: the seats alpha and beta, the chat on alpha.
struct Seats;

const SEATS: [(&str, &str); 2] = [("alpha", "a-1"), ("beta", "b-1")];

impl PickedProviders for Seats {
    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some("alpha".to_owned()),
            model: Some("a-1".to_owned()),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(SEATS
            .iter()
            .map(|(name, model)| AvailableProvider {
                name: (*name).to_owned(),
                default_model: Some((*model).to_owned()),
            })
            .collect())
    }
    fn can_build_picked(&self) -> bool {
        true
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        _: &SeatModel,
        _: Option<&[String]>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(Some(model(&format!("picked-{}", pick.seat))))
    }
}

impl BootProviders for Seats {
    fn get_provider(&self, _: &str) -> Result<Provider, AppError> {
        Ok(model("alpha"))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(Some(model(name)))
    }
}

impl VisionProviders for Seats {
    fn get_vision_provider(&self) -> Result<Option<VisionSeat>, AppError> {
        Ok(Some(VisionSeat {
            provider: model("alpha"),
            name: "alpha".to_owned(),
            model: Some("a-1".to_owned()),
        }))
    }
}

impl VerifierProviders for Seats {
    fn list_execution_candidates(
        &self,
        _: Option<&str>,
    ) -> Option<Result<Vec<(String, Option<String>)>, AppError>> {
        Some(Ok(SEATS
            .iter()
            .map(|(name, model)| ((*name).to_owned(), Some((*model).to_owned())))
            .collect()))
    }
    fn get_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Result<Option<Provider>, AppError> {
        Ok(Some(model(name)))
    }
    fn get_primary_provider_by_name(
        &self,
        name: &str,
        _: Option<&str>,
    ) -> Option<Result<Option<Provider>, AppError>> {
        Some(Ok(Some(model(name))))
    }
    fn allows_provider(&self, _: &str) -> Option<bool> {
        None
    }
}

impl SupervisorProviders for Seats {
    fn routable(&self) -> Vec<ProviderExecutionCandidate> {
        SEATS
            .iter()
            .map(|(name, model)| ProviderExecutionCandidate {
                name: (*name).to_owned(),
                default_model: (*model).to_owned(),
                ..ProviderExecutionCandidate::default()
            })
            .collect()
    }
    fn capabilities(&self, _: &str, _: Option<&str>) -> Option<ProviderCapabilities> {
        Some(ProviderCapabilities {
            tool_calling: true,
            ..ProviderCapabilities::default()
        })
    }
    fn by_name(&self, name: &str) -> Option<Provider> {
        Some(model(name))
    }
    fn allows(&self, _: &str) -> bool {
        true
    }
    fn on_chain(&self) -> Result<Provider, AppError> {
        Ok(model("alpha"))
    }
}

// ── the supervisor stage ───────────────────────────────────────────────────

struct Decomposer;

impl SupervisorDecomposer for Decomposer {
    fn should_decompose(&self, _: &JsString) -> bool {
        false
    }
    fn decompose_proactive(
        self: Rc<Self>,
        _: String,
        _: JsString,
        _: DecomposeOptions,
    ) -> Task<Result<GoalTree, AppError>> {
        sb_rt::start(async { Err(AppError::new("not asked")) })
    }
}

impl StageDecomposer for Decomposer {
    fn set_context(&self, _: DecompositionContext) {}
}

fn node(id: &str, task: &str) -> TaggedGoalNode {
    TaggedGoalNode {
        node: GoalNode {
            id: id.to_owned(),
            parent_id: None,
            task: task.into(),
            depends_on: Vec::new(),
            depth: 1.0,
            status: GoalStatus::Pending,
            result: None,
            error: None,
            created_at: 0.0,
            updated_at: 0.0,
            started_at: None,
            completed_at: None,
            retry_count: None,
            redecomposition_count: None,
            review_status: None,
            review_iterations: None,
        },
        capability_profile: CapabilityProfile {
            primary: vec![CapabilityTag::CodeGen],
            preference: Preference::Speed,
            confidence: 0.5,
            source: CapabilitySource::Heuristic,
        },
        time_budget_notice: None,
        assigned_provider: None,
        assigned_model: None,
    }
}

/// What the stage built the brain with.
fn supervisor(root: &str) -> SupervisorBrainOptions {
    let mut config = stage::config(root, &[]);
    config.supervisor.enabled = true;
    config.supervisor.triage_provider = "alpha".to_owned();
    config.streaming_enabled = false;
    let held: Rc<RefCell<Option<SupervisorBrainOptions>>> = Rc::default();
    let kept = held.clone();
    let deps = SupervisorStageDeps {
        create_supervisor_brain: Some(Box::new(move |options| {
            let brain = SupervisorBrainOptions {
                config: options.config.clone(),
                decomposer: options.decomposer.clone(),
                capability_matcher: options.capability_matcher.clone(),
                provider_assigner: options.provider_assigner.clone(),
                event_emitter: None,
                verify_node: None,
                goal_storage: None,
            };
            *kept.borrow_mut() = Some(options);
            Rc::new(SupervisorBrain::new(brain))
        })),
        ..SupervisorStageDeps::default()
    };
    initialize_supervisor_stage(
        SupervisorStageParams {
            config: Rc::new(config),
            logger: stage::logger(root),
            provider_manager: Rc::new(Seats),
            goal_decomposer: Some(Rc::new(Decomposer)),
            goal_storage: None,
            get_framework_knowledge: None,
            get_project_inventory: None,
            on_degraded: None,
            health: ProviderHealthRegistry::new(Default::default(), Default::default()),
        },
        &deps,
    );
    held.borrow_mut().take().unwrap()
}

fn run_of(task: &str) -> NodeRun {
    NodeRun {
        task_run_id: Some(task.to_owned()),
        chat_id: "chat-1".to_owned(),
    }
}

#[test]
fn asks_for_each_node_of_a_run_trying_a_newcomer_only_on_every_fifth_unflagged_one() {
    let installed = install(Some(("gamma", "g-1")));
    let dir = TempDir::new().unwrap();
    let nodes: Vec<TaggedGoalNode> = (0..5)
        .map(|i| {
            node(
                &format!("n{i}"),
                &format!("Create the lantern counter part {i}"),
            )
        })
        .chain((0..6).map(|i| {
            node(
                &format!("c{i}"),
                &format!("Create the critical lantern counter part {i}"),
            )
        }))
        .collect();

    let assigned = supervisor(&resolved(&dir))
        .provider_assigner
        .assign_nodes(&nodes, 1.0, Some(&run_of("task-1")))
        .unwrap();

    assert_eq!(assigned.len(), 11);
    assert!(assigned.iter().all(|entry| {
        entry.assigned_provider.as_deref() == Some("gamma")
            && entry.assigned_model.as_deref() == Some("g-1")
    }));
    let trials: Vec<bool> = installed.chooser.kinds().iter().map(|k| k.1).collect();
    let mut expected = vec![false; 11];
    expected[4] = true;
    assert_eq!(trials, expected);
    let assignment = assignment_of("task-1:n4").unwrap();
    assert!(assignment.assigned);
    assert_eq!(
        (
            assignment.pick.seat.as_str(),
            assignment.pick.model.as_str()
        ),
        ("gamma", "g-1")
    );
    assert_eq!(assignment.baseline.model, "a-1");
}

#[test]
fn asks_for_a_reviewing_node_as_an_unmeasured_role_never_as_a_trial() {
    let installed = install(None);
    let dir = TempDir::new().unwrap();
    supervisor(&resolved(&dir))
        .provider_assigner
        .assign_nodes(
            &[node("r1", "Review the lantern counter code")],
            1.0,
            Some(&run_of("task-3")),
        )
        .unwrap();
    assert_eq!(
        installed.chooser.asked(),
        [(WorkloadType::Review, ChoiceRole::Unmeasured, false, false)]
    );
}

#[test]
fn assigns_as_before_when_the_chooser_names_nothing() {
    let _installed = install(None);
    let dir = TempDir::new().unwrap();
    let nodes = [node("n1", "Create the lantern counter")];
    let assigner = supervisor(&resolved(&dir)).provider_assigner;
    assert_eq!(
        assigner
            .assign_nodes(&nodes, 1.0, Some(&run_of("task-2")))
            .unwrap(),
        assigner.assign_nodes(&nodes, 1.0, None).unwrap()
    );
    assert!(assignment_of("task-2:n1").is_none());
}

#[test]
fn asks_for_the_verifier() {
    let installed = install(None);
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let chooser = installed.chooser.clone();
    run(async move {
        let verify = supervisor(&root).verify_node.unwrap();
        verify(
            NodeResult {
                node_id: "n1".to_owned(),
                status: NodeStatus::Ok,
                output: "done".into(),
                blocked_reason: None,
                artifacts: Vec::new(),
                tool_results: Vec::new(),
                provider: "alpha".to_owned(),
                model: "a-1".to_owned(),
                cost: 0.0,
                duration: 0.0,
                terminal_key: None,
                infrastructure_fault: None,
            },
            SupervisorContext {
                envelope: WorkerExecutionEnvelope {
                    chat_id: "chat-1".to_owned(),
                    ..WorkerExecutionEnvelope::default()
                },
                signal: None,
                planning_prompt: None,
                goal_tree: None,
                on_goal_decomposed: None,
                on_planning_usage: None,
                report_update: None,
                on_liveness: None,
                run_budget: None,
                node_budget: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            chooser.asked(),
            [(WorkloadType::Review, ChoiceRole::Unmeasured, false, false)]
        );
    });
}

// ── the task runtime stage ─────────────────────────────────────────────────

#[test]
fn asks_for_the_planner_the_style_analysis_the_vision_seat_and_the_writer_none_of_them_a_trial() {
    let installed = install(None);
    let chooser = installed.chooser.clone();
    run(async move {
        let booted = stage::boot(stage::Boot {
            streaming_off: true,
            ..stage::Boot::default()
        })
        .await;
        {
            let built = booted.built();
            say(&built.planner.wired_provider().unwrap()).await;
            say(&built.style_analysis.wired_provider().unwrap()).await;
            say(built.vision_provider.as_ref().unwrap()).await;
            built
                .acceptance_author
                .pick_writer(&["a-1".to_owned()])
                .unwrap();
        }
        assert_eq!(
            chooser.asked(),
            [
                (WorkloadType::Planning, ChoiceRole::Worker, false, false),
                (WorkloadType::Analysis, ChoiceRole::Worker, false, false),
                (WorkloadType::Analysis, ChoiceRole::Worker, false, true),
                (WorkloadType::Review, ChoiceRole::Unmeasured, false, false),
            ]
        );
        booted.close().await;
    });
}

struct Dialect;

impl SessionMemory for Dialect {
    fn agent_db_stores(&self) -> Option<AgentDbStores> {
        let db = sb_sqlite::Db::spawn().unwrap();
        let handle = db.open(":memory:").unwrap();
        let store =
            sb_memory::memory::unified::task_execution_store::TaskExecutionStore::new(db, handle)
                .unwrap();
        Some((None, Some(Rc::new(store))))
    }
}

#[test]
fn asks_for_the_session_summarizer() {
    let installed = install(None);
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let chooser = installed.chooser.clone();
    run(async move {
        let held: Rc<RefCell<Option<Provider>>> = Rc::default();
        let kept = held.clone();
        let deps = SessionRuntimeStageDeps {
            create_session_summarizer: Some(Box::new(move |given, store| {
                *kept.borrow_mut() = Some(given.clone());
                Rc::new(
                    sb_memory::memory::unified::session_summarizer::SessionSummarizer::new(
                        given, store,
                    ),
                )
            })),
            ..SessionRuntimeStageDeps::default()
        };
        initialize_session_runtime_stage(
            SessionRuntimeParams {
                config: Rc::new(stage::config(&root, &[])),
                logger: stage::logger(&root),
                memory_manager: Some(Rc::new(Dialect)),
                providers: Rc::new(Seats),
                env: [("STRADA_HOME".to_owned(), format!("{root}/strada-home"))]
                    .into_iter()
                    .collect(),
                module_dir: format!("{root}/dist/core"),
            },
            &deps,
        )
        .await
        .unwrap();
        let held = held.borrow_mut().take().unwrap();
        say(&held).await;
        assert_eq!(chooser.kinds(), [(WorkloadType::Analysis, false)]);
    });
}

// ── the goal context stage ─────────────────────────────────────────────────

#[test]
fn asks_for_the_decomposer_s_planning_model() {
    let installed = install(None);
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let chooser = installed.chooser.clone();
    run(async move {
        let held: Rc<RefCell<Option<Provider>>> = Rc::default();
        let kept = held.clone();
        let db = sb_sqlite::Db::spawn().unwrap();
        let env = Rc::new(sb_log::runtime_paths::Env::default());
        let health = ProviderHealthRegistry::new(Default::default(), Default::default());
        let (inner_health, inner_env) = (health.clone(), env.clone());
        let deps = GoalContextStageDeps {
            create_goal_decomposer: Some(Box::new(move |given, max_depth| {
                *kept.borrow_mut() = Some(given.clone());
                Ok(sb_goals::goals::decompose::decomposer::GoalDecomposer::new(
                    Some(given),
                    inner_health.clone(),
                    inner_env.clone(),
                    sb_goals::goals::decompose::decomposer::DecomposerSettings {
                        max_depth,
                        ..Default::default()
                    },
                ))
            })),
            detect_interrupted_trees: Some(Box::new(|_| Ok(Vec::new()))),
            ..GoalContextStageDeps::default()
        };
        let mut config = stage::config(&root, &[]);
        config.memory.db_path = root.clone();
        initialize_goal_context_stage(
            GoalContextParams {
                config: Rc::new(config),
                logger: stage::logger(&root),
                providers: Rc::new(Seats),
                identity_manager: None,
                db,
                health,
                env,
            },
            &deps,
        )
        .unwrap();
        let held = held.borrow_mut().take().unwrap();
        say(&held).await;
        assert_eq!(chooser.kinds(), [(WorkloadType::Planning, false)]);
    });
}

// ── the tool chain and dashboard stages ────────────────────────────────────

/// A registry and a host no chain ever reaches.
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
fn ask_for_the_chain_synthesizer() {
    let installed = install(None);
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let chooser = installed.chooser.clone();
    run(async move {
        let storage = sb_learning::learning::storage::learning_storage::LearningStorage::new(
            sb_sqlite::Db::spawn().unwrap(),
            format!("{root}/learning.db"),
        );
        storage.initialize().unwrap();
        let mut config = stage::config(&root, &[]);
        config.tool_chain.enabled = true;
        config.tool_chain.max_age_days = 30.0;
        let held: Rc<RefCell<Option<Rc<_>>>> = Rc::default();
        let kept = held.clone();
        let chain_config = config.tool_chain.clone();
        let bus = sb_rt::Bus::new(|_| {}, sb_rt::date_now);
        let events = bus.clone();
        let deps = ToolChainStageDeps {
            create_chain_synthesizer: Some(Box::new(move |storage| {
                let synthesizer = Rc::new(
                    sb_learning::learning::chains::chain_synthesizer::ChainSynthesizer::new(
                        Rc::new(storage),
                        Rc::new(NoTools),
                        Rc::new(events.clone()),
                        chain_config.clone(),
                    ),
                );
                *kept.borrow_mut() = Some(synthesizer.clone());
                synthesizer
            })),
            ..ToolChainStageDeps::default()
        };
        let result = initialize_tool_chain_stage(
            ToolChainParams {
                config: Rc::new(config),
                logger: stage::logger(&root),
                learning_storage: Some(storage),
                learning_event_bus: Some(bus),
                learning_queue: None,
                learning_pipeline: None,
                tool_registry: Rc::new(NoTools),
                provider_manager: Rc::new(Seats),
                orchestrator: Rc::new(NoTools),
            },
            &deps,
        )
        .await;
        assert!(result.chain_manager.is_some());
        let held = held.borrow_mut().take().unwrap().wired_provider().unwrap();
        say(&held).await;
        assert_eq!(chooser.kinds(), [(WorkloadType::Analysis, false)]);
    });
}

// ── the memory consolidation stage ─────────────────────────────────────────

struct Memory(sb_memory::memory::unified::agentdb_memory::AgentDbMemory);

impl ConsolidationMemory for Memory {
    fn consolidation_internals(
        &self,
    ) -> Option<sb_memory::memory::unified::agentdb_memory::ConsolidationInternals> {
        Some(self.0.get_consolidation_internals())
    }
}

struct Loop;

impl ConsolidationLoop for Loop {
    fn set_consolidation_engine(
        &self,
        _: Rc<dyn sb_daemon::daemon::heartbeat_loop::ConsolidationEngine>,
        _: f64,
    ) {
    }
}

/// The summarizer the stage gives the engine, asked once under `env`.
fn summarize(
    env: Vec<(String, String)>,
    chooser: Rc<Chooser>,
    expected: &'static [(WorkloadType, bool)],
) {
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    run(async move {
        let providers = providers::providers(&root, &["kimi"]);
        let mut memory_config = default_memory_config();
        memory_config.db_path = format!("{root}/agentdb");
        memory_config.dimensions = 4.0;
        memory_config.quantization_type = QuantizationType::None;
        memory_config.enable_auto_tiering = false;
        let memory = AgentDbMemory::new(memory_config, sb_sqlite::Db::spawn().unwrap());
        memory.initialize().await.unwrap();
        let mut config = agents::agents_config(&root);
        config.memory.consolidation.enabled = true;
        config.memory.consolidation.model_tier = "cheap".to_owned();
        // The original's configuration names no tier map.
        config.delegation.tiers = Vec::new();
        let storage = agents::daemon_storage(&root);
        let daemon_context = agents::daemon_context(&storage, &config);
        let seen: Rc<RefCell<Option<_>>> = Rc::default();
        let kept = seen.clone();
        let deps = MemoryConsolidationStageDeps {
            create_memory_consolidation_engine: Some(Box::new(move |options| {
                *kept.borrow_mut() = Some(options);
                Err::<Rc<dyn StageConsolidation>, _>(AppError::new("only its options are read"))
            })),
        };
        initialize_memory_consolidation_stage(
            MemoryConsolidationParams {
                config: Rc::new(config),
                logger: stage::logger(&root),
                memory_manager: Some(Rc::new(Memory(memory))),
                db: sb_sqlite::Db::spawn().unwrap(),
                cached_embedding_provider: None,
                provider_manager: providers.manager.clone(),
                learning_event_bus: None,
                heartbeat_loop: Rc::new(Loop),
                daemon_context,
                tier_router: None,
                on_degraded: None,
                env: env.into_iter().collect(),
            },
            &deps,
        )
        .await;
        let summarizer = seen.borrow_mut().take().unwrap().summarize_with_llm;
        let summary = summarizer(vec!["a".into(), "b".into()]).await.unwrap();
        assert_eq!(summary.summary, JsString::from("done"));
        assert_eq!(chooser.kinds(), expected);
    });
}

#[test]
fn asks_for_the_summarizer() {
    let installed = install(None);
    summarize(
        Vec::new(),
        installed.chooser.clone(),
        &[(WorkloadType::Analysis, false)],
    );
}

#[test]
fn leaves_a_tier_set_in_the_environment_as_it_is() {
    let installed = install(None);
    summarize(
        vec![(
            "DELEGATION_TIER_CHEAP".to_owned(),
            "kimi:invented-1".to_owned(),
        )],
        installed.chooser.clone(),
        &[],
    );
}

// ── the dashboard stage ────────────────────────────────────────────────────

struct NoHost;

impl sb_proc::host::Host for NoHost {
    fn platform(&self) -> String {
        "linux".to_owned()
    }
    fn env(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn exec_path(&self) -> String {
        String::new()
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
    fn now(&self) -> f64 {
        sb_rt::date_now()
    }
    fn spawn(
        &self,
        _: sb_proc::host::SpawnSpec,
        _: sb_proc::host::Listener,
    ) -> Result<Rc<dyn sb_proc::host::Child>, sb_proc::host::ProcError> {
        Err(sb_proc::host::ProcError::Type(
            "no program is started in a test".to_owned(),
        ))
    }
    fn kill(&self, _: f64, _: &str) -> bool {
        false
    }
}

struct NoFetch;

impl sb_extensions::skills::skill_registry_client::RegistryFetch for NoFetch {
    fn fetch(
        &self,
        _: &str,
        _: f64,
    ) -> Task<Result<sb_extensions::skills::skill_registry_client::FetchResponse, String>> {
        sb_rt::start(async { Err("no registry in a test".to_owned()) })
    }
}

struct Cli;

#[async_trait::async_trait(?Send)]
impl IChannelSender for Cli {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        _: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        Ok(())
    }
}

impl Channel for Cli {}

#[test]
fn ask_for_the_dashboard_s_model() {
    let installed = install(None);
    let dir = TempDir::new().unwrap();
    let root = resolved(&dir);
    let chooser = installed.chooser.clone();
    run(async move {
        let providers = providers::providers(&root, &["kimi"]);
        let db = sb_sqlite::Db::spawn().unwrap();
        let dashboard = Rc::new(
            DashboardServer::new(DashboardServerOptions {
                port: 0,
                metrics: Rc::new(MetricsCollector::new()),
                get_memory_stats: Rc::new(|| Ok(None)),
                trusted_browser_ports: Vec::new(),
                bind_host: Some("127.0.0.1".to_owned()),
                allowed_hosts: Some(Vec::new()),
                operator_credential_file: Some(format!("{root}/operator.json")),
                dashboard_token: None,
                env: Rc::new(sb_log::runtime_paths::Env::default()),
                machine: Machine {
                    world: World {
                        env: ProcessEnv::from_entries(vec![(
                            "STRADA_HOME".to_owned(),
                            format!("{root}/home"),
                        )]),
                        host: Rc::new(NoHost),
                        db: db.clone(),
                    },
                    registry_fetch: Rc::new(NoFetch),
                },
            })
            .unwrap(),
        );
        let tasks = Rc::new(TaskStorage::new(db, format!("{root}/tasks.db")));
        let task_manager = TaskManager::new(tasks, Rc::new(agents::Enqueued::default()), None);
        let channel: Rc<dyn OrchestratorChannel> = Rc::new(Cli);
        let manager: Rc<dyn EngineProviderManager> = providers.manager.clone();
        let mut options = OrchestratorOptions::new(
            manager,
            Vec::new(),
            channel,
            format!("{root}/project"),
            providers.health.clone(),
        );
        options.read_only = true;
        register_dashboard_post_boot_stage(
            DashboardPostBootParams {
                dashboard: Some(dashboard.clone()),
                agent_manager: None,
                agent_budget_tracker: None,
                daemon_context: None,
                tool_registry: w10_boot3_support::tool_registry(),
                task_manager,
                orchestrator: Orchestrator::new(options).unwrap(),
                soul_loader: SoulLoader::new(&root, Default::default()),
                config: Rc::new(stage::config(&root, &[])),
                provider_manager: providers.manager.clone(),
                user_profile_store: None,
                embedding_status: Rc::new(RefCell::new(BootstrapEmbeddingStatus {
                    state: EmbeddingState::Disabled,
                    rag_enabled: false,
                    configured_provider: "auto".to_owned(),
                    configured_model: None,
                    configured_dimensions: None,
                    resolved_provider_name: None,
                    resolution_source: None,
                    active_dimensions: None,
                    verified: false,
                    using_hash_fallback: false,
                    notice: None,
                })),
                strada_deps: StradaDepsStatus::default(),
                boot_report: BootReport {
                    generated_at: String::new(),
                    channel_type: "cli".to_owned(),
                    stages: Vec::new(),
                    capabilities: Vec::new(),
                    golden_path: GoldenPath {
                        channels: Vec::new(),
                        recommended_preset: "balanced",
                        protected_workflows: Vec::new(),
                    },
                    startup_notices: Vec::new(),
                },
                provider_router: None,
            },
            &DashboardPostBootStageDeps::default(),
        )
        .unwrap();
        say(&dashboard.wired_llm_provider().unwrap()).await;
        assert_eq!(chooser.kinds(), [(WorkloadType::Analysis, false)]);
    });
}
