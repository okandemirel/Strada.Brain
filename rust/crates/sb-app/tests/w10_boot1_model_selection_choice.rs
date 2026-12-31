//! `src/core/model-selection-choice.test.ts`: model selection as production wires it, the roster
//! and the chooser from `start_model_selection`, the real manager, router, orchestrator and
//! engine run. Only `fetch` is faked.

#![allow(clippy::unwrap_used)]

#[path = "w10_boot1b_support/engine.rs"]
mod engine;
#[path = "w10_boot1b_support/delegation.rs"]
mod w10_boot1b_delegation;
mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use engine::{Deps, classifier};
use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorChannel, OrchestratorOptions,
};
use sb_app::core::model_selection_boot::{
    ModelSelection, ModelSelectionParams, SelectionCatalog, SelectionServed, start_model_selection,
};
use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agent_core::routing::routing_types::{TaskClassification, TaskType};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ServedModel, UserContent, UserMessage,
};
use sb_contracts::agents::supervisor::supervisor_types::{WorkerRunMode, WorkerRunStatus};
use sb_contracts::channels::channel_core_interface::{
    IChannelCore, IChannelReceiver, IChannelSender, MessageHandler, SendMarkdownOptions,
};
use sb_contracts::channels::channel_interface::{Channel, IChannelAdapter};
use sb_contracts::tasks::types::Task;
use sb_contracts::traits::{TaskControl, TaskControlSubmitOptions};
use sb_daemon::agent_core::agent_core::{AgentCore, AgentCoreParts};
use sb_daemon::agent_core::agent_core_types::{
    BudgetRefUsage, BudgetTrackerRef, PartialAgentCoreConfig,
};
use sb_daemon::agent_core::observation_engine::ObservationEngine;
use sb_daemon::agent_core::observation_types::{
    AgentObservation, ObservationOptions, ObservationSource, Observer, create_observation,
};
use sb_daemon::agent_core::priority_scorer::PriorityScorer;
use sb_engine::agent_core::engine::engine_deps::ToolExecutionMode;
use sb_engine::agent_core::engine::review::{
    ReviewShellOptions, review_shell_command_with_provider,
};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_engine::agent_core::runner::agent_runner::to_worker_run_result;
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_js::JsString;
use sb_js::json::Object;
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ProviderRouterOptions};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown as NetThrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_registry::{
    ChainOverrides, ProviderCredential, build_provider_chain,
};
use sb_providers::agents::providers::selection::conversation_hold::{
    SelectionRun, with_selection_conversation,
};
use sb_providers::agents::providers::selection::model_roster::{
    ModelRosterStore, ProbeVerdict, VerdictRow,
};
use sb_providers::agents::providers::selection::probe_scheduler::ServedCatalog;
use sb_providers::agents::providers::selection::probe_seats::probe_seats;
use sb_rt::{AbortController, AbortSignal, Thrown, date_now, start};
use sb_security::security::browser_security::FetchBody;
use sb_sqlite::Db;
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::strategy::{
    build_supervisor_execution_strategy, get_pinned_tool_turn_assignment,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    ProviderRouting, RoutedProvider, RoutingProviders, RoutingRequest, SupervisorExecutionStrategy,
    SupervisorRoutingContext,
};
use w10_boot1b_support::{TempDir, config, global_logger, provider_deps, run, within};

const SEATS: [&str; 2] = ["kimi", "qwen"];
const NEWCOMER: &str = "qwen-newcomer";
const KINDS: [&str; 6] = [
    "planning",
    "implementation",
    "review",
    "analysis",
    "coordination",
    "debugging",
];

fn credentials() -> Vec<(String, ProviderCredential)> {
    SEATS
        .iter()
        .map(|seat| {
            let key = ["sk-", "choice-", seat].concat();
            let credential = ProviderCredential {
                api_key: Some(key),
                ..ProviderCredential::default()
            };
            ((*seat).to_owned(), credential)
        })
        .collect()
}

// ── the faked fetch ────────────────────────────────────────────────────────

#[derive(Default)]
struct Wire {
    asked: RefCell<Vec<String>>,
    refuse_newcomer: Cell<bool>,
}

struct Chunks(RefCell<VecDeque<Vec<u8>>>);

impl BodyStream for Chunks {
    fn read(&self) -> sb_rt::Task<Result<Option<Vec<u8>>, NetThrown>> {
        let next = self.0.borrow_mut().pop_front();
        start(async move { Ok(next) })
    }
    fn cancel(&self) -> sb_rt::Task<Result<(), NetThrown>> {
        self.0.borrow_mut().clear();
        start(async { Ok(()) })
    }
}

fn reply(status: f64, content_type: &str, body: String) -> Response {
    let mut headers = Headers::new();
    headers.push("content-type".to_owned(), content_type.to_owned());
    let stream = Chunks(RefCell::new(VecDeque::from([body.into_bytes()])));
    Response::new(status, headers, Some(Rc::new(stream)))
}

fn sse() -> String {
    let chunk = |rest: &str| {
        format!(
            r#"data: {{"id":"c","object":"chat.completion.chunk","created":1,"model":"m",{rest}}}"#
        ) + "\n\n"
    };
    chunk(
        r#""choices":[{"index":0,"delta":{"role":"assistant","content":"done"},"finish_reason":null}]"#,
    ) + &chunk(r#""choices":[{"index":0,"delta":{},"finish_reason":"stop"}]"#)
        + &chunk(
            r#""choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}"#,
        )
        + "data: [DONE]\n\n"
}

impl Fetch for Wire {
    fn fetch(&self, _url: &str, init: RequestInit) -> sb_rt::Task<Result<Response, NetThrown>> {
        let text = match &init.body {
            Some(FetchBody::Text(text)) => text.clone(),
            _ => "{}".to_owned(),
        };
        let body = sb_js::json::parse(&text).unwrap();
        let body = body.as_object().unwrap();
        let model = match body.get("model") {
            Some(sb_js::json::Value::String(model)) => model.to_string_lossy(),
            _ => String::new(),
        };
        let streamed = matches!(body.get("stream"), Some(sb_js::json::Value::Bool(true)));
        self.asked.borrow_mut().push(model.clone());
        let response = if self.refuse_newcomer.get() && model == NEWCOMER {
            reply(
                403.0,
                "application/json",
                r#"{"error":{"message":"usage quota exceeded"}}"#.to_owned(),
            )
        } else if streamed {
            reply(200.0, "text/event-stream", sse())
        } else {
            reply(
                200.0,
                "application/json",
                concat!(
                    r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"done"},"#,
                    r#""finish_reason":"stop"}],"#,
                    r#""usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}"#
                )
                .to_owned(),
            )
        };
        start(async move { Ok(response) })
    }
}

// ── the harness ────────────────────────────────────────────────────────────

struct Catalog {
    configured: Vec<(String, String)>,
    newcomer: bool,
}

impl ServedCatalog for Catalog {
    fn get_provider_models(&self, seat: &str) -> Vec<ServedModel> {
        let served = |id: &str| ServedModel {
            id: id.to_owned(),
            r#type: None,
            created_at: None,
            context_window: None,
            max_output: None,
            status: None,
        };
        let mut models = vec![served(&configured_of(&self.configured, seat))];
        if self.newcomer && seat == "qwen" {
            models.push(served(NEWCOMER));
        }
        models
    }
    fn on_refresh(&self, _: Rc<dyn Fn()>) -> Box<dyn Fn()> {
        Box::new(|| {})
    }
}

impl SelectionCatalog for Catalog {
    fn refresh_seat(self: Rc<Self>, _: String) {}
}

fn configured_of(configured: &[(String, String)], seat: &str) -> String {
    let found = configured.iter().find(|(name, _)| name == seat);
    found.map(|(_, model)| model.clone()).unwrap()
}

#[derive(Clone, Copy, Default)]
struct Given {
    newcomer: bool,
    unmeasured: bool,
}

const NEW: Given = Given {
    newcomer: true,
    unmeasured: false,
};

struct World {
    dir: TempDir,
    manager: Rc<ProviderManager>,
    router: Rc<ProviderRouter>,
    health: ProviderHealthRegistry,
    wire: Rc<Wire>,
    deps: ProviderDeps,
    configured: Vec<(String, String)>,
    selection: ModelSelection,
}

impl Drop for World {
    fn drop(&mut self) {
        self.selection.stop();
        self.manager.shutdown();
    }
}

fn roster(dir: &TempDir) -> ModelRosterStore {
    ModelRosterStore::new(Db::spawn().unwrap(), &dir.join("model-roster.db")).unwrap()
}

fn verdict(roster: &ModelRosterStore, seat: &str, model: &str, kind: &str, run: String, ok: bool) {
    judged_at(roster, seat, model, kind, run, ok, date_now());
}

fn judged_at(
    roster: &ModelRosterStore,
    seat: &str,
    model: &str,
    kind: &str,
    run: String,
    success: bool,
    at: f64,
) {
    let row = VerdictRow {
        seat: seat.to_owned(),
        model: model.to_owned(),
        kind: kind.to_owned(),
        run,
        success,
        at,
    };
    roster.record_verdict(&row, 0.0).unwrap();
}

fn harness(mode: ModelSelectionMode, given: Given) -> World {
    let logger = global_logger();
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.join("project/Assets")).unwrap();
    let wire = Rc::new(Wire::default());
    let deps = provider_deps(wire.clone());
    let health = ProviderHealthRegistry::new(Default::default(), Default::default());
    let seats: Vec<String> = SEATS.iter().map(|s| (*s).to_owned()).collect();
    let chain = build_provider_chain(
        &seats,
        &credentials(),
        ChainOverrides::default(),
        &deps,
        &health,
    )
    .unwrap();
    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: chain,
            credentials: credentials(),
            model_overrides: None,
            preferences_db_path: Some(dir.join("prefs")),
            default_provider_order: seats,
            ollama_base_url: None,
            base_url_overrides: None,
            provider_response_timeout_ms: None,
            chain_is_exhaustive: false,
        },
        ProviderManagerDeps {
            db: Db::spawn().unwrap(),
            providers: deps.clone(),
            health: health.clone(),
        },
    )
    .unwrap();
    let router = Rc::new(ProviderRouter::new(
        manager.clone(),
        sb_contracts::agent_core::routing::routing_types::RoutingPreset::Performance,
        ProviderRouterOptions {
            provider_health: Some(Rc::new(health.clone())),
            ..ProviderRouterOptions::default()
        },
    ));
    let configured: Vec<(String, String)> = manager
        .list_available()
        .into_iter()
        .map(|entry| (entry.name, entry.default_model))
        .collect();

    if given.newcomer {
        let roster = roster(&dir);
        let models = [configured_of(&configured, "qwen"), NEWCOMER.to_owned()];
        roster.sync("qwen", &models, date_now()).unwrap();
        let passed = ProbeVerdict::Passed {
            response_format: None,
        };
        roster
            .record("qwen", NEWCOMER, &passed, date_now())
            .unwrap();
        for kind in KINDS.iter().filter(|_| !given.unmeasured) {
            for run in 0..10 {
                verdict(&roster, "qwen", NEWCOMER, kind, format!("seed-{run}"), true);
            }
        }
        roster.close();
    }

    let mut c = config(&[]);
    c.model_selection.mode = mode;
    c.model_selection.pins.clear();
    c.model_selection.exclude.clear();
    c.model_selection.probes_per_day = 0.0;
    c.model_intelligence.db_path = dir.join("mi.db");
    let selection = start_model_selection(ModelSelectionParams {
        config: Rc::new(c),
        served: Some(SelectionServed {
            catalog: Rc::new(Catalog {
                configured: configured.clone(),
                newcomer: given.newcomer,
            }),
            seats: probe_seats(manager.clone(), credentials(), Vec::new(), deps.clone()),
        }),
        budget: None,
        price: Some(Rc::new(|_, _| {
            Some(sb_values::common::cost_model::ModelRates {
                input: 1.0,
                output: 1.0,
            })
        })),
        logger,
        router: Some(router.clone()),
        db: Db::spawn().unwrap(),
        health: health.clone(),
    })
    .expect("wired");

    World {
        dir,
        manager,
        router,
        health,
        wire,
        deps,
        configured,
        selection,
    }
}

// ── the orchestrator ───────────────────────────────────────────────────────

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

fn orchestrator_for(world: &World) -> Rc<Orchestrator> {
    let providers: Rc<dyn EngineProviderManager> = world.manager.clone();
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Cli);
    let mut options = OrchestratorOptions::new(
        providers,
        Vec::new(),
        channel,
        world.dir.join("project"),
        world.health.clone(),
    );
    options.provider_router = Some(world.router.clone());
    options.read_only = true;
    options.require_confirmation = false;
    Orchestrator::new(options).unwrap()
}

struct Io(RunnerMode, AbortController);

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        self.0
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &JsString, _: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.1.signal().clone()
    }
}

/// One message of a chat (or a supervisor node), on the engine route the background executor
/// takes. Returns the models asked.
async fn message_in(
    world: &World,
    orchestrator: &Rc<Orchestrator>,
    chat_id: &str,
    mode: RunnerMode,
) -> Vec<String> {
    world.wire.asked.borrow_mut().clear();
    let runner = select_agent_runner(&EngineShell(orchestrator.clone()), mode).unwrap();
    let worker_mode = match mode {
        RunnerMode::Worker => WorkerRunMode::Background,
        _ => WorkerRunMode::Delegated,
    };
    let request = AgentRunRequest {
        prompt: "Run the model check and reply.".into(),
        chat_id: chat_id.to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        user_id: None,
        instinct_owner: None,
        task_run_id: None,
        attachments: None,
        user_content: None,
        assigned_provider: None,
        assigned_model: None,
        parent_metric_id: None,
        workspace_lease: None,
        workspace_lease_retained: None,
        workspace_policy: None,
        supervisor_mode: None,
        goal_context: None,
        monitor_scope: None,
        worker_mode: Some(worker_mode),
        on_usage: None,
        interactive_session: None,
        max_epochs: None,
        parent_clock_view: None,
        child_budget: None,
    };
    let io = Rc::new(Io(mode, AbortController::new()));
    let result = within("the run", async move { runner.run(request, io).await })
        .await
        .unwrap();
    assert_eq!(
        to_worker_run_result(&result).status,
        WorkerRunStatus::Completed
    );
    world.wire.asked.borrow().clone()
}

async fn message(world: &World, orchestrator: &Rc<Orchestrator>, chat_id: &str) -> Vec<String> {
    message_in(world, orchestrator, chat_id, RunnerMode::Worker).await
}

fn has_newcomer(asked: &[String]) -> bool {
    asked.iter().any(|model| model == NEWCOMER)
}

/// Thirty newer verdicts on the newcomer, written beside the running selection as another
/// process would.
fn judge(world: &World, success: bool, ahead: f64) {
    let roster = roster(&world.dir);
    for kind in KINDS {
        for run in 0..30 {
            judged_at(
                &roster,
                "qwen",
                NEWCOMER,
                kind,
                format!("{success}-{run}"),
                success,
                date_now() + ahead,
            );
        }
    }
    roster.close();
}

// ── a substituted model, from boot to the wire ─────────────────────────────

#[test]
fn a_substituted_model_from_boot_to_the_wire_is_asked_for_the_turn_kept_for_the_chat_and_left_for_good_after_it_fails()
 {
    run(async {
        // Before boot, so that the two hours below can be passed.
        sb_rt::use_virtual_time();
        let world = harness(ModelSelectionMode::Auto, NEW);
        let orchestrator = orchestrator_for(&world);

        assert!(has_newcomer(&message(&world, &orchestrator, "owner").await));
        assert!(
            world
                .router
                .get_recent_decisions(20.0, None)
                .iter()
                .any(|decision| decision.model.as_deref() == Some(NEWCOMER))
        );

        // Measured weak meanwhile: a new chat no longer gets it, this one keeps it.
        judge(&world, false, 60_000.0);
        assert!(has_newcomer(&message(&world, &orchestrator, "owner").await));
        assert!(!has_newcomer(
            &message(&world, &orchestrator, "stranger").await
        ));
        judge(&world, true, 120_000.0);

        world.wire.refuse_newcomer.set(true);
        let failing = message(&world, &orchestrator, "owner").await;
        assert_eq!(failing[0], NEWCOMER);
        assert!(failing.len() > 1);
        assert!(world.health.is_available("qwen"));

        world.wire.refuse_newcomer.set(false);
        assert!(!has_newcomer(
            &message(&world, &orchestrator, "owner").await
        ));
        // Benched in the roster, so another chat does not get it either.
        assert!(!has_newcomer(
            &message(&world, &orchestrator, "guest").await
        ));
        // Once the bench is over another chat does; the one it failed still does not.
        sb_rt::pass_virtual_time(2 * 60 * 60 * 1000);
        assert!(!has_newcomer(
            &message(&world, &orchestrator, "owner").await
        ));
        assert!(has_newcomer(&message(&world, &orchestrator, "later").await));
    });
}

// ── the daemon's reasoning loop ────────────────────────────────────────────

#[async_trait::async_trait(?Send)]
impl IChannelCore for Cli {
    fn name(&self) -> String {
        "cli".to_owned()
    }
    async fn connect(&self) -> Result<(), AppError> {
        Ok(())
    }
    async fn disconnect(&self) -> Result<(), AppError> {
        Ok(())
    }
    fn is_healthy(&self) -> bool {
        true
    }
}

impl IChannelReceiver for Cli {
    fn on_message(&self, _: MessageHandler) {}
}

impl IChannelAdapter for Cli {}

struct NoTasks;

impl TaskControl for NoTasks {
    fn submit(
        &self,
        _: String,
        _: String,
        _: String,
        _: Option<TaskControlSubmitOptions>,
    ) -> Result<Task, AppError> {
        Err(AppError::new("nothing is submitted here"))
    }
    fn get_status(&self, _: String) -> Result<Option<Task>, AppError> {
        Ok(None)
    }
    fn list_active_tasks(&self, _: String) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn list_all_active_tasks(&self) -> Result<Vec<Task>, AppError> {
        Ok(Vec::new())
    }
    fn fail(&self, _: String, _: String) -> Result<(), AppError> {
        Ok(())
    }
}

struct Unspent;

impl BudgetTrackerRef for Unspent {
    fn get_usage(&self) -> Result<BudgetRefUsage, AppError> {
        Ok(BudgetRefUsage {
            used_usd: 0.0,
            limit_usd: Some(10.0),
            pct: 0.0,
        })
    }
}

struct RedBuild;

impl Observer for RedBuild {
    fn name(&self) -> &str {
        "build"
    }
    fn collect(&self) -> Result<Vec<AgentObservation>, AppError> {
        Ok(vec![create_observation(
            ObservationSource::Build,
            "The build is red",
            ObservationOptions {
                priority: Some(90.0),
                ..ObservationOptions::default()
            },
        )])
    }
}

#[test]
fn a_substituted_model_from_boot_to_the_wire_is_asked_by_the_daemon_s_own_reasoning_call_too() {
    run(async {
        let world = harness(ModelSelectionMode::Auto, NEW);
        let engine = Rc::new(ObservationEngine::new());
        engine.register(Rc::new(RedBuild));
        let core = AgentCore::new(AgentCoreParts {
            observation_engine: engine,
            priority_scorer: PriorityScorer::new(None),
            provider: world.manager.get_provider("owner").unwrap(),
            task_manager: Rc::new(NoTasks),
            channel: Rc::new(Cli),
            budget_tracker: Rc::new(Unspent),
            instinct_retriever: None,
            config: PartialAgentCoreConfig {
                min_observation_priority: Some(30.0),
                min_reasoning_interval_ms: Some(0.0),
                budget_floor_pct: Some(10.0),
            },
            provider_router: Some(world.router.clone()),
            provider_manager: Some(world.manager.clone()),
            health: world.health.clone(),
        });
        world.wire.asked.borrow_mut().clear();
        within("the tick", core.tick()).await;
        let asked = world.wire.asked.borrow().clone();
        assert_eq!(asked.first().map(String::as_str), Some(NEWCOMER));
    });
}

#[test]
fn a_substituted_model_from_boot_to_the_wire_is_not_substituted_inside_a_supervisor_node_s_own_turns_a_node_is_chosen_for_before_its_run()
 {
    run(async {
        let world = harness(ModelSelectionMode::Auto, NEW);
        let orchestrator = orchestrator_for(&world);

        let asked = message_in(&world, &orchestrator, "owner", RunnerMode::SupervisorNode).await;
        assert!(!has_newcomer(&asked));
    });
}

#[test]
fn a_substituted_model_from_boot_to_the_wire_is_never_a_trial_for_a_chat_message_however_many_there_are()
 {
    run(async {
        let unmeasured = Given {
            newcomer: true,
            unmeasured: true,
        };
        let world = harness(ModelSelectionMode::Auto, unmeasured);
        let orchestrator = orchestrator_for(&world);

        // A trial takes every fifth low-risk pick of a kind: ten messages would reach it twice.
        for chat in 0..10 {
            let asked = message(&world, &orchestrator, &format!("chat-{chat}")).await;
            assert!(!has_newcomer(&asked));
        }
    });
}

#[test]
fn a_substituted_model_from_boot_to_the_wire_is_never_asked_with_selection_off() {
    run(async {
        let world = harness(ModelSelectionMode::Off, NEW);
        let orchestrator = orchestrator_for(&world);

        assert!(!has_newcomer(
            &message(&world, &orchestrator, "owner").await
        ));
    });
}

// ── the other places that call a model ─────────────────────────────────────

#[test]
fn the_other_places_that_call_a_model_a_shell_review_goes_to_a_seat_with_a_long_strong_record() {
    run(async {
        let world = harness(ModelSelectionMode::Auto, NEW);
        let providers: Rc<dyn EngineProviderManager> = world.manager.clone();
        let deps = Rc::new(Deps::new(world.router.clone(), "run").providers(providers));
        let mut input = Object::new();
        input.insert("command", "ls");

        review_shell_command_with_provider(
            deps,
            "owner".to_owned(),
            "ls".to_owned(),
            ToolExecutionMode::Background,
            ReviewShellOptions {
                project_path: Some(world.dir.join("project")),
                ..ReviewShellOptions::default()
            },
            input,
        )
        .await
        .unwrap();

        assert_eq!(*world.wire.asked.borrow(), [NEWCOMER]);
    });
}

#[test]
fn the_other_places_that_call_a_model_the_grounded_planning_call_does_with_the_current_model_behind_it()
 {
    run(async {
        let world = harness(ModelSelectionMode::Auto, NEW);
        let orchestrator = orchestrator_for(&world);
        let planner = orchestrator
            .planning_provider_for_tests("owner")
            .unwrap()
            .expect("a planner");

        world.wire.refuse_newcomer.set(true);
        planner
            .chat(
                &"s".into(),
                vec![ConversationMessage::User(UserMessage {
                    content: UserContent::Text("plan".into()),
                })],
                Vec::new(),
                None,
            )
            .await
            .unwrap();

        assert_eq!(
            *world.wire.asked.borrow(),
            [
                NEWCOMER.to_owned(),
                configured_of(&world.configured, "kimi")
            ]
        );
    });
}

/// A router that answers as the case says.
struct ByPhase;

impl ProviderRouting for ByPhase {
    fn resolve(
        &self,
        _: TaskClassification,
        phase: Option<&str>,
        _: RoutingRequest<'_>,
    ) -> Result<RoutedProvider, AppError> {
        let provider = if phase == Some("reflecting") {
            "qwen"
        } else {
            "kimi"
        };
        Ok(RoutedProvider {
            provider: provider.to_owned(),
            reason: "routed".to_owned(),
            model: None,
            assignment_version: None,
        })
    }
}

fn strategy(
    manager: Rc<dyn RoutingProviders>,
    router: Rc<dyn ProviderRouting>,
    health: &ProviderHealthRegistry,
    kind: Option<TaskType>,
) -> SupervisorExecutionStrategy {
    let run = SelectionRun {
        chat_id: "owner".to_owned(),
        conversation_id: None,
        task_run_id: Some("run".to_owned()),
        delegated: None,
    };
    with_selection_conversation(run, || {
        let fallback = manager.get_provider("owner").unwrap();
        build_supervisor_execution_strategy(
            &SupervisorRoutingContext {
                provider_manager: manager.clone(),
                provider_router: Some(router),
                model_intelligence: None,
                metrics: None,
                rate_limiter: None,
                task_classifier: classifier(kind),
                health: health.clone(),
            },
            "check",
            "owner",
            &fallback,
            None,
        )
        .unwrap()
    })
}

fn strategy_for(world: &World, kind: Option<TaskType>) -> SupervisorExecutionStrategy {
    strategy(
        world.manager.clone(),
        world.router.clone(),
        &world.health,
        kind,
    )
}

#[test]
fn the_other_places_that_call_a_model_a_tool_turn_kept_on_the_same_provider_stays_marked_as_substituted()
 {
    run(async {
        let world = harness(ModelSelectionMode::Auto, NEW);
        let strategy = strategy_for(&world, None);

        let next = get_pinned_tool_turn_assignment(
            &strategy,
            AgentPhase::Executing,
            Some(&strategy.executor),
        );

        let pick = &strategy.executor.substitution.as_ref().unwrap().pick;
        assert_eq!(
            (pick.seat.as_str(), pick.model.as_str(), pick.newcomer),
            ("qwen", NEWCOMER, true)
        );
        assert_eq!(next.substitution, strategy.executor.substitution);
    });
}

#[test]
fn the_other_places_that_call_a_model_a_substitute_that_is_also_the_routed_reviewer_does_not_review_its_own_work()
 {
    run(async {
        let world = harness(ModelSelectionMode::Auto, Given::default());
        let roster = roster(&world.dir);
        for (seat, success) in [("kimi", false), ("qwen", true)] {
            for kind in KINDS {
                for run in 0..10 {
                    let model = configured_of(&world.configured, seat);
                    verdict(&roster, seat, &model, kind, format!("r{run}"), success);
                }
            }
        }
        roster.close();

        let strategy = strategy(world.manager.clone(), Rc::new(ByPhase), &world.health, None);

        assert_eq!(strategy.executor.provider_name, "qwen");
        assert_eq!(strategy.reviewer.role.as_str(), "reviewer");
        assert_eq!(strategy.reviewer.provider_name, "kimi");
        assert_eq!(
            strategy.reviewer.model_id,
            Some(configured_of(&world.configured, "kimi"))
        );
        assert!(strategy.uses_multiple_providers);
    });
}

#[test]
fn the_other_places_that_call_a_model_a_delegated_sub_agent_keeps_the_models_its_tier_gave_it() {
    run(async {
        let world = harness(ModelSelectionMode::Auto, NEW);
        let delegation = w10_boot1b_delegation::manager(
            &world.dir,
            credentials(),
            SEATS.iter().map(|s| (*s).to_owned()).collect(),
            world.deps.clone(),
            world.health.clone(),
        );
        let tier_provider = world.manager.get_provider("owner").unwrap();
        let sub = delegation
            .sub_agent_providers_for_tests(tier_provider, "kimi")
            .unwrap();

        let delegated = strategy(sub, world.router.clone(), &world.health, None);

        assert!(delegated.executor.substitution.is_none());
        assert!(strategy_for(&world, None).executor.substitution.is_some());
    });
}

// ── auto with an empty roster ──────────────────────────────────────────────

fn picks(mode: ModelSelectionMode, kind: TaskType) -> (Vec<String>, bool) {
    let world = harness(mode, Given::default());
    let strategy = strategy_for(&world, Some(kind));
    let seats = [
        &strategy.planner,
        &strategy.executor,
        &strategy.reviewer,
        &strategy.synthesizer,
    ]
    .iter()
    .map(|a| {
        format!(
            "{}={}:{} via {}",
            a.role.as_str(),
            a.provider_name,
            a.model_id.as_deref().unwrap_or("undefined"),
            a.provider.name()
        )
    })
    .collect();
    (seats, strategy.uses_multiple_providers)
}

macro_rules! picks_what_off_picks {
    ($($name:ident => $kind:ident),* $(,)?) => {$(
        #[test]
        fn $name() {
            run(async {
                assert_eq!(
                    picks(ModelSelectionMode::Auto, TaskType::$kind),
                    picks(ModelSelectionMode::Off, TaskType::$kind)
                );
            });
        }
    )*};
}

picks_what_off_picks! {
    auto_with_an_empty_roster_picks_what_off_picks_for_planning_in_every_phase => Planning,
    auto_with_an_empty_roster_picks_what_off_picks_for_code_generation_in_every_phase => CodeGeneration,
    auto_with_an_empty_roster_picks_what_off_picks_for_code_review_in_every_phase => CodeReview,
    auto_with_an_empty_roster_picks_what_off_picks_for_simple_question_in_every_phase => SimpleQuestion,
    auto_with_an_empty_roster_picks_what_off_picks_for_conversational_in_every_phase => Conversational,
    auto_with_an_empty_roster_picks_what_off_picks_for_analysis_in_every_phase => Analysis,
    auto_with_an_empty_roster_picks_what_off_picks_for_refactoring_in_every_phase => Refactoring,
    auto_with_an_empty_roster_picks_what_off_picks_for_destructive_operation_in_every_phase => DestructiveOperation,
    auto_with_an_empty_roster_picks_what_off_picks_for_debugging_in_every_phase => Debugging,
}
