//! `delegation-manager.test.ts`. As in the original, the sub-agent's orchestrator and runner are
//! stand-ins (the case scripts what a run does); the providers, the log, the tracker and the
//! leases are the real ones. `delegateAsync` is not ported; the three slot cases are in the
//! crate, in `delegation_manager/slot_tests.rs`.

mod basics;
mod budget;
mod leases;
mod lifecycle;
mod providers;
mod within_run;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{FrameworkKnowledge, OrchestratorOptions};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationMode, DelegationRequest, DelegationResult, DelegationTypeConfig,
    ModelTier,
};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::runner::agent_runner::{AgentRunResult, AgentRunner, TerminalStatus};
use sb_js::JsString;
use sb_js::json::Object;
use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, IOStrategy, RunnerMode};
use sb_log::runtime_paths::Env;
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::{
    PartialHealthConfig, ProviderHealthRegistry,
};
use sb_providers::agents::providers::provider_registry::ProviderCredential;
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Emit, Task};
use sb_security::security::browser_security::FetchBody;

use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::{
    DelegationLog, DelegationLogEntry,
};
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegateOrchestrator, DelegationManager, DelegationManagerOptions, OrchestratorFactory,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;

pub(super) const PARENT: &str = "parent-001";
pub(super) const DONE: &str = "Sub-agent completed the task successfully.";

pub(super) const TIERS: [(ModelTier, &str); 4] = [
    (ModelTier::Local, "ollama:llama3.3"),
    (ModelTier::Cheap, "deepseek:deepseek-chat"),
    (ModelTier::Standard, "claude:claude-sonnet-4-6-20250514"),
    (ModelTier::Premium, "claude:claude-opus-4-6-20250514"),
];

pub(super) fn tiers_with(tier: ModelTier, spec: &str) -> Vec<(ModelTier, String)> {
    TIERS
        .iter()
        .map(|(t, s)| (*t, if *t == tier { spec } else { s }.to_owned()))
        .collect()
}

pub(super) fn type_config(
    name: &str,
    tier: ModelTier,
    timeout_ms: f64,
    max_iterations: f64,
) -> DelegationTypeConfig {
    DelegationTypeConfig {
        name: name.to_owned(),
        tier,
        timeout_ms,
        max_iterations,
        system_prompt: None,
    }
}

pub(super) fn test_types() -> Vec<DelegationTypeConfig> {
    vec![
        type_config("code_review", ModelTier::Cheap, 60_000.0, 10.0),
        type_config("analysis", ModelTier::Standard, 90_000.0, 15.0),
        type_config("local_task", ModelTier::Local, 30_000.0, 5.0),
        type_config("premium_task", ModelTier::Premium, 120_000.0, 20.0),
    ]
}

pub(super) fn tool_context() -> ToolContext {
    ToolContext {
        project_path: "/test/project".to_owned(),
        working_directory: "/test/project".to_owned(),
        user_id: Some("user-1".to_owned()),
        chat_id: Some("chat-1".to_owned()),
        session_id: Some("session-1".to_owned()),
        ..ToolContext::default()
    }
}

pub(super) fn request(kind: &str, task: &str) -> DelegationRequest {
    DelegationRequest {
        r#type: kind.to_owned(),
        task: task.into(),
        context: None,
        parent_agent_id: PARENT.to_owned(),
        depth: 0.0,
        mode: DelegationMode::Sync,
        tool_context: tool_context(),
        budget_slice: None,
    }
}

pub(super) fn review() -> DelegationRequest {
    request("code_review", "Review this code")
}

// ─── the scripted run ────────────────────────────────────────────────────────

/// What the scripted run is given.
pub(super) struct Call {
    pub(super) request: AgentRunRequest,
    pub(super) io: Rc<dyn IOStrategy>,
    pub(super) options: Rc<OrchestratorOptions>,
}

impl Call {
    /// The sub-agent's final answer, sent into its channel as the orchestrator would.
    pub(super) async fn say(&self, text: &str) {
        self.options
            .channel
            .send_text(&self.request.chat_id, &JsString::from(text))
            .await
            .unwrap();
    }

    /// Resolves once the run's signal aborts.
    pub(super) fn aborted(&self) -> Task<()> {
        let aborted: Task<()> = Task::pending();
        let done = aborted.clone();
        let signal = self.io.external_signal();
        if signal.aborted() {
            done.settle(());
        } else {
            signal.add_listener(move |_| {
                done.settle(());
                Ok(())
            });
        }
        aborted
    }
}

pub(super) type Script = Rc<dyn Fn(Call) -> LocalFuture<'static, Result<AgentRunResult, AppError>>>;

pub(super) fn script<F, Fut>(run: F) -> Script
where
    F: Fn(Call) -> Fut + 'static,
    Fut: Future<Output = Result<AgentRunResult, AppError>> + 'static,
{
    Rc::new(move |call| Box::pin(run(call)))
}

pub(super) fn answer(status: TerminalStatus, text: &str) -> AgentRunResult {
    AgentRunResult {
        status,
        final_text: text.into(),
        final_summary: text.into(),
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
    }
}

pub(super) fn completed(text: &str) -> AgentRunResult {
    answer(TerminalStatus::Completed, text)
}

/// Says `text` and completes.
pub(super) fn says(text: &'static str) -> Script {
    script(move |call| async move {
        call.say(text).await;
        Ok(completed(text))
    })
}

pub(super) fn fails(message: &'static str) -> Script {
    script(move |_| async move { Err(AppError::new(message)) })
}

/// Runs until its signal aborts, as a run that obeys it.
pub(super) fn hangs() -> Script {
    script(|call| async move {
        call.aborted().await;
        Err(AppError::new("aborted"))
    })
}

// ─── the stand-ins ───────────────────────────────────────────────────────────

struct Runner {
    world: Rc<World>,
    options: Rc<OrchestratorOptions>,
}

impl AgentRunner for Runner {
    fn run(
        &self,
        request: AgentRunRequest,
        io: Rc<dyn IOStrategy>,
    ) -> LocalFuture<'static, Result<AgentRunResult, AppError>> {
        self.world.runs.set(self.world.runs.get() + 1);
        let script = self.world.script.borrow().clone();
        script(Call {
            request,
            io,
            options: self.options.clone(),
        })
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Orchestrator {
    world: Rc<World>,
    options: Rc<OrchestratorOptions>,
}

impl DelegateOrchestrator for Orchestrator {
    fn set_unified_budget_manager(&self, _: Rc<UnifiedBudgetManager>) {}
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        self.world
            .seeded
            .borrow_mut()
            .push((chat_id.to_owned(), paths.to_vec()));
        // Like the real one: the entry lands in the store the manager shared.
        if let Some(store) = &self.options.authorized_paths_store {
            store
                .borrow_mut()
                .insert(chat_id.to_owned(), paths.to_vec());
        }
    }
    fn set_framework_prompt_generator(
        &self,
        _: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn select_runner(&self, _: RunnerMode) -> Result<Rc<dyn AgentRunner>, AppError> {
        Ok(Rc::new(Runner {
            world: self.world.clone(),
            options: self.options.clone(),
        }))
    }
    fn dispose(&self) -> Task<()> {
        self.world.disposed.set(self.world.disposed.get() + 1);
        let done: Task<()> = Task::pending();
        done.settle(());
        done
    }
}

struct Events(Rc<RefCell<Vec<LearningEvent>>>);

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        self.0.borrow_mut().push(event.clone());
    }
}

pub(super) struct Tool(pub(super) &'static str);

#[async_trait::async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        self.0.to_owned()
    }
    fn description(&self) -> String {
        format!("Mock tool: {}", self.0)
    }
    fn input_schema(&self) -> Object {
        Object::new()
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Ok(ToolExecutionResult {
            content: format!("{} result", self.0).into(),
            is_error: None,
            metadata: None,
        })
    }
}

impl ITool for Tool {}

pub(super) fn tools(names: &[&'static str]) -> Vec<Rc<dyn ITool>> {
    names
        .iter()
        .map(|name| Rc::new(Tool(name)) as Rc<dyn ITool>)
        .collect()
}

struct Once(RefCell<Option<Vec<u8>>>);

impl BodyStream for Once {
    fn read(&self) -> Task<Result<Option<Vec<u8>>, Thrown>> {
        let chunk: Task<Result<Option<Vec<u8>>, Thrown>> = Task::pending();
        chunk.settle(Ok(self.0.borrow_mut().take()));
        chunk
    }
    fn cancel(&self) -> Task<Result<(), Thrown>> {
        let done: Task<Result<(), Thrown>> = Task::pending();
        done.settle(Ok(()));
        done
    }
}

/// The providers' network: every request's URL and model, answered with a short text.
#[derive(Default)]
pub(super) struct Sink(pub(super) RefCell<Vec<(String, String)>>);

impl Fetch for Sink {
    fn fetch(&self, url: &str, init: RequestInit) -> Task<Result<Response, Thrown>> {
        let body = match &init.body {
            Some(FetchBody::Text(body)) => sb_js::json::parse(body).unwrap(),
            _ => panic!("a request without a text body"),
        };
        let model = body.get("model").and_then(|m| m.as_str()).unwrap();
        self.0
            .borrow_mut()
            .push((url.to_owned(), model.to_string_lossy()));
        let reply = if url.ends_with("/v1/messages") {
            r#"{"type":"message","role":"assistant","content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#
        } else {
            r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#
        };
        let done: Task<Result<Response, Thrown>> = Task::pending();
        done.settle(Ok(Response::new(
            200.0,
            Headers::from_init(&[("content-type".to_owned(), "application/json".to_owned())])
                .unwrap(),
            Some(Rc::new(Once(RefCell::new(Some(reply.into()))))),
        )));
        done
    }
}

// ─── the world of one case ───────────────────────────────────────────────────

pub(super) struct World {
    pub(super) script: RefCell<Script>,
    pub(super) runs: Cell<usize>,
    pub(super) disposed: Cell<usize>,
    pub(super) seeded: RefCell<Vec<(String, Vec<String>)>>,
    /// The options each sub-agent's orchestrator was made with.
    pub(super) made: RefCell<Vec<Rc<OrchestratorOptions>>>,
    pub(super) events: Rc<RefCell<Vec<LearningEvent>>>,
    pub(super) sink: Rc<Sink>,
    pub(super) health: ProviderHealthRegistry,
    pub(super) log: Rc<DelegationLog>,
    pub(super) tracker: Rc<AgentBudgetTracker>,
    pub(super) storage: Rc<DaemonStorage>,
    db: sb_sqlite::Db,
    _dir: tempfile::TempDir,
}

fn keys(names: &[&str]) -> HashMap<String, String> {
    names
        .iter()
        .map(|n| ((*n).to_owned(), ["sink-", n].concat()))
        .collect()
}

pub(super) fn credentials(names: &[&str]) -> Vec<(String, ProviderCredential)> {
    names
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                ProviderCredential {
                    api_key: Some(["sink-", name].concat()),
                    ..ProviderCredential::default()
                },
            )
        })
        .collect()
}

pub(super) fn api_keys(names: &[&str]) -> HashMap<String, String> {
    keys(names)
}

pub(super) fn world_with_health(health: PartialHealthConfig) -> Rc<World> {
    let dir = tempfile::TempDir::new().unwrap();
    let scratch = dir.path().to_string_lossy().into_owned();
    let db = sb_sqlite::Db::spawn().unwrap();
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), format!("{scratch}/daemon.db"))
            .with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    tracker.initialize().unwrap();
    let log = DelegationLog::new(db.clone(), storage.get_database().unwrap()).unwrap();
    Rc::new(World {
        script: RefCell::new(says(DONE)),
        runs: Cell::new(0),
        disposed: Cell::new(0),
        seeded: RefCell::default(),
        made: RefCell::default(),
        events: Rc::default(),
        sink: Rc::default(),
        health: ProviderHealthRegistry::new(health, Env::default()),
        log,
        tracker,
        storage,
        db,
        _dir: dir,
    })
}

pub(super) fn world() -> Rc<World> {
    world_with_health(PartialHealthConfig::default())
}

impl World {
    pub(super) fn run_with(&self, script: Script) {
        *self.script.borrow_mut() = script;
    }

    /// `new DelegationManager(buildManagerOpts(overrides))`.
    pub(super) fn manager(
        self: &Rc<Self>,
        overrides: impl FnOnce(&mut DelegationManagerOptions),
    ) -> Rc<DelegationManager> {
        let tiers: Vec<(ModelTier, String)> =
            TIERS.iter().map(|(t, s)| (*t, (*s).to_owned())).collect();
        let handle = self.storage.get_database().unwrap();
        let env = Env::from(sb_replay::tool_failure_env());
        let deps = ProviderDeps {
            env: env.clone(),
            http: self.sink.clone(),
            ..ProviderDeps::default()
        };
        let world = Rc::downgrade(self);
        let create_orchestrator: OrchestratorFactory = Rc::new(move |options| {
            let world = world.upgrade().unwrap();
            let options = Rc::new(options);
            world.made.borrow_mut().push(options.clone());
            Ok(Rc::new(Orchestrator { world, options }) as Rc<dyn DelegateOrchestrator>)
        });
        let mut options = DelegationManagerOptions {
            authorized_paths_store: None,
            framework_prompt_generator: None,
            config: DelegationConfig {
                enabled: true,
                max_depth: 2.0,
                max_concurrent_per_parent: 3.0,
                tiers: tiers.clone(),
                types: test_types(),
                verbosity: DelegationVerbosity::Quiet,
            },
            tier_router: Rc::new(TierRouter::new(&tiers, Some((self.db.clone(), handle))).unwrap()),
            delegation_log: self.log.clone(),
            event_bus: Rc::new(Events(self.events.clone())),
            budget_tracker: self.tracker.clone(),
            project_path: "/test/project".to_owned(),
            read_only: false,
            default_language: None,
            stream_initial_timeout_ms: None,
            stream_stall_timeout_ms: None,
            streaming_enabled: None,
            strada_deps: StradaDepsStatus::default(),
            strada_config: None,
            parent_tools: tools(&[
                "read_file",
                "search_code",
                "delegate_code_review",
                "delegate_analysis",
            ]),
            tool_metadata_by_name: Rc::new(RefCell::new(LinkedHashMap::new())),
            shared_orchestrator_deps: Default::default(),
            api_keys: keys(&["deepseek", "claude"]),
            provider_credentials: None,
            provider_base_urls: None,
            provider_models: None,
            provider_response_timeout_ms: None,
            preferences_db_path: None,
            verified_local_providers: Vec::new(),
            provider_chain: Vec::new(),
            chain_is_exhaustive: false,
            workspace_lease_manager: None,
            provider_router: None,
            vault_registry: None,
            vault_write_hook_budget_ms: None,
            rag_pipeline: None,
            model_intelligence: None,
            get_agent_budget_cap: None,
            env,
            provider_deps: deps,
            provider_db: self.db.clone(),
            provider_health: self.health.clone(),
            create_orchestrator,
        };
        overrides(&mut options);
        DelegationManager::new(options)
    }

    pub(super) fn history(&self) -> Vec<DelegationLogEntry> {
        self.log.get_history(Some(100.0)).unwrap()
    }

    /// `(agent, cost, model, tokens in, tokens out)` of every budget entry.
    pub(super) fn budget_rows(&self) -> Vec<Object> {
        let handle = self.storage.get_database().unwrap();
        self.db
            .with(&handle, |c| {
                sb_sqlite::all(
                    c,
                    "SELECT agent_id, cost_usd, model, tokens_in, tokens_out FROM budget_entries ORDER BY id",
                    &[],
                )
            })
            .unwrap()
    }

    /// The event names, as the original's bus names them.
    pub(super) fn completed_events(&self) -> Vec<bool> {
        self.events
            .borrow()
            .iter()
            .filter_map(|e| match e {
                LearningEvent::DelegationCompleted(e) => Some(e.success),
                _ => None,
            })
            .collect()
    }

    pub(super) fn failed_reasons(&self) -> Vec<String> {
        self.events
            .borrow()
            .iter()
            .filter_map(|e| match e {
                LearningEvent::DelegationFailed(e) => Some(e.reason.clone()),
                _ => None,
            })
            .collect()
    }
}

/// The error a delegation ended in.
pub(super) fn refused(result: Result<DelegationResult, AppError>) -> String {
    match result {
        Ok(result) => panic!("the delegation succeeded: {:?}", result.content),
        Err(error) => error.message,
    }
}

/// The original's quiet logger: a real `ProviderManager` cannot build a provider without one.
fn quiet_logger() {
    static LOGGER: std::sync::Once = std::sync::Once::new();
    LOGGER.call_once(|| {
        if sb_log::logger::get_logger().is_err() {
            let file = std::env::temp_dir().join(format!("delt1-{}.log", std::process::id()));
            sb_log::logger::create_logger("error", &file.to_string_lossy()).unwrap();
        }
    });
}

pub(super) fn run(test: impl AsyncFnOnce() + 'static) {
    quiet_logger();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test().await;
    })
    .unwrap();
}

/// On the machine's clock: for cases whose files and locks are the machine's.
pub(super) fn run_real(test: impl AsyncFnOnce() + 'static) {
    quiet_logger();
    sb_rt::run(async move { test().await }).unwrap();
}

// ─── leases ──────────────────────────────────────────────────────────────────

pub(super) fn clean_commit() -> WorkspaceCommitResult {
    WorkspaceCommitResult {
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
    }
}
