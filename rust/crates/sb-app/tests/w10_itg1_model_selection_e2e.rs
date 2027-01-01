//! `agents/providers/selection/model-selection-e2e.test.ts`.
//!
//! The scripted run of design section 11: one configured account on 127.0.0.1, and the real
//! manager, served catalog, roster, probe, chain, chooser, router, delegation manager,
//! orchestrator and dashboard routes around it. Only the endpoint is fake, and the facts table
//! is seeded.
//!
//! What the product counts shapes the script. Work is only counted as done when the run shows
//! it, so the models write a note before they say so, and a model that only answers that it
//! could not is counted as failing.
//!
//! The configured model gives up on some of that work on purpose, so five good trials are
//! enough for the newcomer to replace it.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod w10_boot1b_support;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

use sb_agent::agents::orchestrator::{
    EngineShell, Orchestrator, OrchestratorChannel, OrchestratorOptions,
};
use sb_app::core::bootstrap_stages::stage_finalization::{Providers, Router};
use sb_app::core::model_selection_boot::{
    ModelSelection, ModelSelectionParams, SelectionServed, start_model_selection,
};
use sb_config::config::config_types::defaults::DEFAULT_TASK_CONFIG;
use sb_config::config::model_selection_settings::ModelSelectionMode;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::AppError;
use sb_contracts::agent_core::events::agent_event::ProgressInput;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::agent_state::AgentState;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationMode, DelegationRequest, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::supervisor::supervisor_types::WorkerRunMode;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_contracts::channels::channel_interface::Channel;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::goals::types::{GoalNode, GoalStatus};
use sb_contracts::tasks::types::{Task, TaskCancelReason, TaskCommand};
use sb_contracts::traits::CommandGate;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_engine::agent_core::runner::agent_runner::to_worker_run_result;
use sb_engine::agent_core::runner::runner_factory::select_agent_runner;
use sb_goals::supervisor::supervisor_types::{
    CapabilityProfile, CapabilitySource, Preference, TaggedGoalNode,
};
use sb_goals::tasks::checkpoint_replay::{ReplayHolds, ReplayTasks};
use sb_js::JsString;
use sb_js::json::{Object, Value as JsValue};
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ProviderRouterOptions};
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_net::net::{Client, Fetch, RequestInit, Response, Thrown as NetThrown};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_orchestrate::supervisor::node_model_choice::{NodeRun, supervisor_node_choice};
use sb_orchestrate::supervisor::node_scope::{supervisor_node_run_id, with_node_scope};
use sb_providers::agents::providers::http::Http;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_manager::{
    ProviderManager, ProviderManagerDeps, ProviderManagerOptions,
};
use sb_providers::agents::providers::provider_model_catalog::{
    ProviderModelCatalog, ProviderModelCatalogOptions, RefreshOptions,
};
use sb_providers::agents::providers::provider_registry::{
    ChainOverrides, ProviderCredential, build_provider_chain,
};
use sb_providers::agents::providers::selection::model_facts::{
    FeedSource, ModelFactRow, ModelFacts, ModelFactsStore,
};
use sb_providers::agents::providers::selection::probe_seats::probe_seats;
use sb_providers::agents::providers::selection::roster_view::{
    RosterCandidate, RosterView, read_roster_view,
};
use sb_providers::agents::providers::selection::seat_price::seat_price;
use sb_providers::agents::providers::selection::served_list::load_served_lists;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{AbortSignal, Emit, Thrown, date_now, shift_wall_clock, start};
use sb_security::channels::web::instance_authorization::{
    InstanceIdentityStoreView, set_instance_identity_store,
};
use sb_sqlite::Db;
use sb_tasks::tasks::command_handler::{
    CommandHandler, CommandHandlerDeps, CommandHandlerOptions, CommandTasks,
};
use sb_testkit::tests::helpers::probe_endpoint::{PROBE_CSHARP, PROBE_SUMMARY, probe_arguments};
use sb_web::channels::web::transport::http::{Exchange, Server};
use sb_web::dashboard::monitor_routes::reads::MonitorActivityLog;
use sb_web::dashboard::server_provider_routes::handle_provider_routes;
use sb_web::dashboard::server_types::RouteContext;
use serde_json::{Value, json};
use w10_boot1b_support::{TempDir, config, provider_deps, run, until, within};

const SEAT: &str = "opencode";
const CONFIGURED: &str = "lantern-base";
const NEWCOMER: &str = "lantern-next";
const HOUR: f64 = 60.0 * 60.0 * 1000.0;

const IMPLEMENT: &str = "Implement a method that adds up the lamp hours of a greenhouse bed.";
/// The same work on a bed the configured model cannot do it for.
const HARD: &str = "Implement a method that adds up the lamp hours of a seedling bed.";
const DEBUG: &str =
    "Fix the crash in the greenhouse lamp counter: it throws a null reference error.";
const DONE: &str = "The lamp counter total is ready.";
const GAVE_UP: &str = "I could not finish this; I am still blocked.";
const LAMP_NOTE: &str = "file_write";

// ─── The fake account ──────────────────────────────────────────────────────

#[derive(Default)]
struct Account {
    listed: Vec<String>,
    /// What the account answers the newcomer with, instead of a completion.
    refusal: Option<(u16, String)>,
    /// The model of every request, in order; probe calls apart from the agent's.
    probed: Vec<String>,
    asked: Vec<String>,
    /// Of those, the turns that may use tools: the work itself.
    worked: Vec<String>,
}

type Shared = Arc<Mutex<Account>>;

fn lock(account: &Shared) -> MutexGuard<'_, Account> {
    account.lock().unwrap()
}

enum Said {
    Text(&'static str),
    /// A tool's name and its arguments, as JSON text.
    Call(&'static str, String),
}

fn messages(body: &Value) -> &[Value] {
    body["messages"].as_array().unwrap()
}

fn has_tools(body: &Value) -> bool {
    body["tools"].as_array().is_some_and(|t| !t.is_empty())
}

fn probe_reply(body: &Value) -> Said {
    if messages(body).iter().any(|m| m["role"] == "tool") {
        return Said::Text("Recorded.");
    }
    if has_tools(body) {
        let arguments = sb_js::json::stringify(&probe_arguments()).unwrap();
        return Said::Call("record_greenhouse_reading", arguments);
    }
    let content = messages(body).last().map(|m| m["content"].clone());
    let last = content.unwrap_or_else(|| json!("")).to_string();
    if last.contains("JSON object") {
        return Said::Text(PROBE_SUMMARY);
    }
    Said::Text(if last.contains("C# static class") {
        PROBE_CSHARP
    } else {
        "ready"
    })
}

/// A model writes its change, then says so. The newcomer cannot do the debugging task, nor the
/// configured model the seedling bed: those they only answer.
fn work_reply(body: &Value) -> Said {
    let users: Vec<&Value> = messages(body)
        .iter()
        .filter(|m| m["role"] == "user")
        .collect();
    let prompt = serde_json::to_string(&users).unwrap();
    let hopeless = if body["model"] == NEWCOMER {
        "Fix the crash"
    } else {
        "seedling bed"
    };
    if prompt.contains(hopeless) {
        return Said::Text(GAVE_UP);
    }
    // The write of a planning turn is refused; the turn after it is an executing one.
    let written = messages(body)
        .iter()
        .any(|m| m["role"] == "tool" && m["content"].to_string().contains("written"));
    if written || !has_tools(body) {
        return Said::Text(DONE);
    }
    let note = json!({ "path": "notes/lamp-hours.txt", "content": "total: 4" });
    Said::Call(LAMP_NOTE, note.to_string())
}

fn send(status: u16, value: &Value) -> sb_replay::sink::Reply {
    sb_replay::sink::Reply::json(status, &value.to_string())
}

fn wire_call(name: &str, arguments: &str) -> Value {
    json!({ "id": "call-1", "type": "function",
            "function": { "name": name, "arguments": arguments } })
}

fn usage() -> Value {
    json!({ "prompt_tokens": 10, "completion_tokens": 10, "total_tokens": 20 })
}

fn stream(model: &str, said: &Said) -> sb_replay::sink::Reply {
    let chunk = |choices: Value, extra: Option<Value>| {
        let mut data = json!({ "id": "c", "object": "chat.completion.chunk", "created": 1,
                               "model": model, "choices": choices });
        if let Some(usage) = extra {
            data["usage"] = usage;
        }
        format!("data: {data}\n\n")
    };
    let mut delta = json!({ "role": "assistant", "content": "" });
    let mut finish = "stop";
    match said {
        Said::Text(text) => delta["content"] = json!(text),
        Said::Call(name, arguments) => {
            let mut call = wire_call(name, arguments);
            call["index"] = json!(0);
            delta["tool_calls"] = json!([call]);
            finish = "tool_calls";
        }
    }
    let body = chunk(
        json!([{ "index": 0, "delta": delta, "finish_reason": null }]),
        None,
    ) + &chunk(
        json!([{ "index": 0, "delta": {}, "finish_reason": finish }]),
        None,
    ) + &chunk(json!([]), Some(usage()))
        + "data: [DONE]\n\n";
    sb_replay::sink::Reply {
        status: 200,
        headers: vec![("content-type".to_owned(), "text/event-stream".to_owned())],
        body: sb_replay::sink::Body::Whole(body.into_bytes()),
    }
}

fn answer(account: &Shared, request: &sb_replay::sink::Request) -> sb_replay::sink::Reply {
    if request.method == "GET" && request.target == "/v1/models" {
        let data: Vec<Value> = lock(account)
            .listed
            .iter()
            .map(|id| json!({ "id": id }))
            .collect();
        return send(200, &json!({ "data": data }));
    }
    if request.method != "POST" || request.target != "/v1/chat/completions" {
        return send(404, &json!({ "error": { "message": "no such path" } }));
    }
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let model = body["model"].as_str().unwrap().to_owned();
    let probe = messages(&body)[0].to_string().contains("capability check");
    let mut account = lock(account);
    if probe {
        account.probed.push(model.clone());
    } else {
        account.asked.push(model.clone());
        if has_tools(&body) {
            account.worked.push(model.clone());
        }
    }
    if !account.listed.contains(&model) {
        return send(404, &json!({ "error": { "message": "model not found" } }));
    }
    if !probe
        && model == NEWCOMER
        && let Some((status, message)) = &account.refusal
    {
        return send(*status, &json!({ "error": { "message": message } }));
    }
    let said = if probe {
        probe_reply(&body)
    } else {
        work_reply(&body)
    };
    if body["stream"] == true {
        return stream(&model, &said);
    }
    let (message, finish) = match &said {
        Said::Text(text) => (json!({ "role": "assistant", "content": text }), "stop"),
        Said::Call(name, arguments) => (
            json!({ "role": "assistant", "content": "",
                    "tool_calls": [wire_call(name, arguments)] }),
            "tool_calls",
        ),
    };
    send(
        200,
        &json!({
            "choices": [{ "index": 0, "message": message, "finish_reason": finish }],
            "usage": usage(),
        }),
    )
}

// ─── The product around it ─────────────────────────────────────────────────

/// The stubbed `fetch`: only this machine's loopback address is reached. The original throws;
/// here the host is also kept, so that the end of the run can show that there was none.
struct Guard(Client, Rc<RefCell<Vec<String>>>);

impl Fetch for Guard {
    fn fetch(&self, url: &str, init: RequestInit) -> sb_rt::Task<Result<Response, NetThrown>> {
        let rest = url.split_once("://").map_or("", |(_, rest)| rest);
        let host = rest.split([':', '/', '?']).next().unwrap_or("");
        if host != "127.0.0.1" {
            // The original throws: the call fails and the product goes on.
            self.1.borrow_mut().push(host.to_owned());
            return start(async { Err(NetThrown::Undefined) });
        }
        self.0.fetch(url, init)
    }
}

struct LampNote;

#[async_trait::async_trait(?Send)]
impl IToolBase for LampNote {
    fn name(&self) -> String {
        LAMP_NOTE.to_owned()
    }
    fn description(&self) -> String {
        "Write a note into the project.".to_owned()
    }
    fn input_schema(&self) -> Object {
        let string = || {
            let mut field = Object::new();
            field.insert("type", JsValue::from("string"));
            JsValue::Object(field)
        };
        let mut properties = Object::new();
        properties.insert("path", string());
        properties.insert("content", string());
        let mut schema = Object::new();
        schema.insert("type", JsValue::from("object"));
        schema.insert("properties", JsValue::Object(properties));
        schema
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult {
            content: "written".into(),
            ..ToolExecutionResult::default()
        })
    }
}

impl ITool for LampNote {}

/// An instance nobody has an identity on, so that the machine's own database is never read.
struct NoIdentities;

impl InstanceIdentityStoreView for NoIdentities {
    fn verify(&self, _: &str, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    fn owner_profile_id(&self) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    fn has(&self, _: &str) -> Result<bool, AppError> {
        Ok(false)
    }
    fn count(&self) -> Result<f64, AppError> {
        Ok(0.0)
    }
}

/// The `cli` channel; it keeps the markdown it was sent.
#[derive(Default)]
struct Cli {
    markdown: RefCell<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Cli {
    async fn send_text(&self, _: &str, _: &JsString) -> Result<(), AppError> {
        Ok(())
    }
    async fn send_markdown(
        &self,
        _: &str,
        text: &JsString,
        _: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.markdown.borrow_mut().push(text.to_string_lossy());
        Ok(())
    }
}

impl Channel for Cli {}

/// The original hands the command handler `{}` for tasks: `/routing info` asks it nothing.
#[derive(Default)]
struct NoTasks(ReplayHolds);

impl ReplayTasks for NoTasks {
    fn replay_holds(&self) -> &ReplayHolds {
        &self.0
    }
}

impl CommandTasks for NoTasks {
    fn task_status(&self, _: &str) -> Result<Option<Task>, AppError> {
        unreachable!()
    }
    fn list_tasks(&self, _: &str, _: Option<f64>) -> Result<Vec<Task>, AppError> {
        unreachable!()
    }
    fn submit(&self, _: &str, _: &str, _: &JsString, _: &str) -> Result<Task, AppError> {
        unreachable!()
    }
    fn cancel(&self, _: &str, _: TaskCancelReason) -> Result<bool, AppError> {
        unreachable!()
    }
    fn pause_task(&self, _: &str) -> Result<bool, AppError> {
        unreachable!()
    }
    fn resume_task(&self, _: &str) -> Result<Option<Task>, AppError> {
        unreachable!()
    }
}

struct NoEvents;

impl Emit<LearningEvent> for NoEvents {
    fn emit(&self, _: &LearningEvent) {}
}

struct Io(AbortSignal);

impl IOStrategy for Io {
    fn mode(&self) -> RunnerMode {
        RunnerMode::SupervisorNode
    }
    fn on_event(&self, _: ProgressInput) -> Result<(), Thrown> {
        Ok(())
    }
    fn deliver_final(&self, _: &JsString, _: &AgentState) -> Result<(), Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> AbortSignal {
        self.0.clone()
    }
}

/// The dashboard routes' context: the provider manager and the router, nothing else.
fn route_context(manager: Rc<ProviderManager>, router: Rc<ProviderRouter>) -> RouteContext {
    RouteContext {
        memory_manager: None,
        channel: None,
        metrics_storage: None,
        learning_storage: None,
        runtime_artifact_manager: None,
        project_scope_fingerprint: None,
        goal_storage: None,
        metrics: Rc::new(sb_records::dashboard::metrics::MetricsCollector::new()),
        get_memory_stats: Rc::new(|| Ok(None)),
        daemon_heartbeat_loop: None,
        daemon_registry: None,
        daemon_approval_queue: None,
        webhook_triggers: None,
        webhook_secret: None,
        webhook_rate_limiter: None,
        vault_search_rate_limiter: None,
        dashboard_token: None,
        identity_manager: None,
        capability_manifest: None,
        daemon_storage: None,
        rate_limiter: None,
        history_depth: 0.0,
        trigger_fire_retention_days: 0.0,
        startup_notices: Vec::new(),
        boot_report: None,
        auto_updater: None,
        daemon_cli_context: None,
        daemon_jobs: Rc::new(sb_web::dashboard::daemon_jobs::DaemonJobRegistry::default()),
        chain_resilience_config: None,
        agent_manager: None,
        agent_budget_tracker: None,
        delegation_log: None,
        delegation_manager: None,
        consolidation_engine: None,
        deployment_executor: None,
        readiness_checker: None,
        strada_deps: None,
        tool_registry: None,
        orchestrator_sessions: None,
        soul_loader: None,
        config_snapshot: None,
        provider_manager: Some(Rc::new(Providers(manager))),
        llm_provider: None,
        user_profile_store: None,
        embedding_status_provider: None,
        task_manager: None,
        provider_router: Some(Rc::new(Router(router))),
        workspace_bus: None,
        monitor_activity_log: Rc::new(MonitorActivityLog::default()),
        canvas_storage: None,
        project_root: None,
        skill_manager: None,
        vault_registry: None,
        vault_factory: None,
        unified_budget_manager: None,
        ws_server: None,
        last_model_refresh_ms: Default::default(),
        last_update_check_ms: Default::default(),
        env: Default::default(),
        machine: None,
        get_autonomous_defaults: Rc::new(|| (false, 0.0)),
    }
}

struct World {
    account: Shared,
    /// Hosts other than 127.0.0.1 that a call named.
    reached: Rc<RefCell<Vec<String>>>,
    project: String,
    dir: String,
    logger_file: String,
    http: Http,
    manager: Rc<ProviderManager>,
    router: Rc<ProviderRouter>,
    health: ProviderHealthRegistry,
    catalog: Rc<ProviderModelCatalog>,
    delegation: Rc<DelegationManager>,
    orchestrator: Rc<Orchestrator>,
    selection: ModelSelection,
    storage: Rc<DaemonStorage>,
    dashboard: String,
    server: Server,
    nodes: Cell<usize>,
    _sink: sb_replay::sink::Sink,
    _temp: TempDir,
}

async fn boot() -> World {
    let temp = TempDir::new().unwrap();
    // `/tmp` is a link on macOS.
    let root = sb_log::node_fs::canonicalize(temp.path()).unwrap();
    let dir = root.to_string_lossy().into_owned();
    let project = format!("{dir}/project");
    std::fs::create_dir_all(format!("{project}/Assets")).unwrap();
    // The process's logger: the original's mocked one. Its file keeps every line.
    let logger_file = format!("{dir}/global.log");
    let logger = sb_log::logger::create_logger_with_console(
        "debug",
        &logger_file,
        Box::new(std::io::sink()),
    )
    .unwrap();

    let account: Shared = Arc::new(Mutex::new(Account {
        listed: vec![CONFIGURED.to_owned()],
        ..Account::default()
    }));
    let answering = account.clone();
    let sink =
        sb_replay::sink::Sink::start(Box::new(move |request| Some(answer(&answering, request))))
            .unwrap();
    let base_urls = vec![(SEAT.to_owned(), format!("{}/v1", sink.origin()))];
    let credentials = vec![(
        SEAT.to_owned(),
        ProviderCredential {
            api_key: Some(["sk-", "e2e-account"].concat()),
            ..ProviderCredential::default()
        },
    )];
    let models = vec![(SEAT.to_owned(), CONFIGURED.to_owned())];
    let seats = vec![SEAT.to_owned()];
    let reached: Rc<RefCell<Vec<String>>> = Rc::default();
    let http: Http = Rc::new(Guard(Client::global(), reached.clone()));

    let deps = provider_deps(http.clone());
    let health = ProviderHealthRegistry::new(Default::default(), Default::default());

    let chain = build_provider_chain(
        &seats,
        &credentials,
        ChainOverrides {
            models: models.clone(),
            base_urls: base_urls.clone(),
            ..ChainOverrides::default()
        },
        &deps,
        &health,
    )
    .unwrap();
    let manager = ProviderManager::new(
        ProviderManagerOptions {
            default_provider: chain,
            credentials: credentials.clone(),
            model_overrides: Some(models.clone()),
            preferences_db_path: Some(format!("{dir}/prefs")),
            default_provider_order: seats,
            ollama_base_url: None,
            base_url_overrides: Some(base_urls.clone()),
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
        RoutingPreset::Balanced,
        ProviderRouterOptions {
            provider_health: Some(Rc::new(health.clone())),
            ..ProviderRouterOptions::default()
        },
    ));

    let db = Db::spawn().unwrap();
    let facts_db = db.open(&format!("{dir}/facts.db")).unwrap();
    let mut facts = ModelFactsStore::new();
    facts.attach(db.clone(), facts_db).unwrap();
    let row = |model: &str, input: f64, output: f64| ModelFactRow {
        feed_provider: SEAT.to_owned(),
        model: model.to_owned(),
        facts: ModelFacts {
            input_price_per_million: Some(input),
            output_price_per_million: Some(output),
            ..ModelFacts::default()
        },
    };
    facts.replace(
        FeedSource::ModelsDev,
        &[row(CONFIGURED, 3.0, 15.0), row(NEWCOMER, 1.0, 5.0)],
    );
    let facts = Rc::new(facts);

    let loader = manager.clone();
    let catalog = start(ProviderModelCatalog::create(ProviderModelCatalogOptions {
        load: Rc::new(move |is_due| {
            let manager = loader.clone();
            start(async move {
                Ok(load_served_lists(
                    &[SEAT.to_owned()],
                    Rc::new(move |seat| Ok(manager.get_primary_provider_by_name(seat, None))),
                    |seat| is_due(seat),
                )
                .await)
            })
        }),
        now: Rc::new(date_now),
        ttl_ms: 6.0 * HOUR,
        persist: None,
        set_interval: None,
    }))
    .await
    .unwrap();
    manager.set_model_catalog(Some(Rc::new(catalog.clone())));
    refresh(&catalog).await;

    let mut c = config(&[]);
    c.model_selection.mode = ModelSelectionMode::Auto;
    c.model_selection.pins.clear();
    c.model_selection.exclude.clear();
    c.model_selection.price_ceiling = None;
    c.model_selection.probes_per_day = 3.0;
    // The original's config names no tiers and no acceptance writer.
    c.delegation.tiers.clear();
    c.campaign.acceptance_writer = None;
    c.model_intelligence.db_path = format!("{dir}/model-intelligence.db");
    let selection = start_model_selection(ModelSelectionParams {
        config: Rc::new(c),
        served: Some(SelectionServed {
            catalog: catalog.clone(),
            seats: probe_seats(
                manager.clone(),
                credentials.clone(),
                base_urls.clone(),
                deps.clone(),
            ),
        }),
        budget: Some(Rc::new(|_| Ok(true))),
        price: Some(Rc::new(move |seat, model| {
            seat_price(seat, model, &|p, m| facts.get(p, m), &|_| None)
        })),
        logger,
        router: Some(router.clone()),
        db: Db::spawn().unwrap(),
        health: health.clone(),
    })
    .expect("wired");

    let storage = Rc::new(
        DaemonStorage::new(db.clone(), format!("{dir}/daemon.db"))
            .with_strada_home(format!("{dir}/home")),
    );
    storage.initialize().unwrap();
    storage.migrate_budget_source().unwrap();
    let budget_tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    budget_tracker.initialize().unwrap();
    let spec = format!("{SEAT}:{CONFIGURED}");
    let tiers = vec![
        (ModelTier::Local, "ollama:llama3.3".to_owned()),
        (ModelTier::Cheap, spec.clone()),
        (ModelTier::Standard, spec.clone()),
        (ModelTier::Premium, spec),
    ];
    let log = DelegationLog::new(db.clone(), storage.get_database().unwrap()).unwrap();
    let lamp: Rc<dyn ITool> = Rc::new(LampNote);
    let delegation = DelegationManager::new(DelegationManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: DelegationConfig {
            enabled: true,
            max_depth: 2.0,
            max_concurrent_per_parent: 3.0,
            tiers: tiers.clone(),
            types: vec![DelegationTypeConfig {
                name: "lamp_work".to_owned(),
                tier: ModelTier::Cheap,
                timeout_ms: 60_000.0,
                max_iterations: 3.0,
                system_prompt: None,
            }],
            verbosity: DelegationVerbosity::Quiet,
        },
        tier_router: Rc::new(TierRouter::new(&tiers, None).unwrap()),
        delegation_log: log,
        event_bus: Rc::new(NoEvents),
        budget_tracker,
        project_path: project.clone(),
        read_only: false,
        default_language: None,
        stream_initial_timeout_ms: None,
        stream_stall_timeout_ms: None,
        streaming_enabled: Some(false),
        strada_deps: StradaDepsStatus::default(),
        strada_config: None,
        parent_tools: vec![lamp.clone()],
        tool_metadata_by_name: Rc::default(),
        shared_orchestrator_deps: SharedOrchestratorDeps {
            task_config: Some(DEFAULT_TASK_CONFIG),
            ..SharedOrchestratorDeps::default()
        },
        api_keys: HashMap::new(),
        provider_credentials: Some(credentials.clone()),
        provider_base_urls: Some(base_urls),
        provider_models: Some(models),
        provider_response_timeout_ms: None,
        preferences_db_path: Some(dir.clone()),
        verified_local_providers: Vec::new(),
        provider_chain: Vec::new(),
        chain_is_exhaustive: false,
        workspace_lease_manager: None,
        provider_router: Some(router.clone()),
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        rag_pipeline: None,
        model_intelligence: None,
        get_agent_budget_cap: None,
        env: Default::default(),
        provider_deps: deps,
        provider_db: db,
        provider_health: health.clone(),
        create_orchestrator: orchestrator_factory(),
    });

    let providers: Rc<dyn EngineProviderManager> = manager.clone();
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(Cli::default());
    let mut options = OrchestratorOptions::new(
        providers,
        vec![lamp],
        channel,
        project.clone(),
        health.clone(),
    );
    options.provider_router = Some(router.clone());
    options.read_only = false;
    options.require_confirmation = false;
    let orchestrator = Orchestrator::new(options).unwrap();

    set_instance_identity_store(Some(Rc::new(NoIdentities)));
    let context = Rc::new(route_context(manager.clone(), router.clone()));
    let server = sb_web::dashboard::test_hooks::serve(Rc::new(move |ex: Exchange| {
        let url = ex.req.url.clone();
        let method = ex.req.method.clone();
        if !handle_provider_routes(&url, &method, &ex, &context).unwrap() {
            sb_web::dashboard::server_types::send_json_error(&ex.res, 404, "not found");
        }
    }))
    .unwrap();
    let dashboard = format!("http://127.0.0.1:{}", server.port());

    World {
        account,
        reached,
        project,
        dir,
        logger_file,
        http,
        manager,
        router,
        health,
        catalog,
        delegation,
        orchestrator,
        selection,
        storage,
        dashboard,
        server,
        nodes: Cell::new(0),
        _sink: sink,
        _temp: temp,
    }
}

async fn refresh(catalog: &Rc<ProviderModelCatalog>) {
    let catalog = catalog.clone();
    within("the catalog's refresh", async move {
        ProviderModelCatalog::refresh(
            catalog,
            RefreshOptions {
                only_due: false,
                seat: None,
            },
        )
        .await;
    })
    .await;
}

// ─── The two kinds of low-risk work ────────────────────────────────────────

fn view() -> RosterView {
    read_roster_view().unwrap().expect("a roster view")
}

fn candidate(model: &str) -> Option<RosterCandidate> {
    view().candidates.into_iter().find(|c| c.model == model)
}

/// `(n, label)` of the newcomer's verdicts on `kind`.
fn judged(model: &str, kind: &str) -> Option<(f64, &'static str)> {
    let kinds = candidate(model)?.kinds?;
    let (_, record) = kinds.into_iter().find(|(name, _)| name == kind)?;
    Some((record.n, record.label.as_str()))
}

fn on_newcomer(models: &[String]) -> bool {
    models.iter().any(|model| model == NEWCOMER)
}

impl World {
    fn asked(&self) -> Vec<String> {
        lock(&self.account).asked.clone()
    }

    /// One cheap delegation; the models its requests named.
    async fn delegate(&self, task: &str) -> Vec<String> {
        lock(&self.account).asked.clear();
        let delegation = self.delegation.clone();
        let request = DelegationRequest {
            r#type: "lamp_work".to_owned(),
            task: JsString::from(task),
            context: None,
            parent_agent_id: "parent-1".to_owned(),
            depth: 0.0,
            mode: DelegationMode::Sync,
            tool_context: ToolContext {
                project_path: self.project.clone(),
                working_directory: self.dir.clone(),
                read_only: false,
                ..ToolContext::default()
            },
            budget_slice: None,
        };
        // A sub-agent that gives up is reported to its parent as a failure, not an answer.
        let result = within("the delegation", async move {
            delegation.delegate(request).await
        })
        .await;
        if let Err(error) = result {
            assert!(error.message.contains("terminal-failure"), "{error:?}");
        }
        self.asked()
    }

    /// One supervisor node that is not critical: chosen for by the assigner's hook, run by the
    /// engine.
    async fn node(&self, task: &str) -> Vec<String> {
        self.nodes.set(self.nodes.get() + 1);
        let nodes = self.nodes.get();
        let run = NodeRun {
            task_run_id: Some(format!("supervisor-{nodes}")),
            chat_id: "owner".to_owned(),
        };
        let node = TaggedGoalNode {
            node: GoalNode {
                id: format!("node-{nodes}"),
                parent_id: None,
                task: JsString::from(task),
                depends_on: Vec::new(),
                depth: 0.0,
                status: GoalStatus::Pending,
                result: None,
                error: None,
                created_at: date_now(),
                updated_at: date_now(),
                started_at: None,
                completed_at: None,
                retry_count: None,
                redecomposition_count: None,
                review_status: None,
                review_iterations: None,
            },
            capability_profile: CapabilityProfile {
                primary: Vec::new(),
                preference: Preference::Speed,
                confidence: 0.5,
                source: CapabilitySource::Heuristic,
            },
            time_budget_notice: None,
            assigned_provider: Some(SEAT.to_owned()),
            assigned_model: Some(CONFIGURED.to_owned()),
        };
        let assigned = supervisor_node_choice(self.manager.clone())(node, &run).unwrap();
        lock(&self.account).asked.clear();
        let runner = select_agent_runner(
            &EngineShell(self.orchestrator.clone()),
            RunnerMode::SupervisorNode,
        )
        .unwrap();
        let request = AgentRunRequest {
            prompt: with_node_scope(&JsString::from(task)),
            chat_id: run.chat_id.clone(),
            channel_type: "cli".to_owned(),
            conversation_id: None,
            user_id: None,
            instinct_owner: None,
            task_run_id: Some(supervisor_node_run_id(
                run.task_run_id.as_deref(),
                &run.chat_id,
                &assigned.node.id,
            )),
            attachments: None,
            user_content: None,
            assigned_provider: assigned.assigned_provider,
            assigned_model: assigned.assigned_model,
            parent_metric_id: None,
            workspace_lease: None,
            workspace_lease_retained: None,
            workspace_policy: None,
            supervisor_mode: None,
            goal_context: None,
            monitor_scope: None,
            worker_mode: Some(WorkerRunMode::Delegated),
            on_usage: None,
            interactive_session: None,
            max_epochs: None,
            parent_clock_view: None,
            child_budget: None,
        };
        // The original gives a node 20 s; a loaded machine gets a minute.
        let signal = AbortSignal::timeout(60_000.0).unwrap();
        let io = Rc::new(Io(signal));
        let result = within("the node", async move { runner.run(request, io).await })
            .await
            .unwrap();
        let _ = to_worker_run_result(&result);
        self.asked()
    }

    /// Delegations and nodes in turn until the newcomer has `verdicts` verdicts on `kind`;
    /// which runs reached it. Every fourth delegation gets `hard` instead.
    async fn trials(&self, task: &str, kind: &str, verdicts: usize, hard: &str) -> Vec<bool> {
        let mut reached = Vec::new();
        while judged(NEWCOMER, kind).map_or(0.0, |(n, _)| n) < verdicts as f64 {
            let run = reached.len();
            assert!(
                run < verdicts * 10 + 5,
                "no {verdicts} {kind} trials in {run} runs"
            );
            let models = if run % 2 == 0 {
                self.delegate(if run % 8 == 2 { hard } else { task }).await
            } else {
                self.node(task).await
            };
            reached.push(on_newcomer(&models));
        }
        reached
    }

    async fn get_json(&self, path: &str) -> Value {
        let http = self.http.clone();
        let url = format!("{}{path}", self.dashboard);
        let text = within("the dashboard", async move {
            let init = RequestInit {
                method: None,
                headers: Vec::new(),
                body: None,
                signal: None,
                manual_redirect: false,
            };
            let response = http.fetch(&url, init).await.unwrap();
            response.text().await.unwrap()
        })
        .await;
        serde_json::from_str(&text).unwrap()
    }

    /// The list the account answers with changes, and the catalog reads it again.
    async fn relist(&self, models: &[&str], state: &str) {
        lock(&self.account).listed = models.iter().map(|m| (*m).to_owned()).collect();
        refresh(&self.catalog).await;
        until("the newcomer's state", || {
            candidate(NEWCOMER).is_some_and(|c| c.state == state)
        })
        .await;
    }

    /// The meta of every "Model pick" line, from the log file: the ring drops old lines.
    fn model_picks(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.logger_file)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|line| line["message"] == "Model pick")
            .collect()
    }
}

#[test]
fn the_scripted_run_finds_a_model_probes_it_tries_it_uses_it_for_one_kind_of_work_leaves_it_when_it_fails_and_drops_it_when_it_goes()
 {
    run(async {
        let world = boot().await;

        // One configured model.
        let at_boot = view();
        assert_eq!(at_boot.mode, ModelSelectionMode::Auto);
        assert_eq!(at_boot.price_ceiling, 12.0);
        assert_eq!(at_boot.ceiling_from.as_str(), "configured models");
        let configured = candidate(CONFIGURED).unwrap();
        assert_eq!(
            (configured.state.as_str(), configured.price),
            ("configured", Some(12.0))
        );
        assert_eq!(candidate(NEWCOMER), None);

        // A second one appears on the account: found, then probed.
        world.relist(&[CONFIGURED, NEWCOMER], "passed").await;
        assert_eq!(lock(&world.account).probed, [NEWCOMER; 5]);
        assert_eq!(candidate(NEWCOMER).unwrap().price, Some(4.0));

        // Low-risk work: every fifth run of a kind is its trial.
        let implementation = world.trials(IMPLEMENT, "implementation", 5, HARD).await;
        assert_eq!(
            implementation[..10.min(implementation.len())],
            [
                false, false, false, false, true, false, false, false, false, true
            ]
        );
        let debugging = world.trials(DEBUG, "debugging", 5, DEBUG).await;
        assert_eq!(
            debugging[..5.min(debugging.len())],
            [false, false, false, false, true]
        );
        assert_eq!(judged(NEWCOMER, "implementation"), Some((5.0, "strong")));
        assert_eq!(judged(NEWCOMER, "debugging"), Some((5.0, "weak")));

        // Chosen for the one kind and not the other, every time.
        for _ in 0..4 {
            assert!(on_newcomer(&world.delegate(IMPLEMENT).await));
            assert!(on_newcomer(&world.node(IMPLEMENT).await));
            assert!(!on_newcomer(&world.delegate(DEBUG).await));
            assert!(!on_newcomer(&world.node(DEBUG).await));
        }

        // The account's quota is spent: the same call finishes on the configured model of the
        // same seat.
        lock(&world.account).refusal = Some((403, "usage quota exceeded".to_owned()));
        let models = world.delegate(IMPLEMENT).await;
        assert_eq!(models[..2.min(models.len())], [NEWCOMER, CONFIGURED]);
        assert!(candidate(NEWCOMER).unwrap().benched_until.is_some());
        // The original reads the process's one health registry; here it is the one that every
        // part of the run was built with.
        assert!(world.health.is_available(SEAT));
        assert!(!on_newcomer(&world.delegate(IMPLEMENT).await));

        // The bench ends; now the account rejects a tool schema. (`vi.setSystemTime` on the
        // original's fake `Date`, which goes on by itself: here the executor's wall clock is
        // shifted, and no timer moves.)
        shift_wall_clock(HOUR);
        lock(&world.account).refusal = Some((
            400,
            "Invalid tool schema: tools.0.function.parameters".to_owned(),
        ));
        let models = world.node(IMPLEMENT).await;
        assert_eq!(models[..2.min(models.len())], [NEWCOMER, CONFIGURED]);
        assert!(candidate(NEWCOMER).unwrap().benched_until.is_some());
        assert!(world.health.is_available(SEAT));
        lock(&world.account).refusal = None;

        // What the operator sees.
        let scores = world.get_json("/api/models/scores").await;
        assert_eq!(scores["roster"]["priceCeiling"].as_f64(), Some(12.0));
        let newcomer = scores["roster"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["model"] == NEWCOMER)
            .unwrap_or_else(|| panic!("no newcomer in {scores}"));
        assert_eq!(newcomer["seat"], SEAT);
        assert_eq!(newcomer["state"], "passed");
        assert_eq!(newcomer["price"].as_f64(), Some(4.0));
        assert_eq!(newcomer["kinds"]["implementation"]["label"], "strong");
        assert_eq!(newcomer["kinds"]["debugging"]["n"].as_f64(), Some(5.0));
        assert_eq!(newcomer["kinds"]["debugging"]["label"], "weak");

        let activity = world.get_json("/api/agent-activity?chatId=owner").await;
        let routing = activity["routing"].as_array().unwrap();
        let instead = format!("instead of {SEAT}:{CONFIGURED}");
        assert!(
            routing
                .iter()
                .filter(|d| d["model"] == NEWCOMER)
                .any(|d| d["reason"].as_str().is_some_and(|r| r.contains(&instead))),
            "{activity}"
        );
        assert!(routing.iter().all(|d| d["model"].is_string()), "{activity}");

        let lines = world.model_picks();
        for line in &lines {
            for field in [
                "kind",
                "seat",
                "model",
                "baseline",
                "substituted",
                "label",
                "n",
                "price",
                "held",
                "why",
            ] {
                assert!(line.get(field).is_some(), "{field} of {line}");
            }
        }
        assert!(lines.iter().any(|line| line["model"] == CONFIGURED
            && line["substituted"] == false
            && line["price"].as_f64() == Some(12.0)));
        assert!(lines.iter().any(|line| line["model"] == NEWCOMER
            && line["substituted"] == true
            && line["price"].as_f64() == Some(4.0)
            && line["label"] == "strong"));

        let channel = Rc::new(Cli::default());
        let commands = CommandHandler::new(CommandHandlerDeps {
            task_manager: Rc::new(NoTasks::default()),
            channel: channel.clone(),
            provider_manager: Some(world.manager.clone()),
            dm_policy: None,
            user_profile_store: None,
            soul_loader: None,
            runtime_artifact_manager: None,
            project_scope_fingerprint: None,
            heartbeat_loop: None,
            chat_work: Rc::new(|| Err(AppError::new("no chat work is kept here"))),
            options: CommandHandlerOptions::default(),
        });
        commands.set_provider_router(world.router.clone());
        commands
            .handle(
                "owner".to_owned(),
                TaskCommand::Routing,
                vec!["info".to_owned()],
                None,
                None,
            )
            .await
            .unwrap();
        let sent = channel
            .markdown
            .borrow()
            .first()
            .cloned()
            .expect("markdown");
        assert!(
            sent.contains(
                "Models: configured 1, found 0, passed 1, rejected 0, unmeasured 0, gone 0, benched 1"
            ),
            "{sent}"
        );

        // The bench lasts a day. Then it is used again, until the account stops listing it.
        shift_wall_clock(23.0 * HOUR);
        assert!(!on_newcomer(&world.delegate(IMPLEMENT).await));
        shift_wall_clock(2.0 * HOUR);
        assert!(on_newcomer(&world.delegate(IMPLEMENT).await));

        // The account stops serving the configured model: no turn of the work asks it again.
        // (The sub-agent's own reviewer calls still name it; they fail and the run goes on.)
        lock(&world.account).listed = vec![NEWCOMER.to_owned()];
        refresh(&world.catalog).await;
        lock(&world.account).worked.clear();
        world.delegate(IMPLEMENT).await;
        let worked = lock(&world.account).worked.clone();
        assert!(
            !worked.is_empty() && worked.iter().all(|m| m == NEWCOMER),
            "{worked:?}"
        );

        world.relist(&[CONFIGURED], "gone").await;
        assert!(!on_newcomer(&world.delegate(IMPLEMENT).await));
        assert!(!on_newcomer(&world.node(IMPLEMENT).await));

        assert_eq!(*world.reached.borrow(), Vec::<String>::new());

        // `afterAll`.
        let orchestrator = world.orchestrator.clone();
        within("the orchestrator's disposal", async move {
            orchestrator.dispose().await;
        })
        .await;
        world.selection.stop();
        world.manager.shutdown();
        world.storage.close().unwrap();
        let _ = world.server.close();
    });
}
