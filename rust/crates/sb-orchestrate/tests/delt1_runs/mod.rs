//! What the ported cases of a whole delegated run share: the real manager, orchestrator and runner
//! over real storage. Where the original mocks `createProvider` and `ProviderManager`, the
//! orchestrator is handed [`Scripted`] instead, through the manager's orchestrator factory.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{
    Orchestrator, OrchestratorChannel, OrchestratorOptions, WorkerToolMetadata,
};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DelegationConfig, DelegationMode, DelegationRequest, DelegationResult, DelegationTypeConfig,
    ModelTier,
};
use sb_contracts::agents::providers::provider_core_interface::{
    AssistantMessage, ConversationMessage, MessageContent, ProviderCapabilities, ProviderResponse,
    StopReason, TokenUsage, ToolCall, ToolDefinition, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_js::JsString;
use sb_js::json::{Object, Value, parse, stringify};
use sb_log::runtime_paths::Env;
use sb_net::net::{Fetch, RequestInit, Response, Thrown};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::DelegationLog;
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegationManager, DelegationManagerOptions, LeaseSource, OrchestratorFactory,
    orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_orchestrate::agents::multi::shared_orchestrator_deps::SharedOrchestratorDeps;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_selector::{
    ActiveInfo, AvailableProvider, PickedProviders,
};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_rt::{Task, date_now};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::RoutingProviders;

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

pub fn object(json: &str) -> Object {
    parse(json).unwrap().as_object().unwrap().clone()
}

// ─── the scripted model ──────────────────────────────────────────────────────

/// One call, as the provider received it.
pub struct Call {
    pub system: String,
    pub messages: Vec<ConversationMessage>,
    pub tools: Vec<String>,
    /// Input and output tokens the reply reported.
    pub usage: (f64, f64),
}

/// The words of one message: its text, the tool calls it made and the results it carries.
fn words(message: &ConversationMessage) -> String {
    match message {
        ConversationMessage::User(user) => match &user.content {
            UserContent::Text(text) => text.to_string_lossy(),
            UserContent::Blocks(blocks) => blocks
                .iter()
                .map(|block| match block {
                    MessageContent::Text { text } => text.to_string_lossy(),
                    MessageContent::ToolResult { content, .. } => content.to_string_lossy(),
                    _ => String::new(),
                })
                .collect::<Vec<_>>()
                .join("\n"),
        },
        ConversationMessage::Assistant(AssistantMessage {
            content,
            tool_calls,
            ..
        }) => {
            let calls: String = tool_calls
                .iter()
                .flatten()
                .map(|call| format!("\n{} {}", call.name, stringify(&call.input).unwrap()))
                .collect();
            format!("{}{calls}", content.to_string_lossy())
        }
    }
}

impl Call {
    pub fn transcript(&self) -> String {
        self.messages
            .iter()
            .map(words)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The text of the first user turn.
    pub fn first_turn(&self) -> String {
        self.messages
            .iter()
            .find(|m| m.role() == "user")
            .map(words)
            .unwrap_or_default()
    }

    pub fn planning(&self) -> bool {
        let last = self.messages.last().map(words).unwrap_or_default();
        format!("{}\n{last}", self.system).contains("## PLAN Phase")
    }

    pub fn offers(&self, tool: &str) -> bool {
        self.tools.iter().any(|name| name == tool)
    }

    /// Whether the run has made a tool call already.
    pub fn called_a_tool(&self) -> bool {
        self.messages.iter().any(|m| {
            matches!(m, ConversationMessage::Assistant(a)
                if a.tool_calls.as_ref().is_some_and(|calls| !calls.is_empty()))
        })
    }
}

/// What the script answers: a text, or one tool call.
pub enum Say {
    Text(&'static str),
    Owned(String),
    Tool(&'static str, String),
    Fail(&'static str),
}

pub type Script = Rc<dyn Fn(&Call, usize) -> Say>;

/// What a reply reports as `(input, output)` tokens.
pub type Usage = Rc<dyn Fn(&Call) -> (f64, f64)>;

/// What a case makes a call wait for before it is answered: `None` for a call it lets through.
pub type Gate =
    Rc<dyn Fn(&Call, &ProviderCallOptions) -> Option<LocalFuture<'static, Result<(), AppError>>>>;

pub struct Model {
    gate: RefCell<Option<Gate>>,
    script: RefCell<Script>,
    usage: RefCell<Usage>,
    pub name: &'static str,
    pub calls: RefCell<Vec<Rc<Call>>>,
}

impl Model {
    pub fn new(script: impl Fn(&Call, usize) -> Say + 'static) -> Rc<Self> {
        Self::named("deepseek", script)
    }

    pub fn named(name: &'static str, script: impl Fn(&Call, usize) -> Say + 'static) -> Rc<Self> {
        Rc::new(Model {
            gate: RefCell::default(),
            script: RefCell::new(Rc::new(script)),
            usage: RefCell::new(Rc::new(|_| (5.0, 5.0))),
            name,
            calls: RefCell::default(),
        })
    }

    pub fn set_script(&self, script: impl Fn(&Call, usize) -> Say + 'static) {
        *self.script.borrow_mut() = Rc::new(script);
    }

    pub fn set_gate(
        &self,
        gate: impl Fn(&Call, &ProviderCallOptions) -> Option<LocalFuture<'static, Result<(), AppError>>>
        + 'static,
    ) {
        *self.gate.borrow_mut() = Some(Rc::new(gate));
    }

    pub fn set_usage(&self, usage: impl Fn(&Call) -> (f64, f64) + 'static) {
        *self.usage.borrow_mut() = Rc::new(usage);
    }

    pub fn systems(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .map(|c| c.system.clone())
            .collect()
    }

    pub fn take(&self) -> Vec<Rc<Call>> {
        std::mem::take(&mut *self.calls.borrow_mut())
    }

    /// The provider as the orchestrator takes it.
    pub fn manager(self: &Rc<Self>) -> Rc<dyn EngineProviderManager> {
        Rc::new(Manager(self.clone()))
    }
}

struct Provider(Rc<Model>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        self.0.name.to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            max_tokens: 4096.0,
            streaming: false,
            structured_streaming: false,
            tool_calling: true,
            vision: false,
            system_prompt: true,
            ..ProviderCapabilities::default()
        }
    }

    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let model = &self.0;
        let mut call = Call {
            system: system_prompt.to_string_lossy(),
            messages,
            tools: tools.into_iter().map(|t| t.name).collect(),
            usage: (0.0, 0.0),
        };
        let gate = model.gate.borrow().clone();
        if let Some(gate) = gate
            && let Some(wait) = gate(&call, &options.unwrap_or_default())
        {
            wait.await?;
        }
        call.usage = (model.usage.borrow().clone())(&call);
        let made = model.calls.borrow().len();
        let script = model.script.borrow().clone();
        let say = script(&call, made);
        if let Say::Fail(message) = say {
            return Err(AppError::new(message));
        }
        let usage = call.usage;
        model.calls.borrow_mut().push(Rc::new(call));
        let (text, tool_calls) = match say {
            Say::Text(text) => (js(text), Vec::new()),
            Say::Owned(text) => (js(&text), Vec::new()),
            Say::Tool(name, input) => (
                js(""),
                vec![ToolCall {
                    id: Value::String(js(&format!("tc-{made}"))),
                    name: name.to_owned(),
                    input: parse(&input).unwrap(),
                    provider_metadata: None,
                }],
            ),
            Say::Fail(_) => unreachable!(),
        };
        let stop_reason = if tool_calls.is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        };
        Ok(ProviderResponse {
            text,
            tool_calls,
            stop_reason,
            usage: Some(TokenUsage {
                input_tokens: usage.0,
                output_tokens: usage.1,
                total_tokens: usage.0 + usage.1,
                ..TokenUsage::default()
            }),
            served_by: None,
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// The original's mocked `ProviderManager`.
struct Manager(Rc<Model>);

impl PickedProviders for Manager {
    fn chooses_models(&self) -> Option<bool> {
        Some(false)
    }

    fn get_active_info(&self, _: &str) -> Result<Option<ActiveInfo>, AppError> {
        Ok(Some(ActiveInfo {
            provider_name: Some(self.0.name.to_owned()),
            model: Some("deepseek-chat".to_owned()),
            selection_mode: None,
        }))
    }

    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: self.0.name.to_owned(),
            default_model: Some("deepseek-chat".to_owned()),
        }])
    }
}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(Rc::new(Provider(self.0.clone())))
    }

    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(Rc::new(Provider(self.0.clone()))))
    }

    fn get_primary_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(Rc::new(Provider(self.0.clone()))))
    }
}

impl EngineProviderManager for Manager {}

/// The product's factory, over the scripted model; `extra` is what a case adds to the options.
pub fn factory(
    model: &Rc<Model>,
    extra: impl Fn(&mut OrchestratorOptions) + 'static,
) -> OrchestratorFactory {
    let model = model.clone();
    let product = orchestrator_factory();
    Rc::new(move |mut options| {
        options.provider_manager = model.manager();
        extra(&mut options);
        product(options)
    })
}

/// An orchestrator of its own, over the same scripted model: the original's root.
pub fn root_orchestrator(
    model: &Rc<Model>,
    project: &str,
    tools: Vec<Rc<dyn ITool>>,
    metadata: LinkedHashMap<String, WorkerToolMetadata>,
    shared: &SharedOrchestratorDeps,
) -> Rc<Orchestrator> {
    let channel: Rc<dyn OrchestratorChannel> = Rc::new(
        sb_orchestrate::agents::multi::delegation::capture_channel::CaptureChannel::default(),
    );
    let mut o = OrchestratorOptions::new(
        model.manager(),
        tools,
        channel,
        project.to_owned(),
        health(),
    );
    shared.apply(&mut o);
    o.tool_metadata_record = metadata.into_iter().collect();
    o.require_confirmation = false;
    o.read_only = false;
    o.streaming_enabled = Some(false);
    o.strada_deps = Some(StradaDepsStatus::default());
    Orchestrator::new(o).unwrap()
}

fn health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(Default::default(), Env::default())
}

// ─── tools ───────────────────────────────────────────────────────────────────

type Execute = Rc<dyn Fn(Object, ToolContext) -> LocalFuture<'static, (String, bool)>>;

/// A tool of the parent's.
pub struct Tool {
    name: &'static str,
    description: &'static str,
    schema: Object,
    execute: Execute,
}

impl Tool {
    #[allow(clippy::new_ret_no_self)] // as a tool, not as this
    pub fn new(
        name: &'static str,
        description: &'static str,
        schema: &str,
        execute: impl Fn(Object, ToolContext) -> LocalFuture<'static, (String, bool)> + 'static,
    ) -> Rc<dyn ITool> {
        Rc::new(Tool {
            name,
            description,
            schema: object(schema),
            execute: Rc::new(execute),
        })
    }
}

/// An answer that needs no waiting.
pub fn answer(content: String) -> LocalFuture<'static, (String, bool)> {
    Box::pin(async move { (content, false) })
}

#[async_trait::async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        self.name.to_owned()
    }
    fn description(&self) -> String {
        self.description.to_owned()
    }
    fn input_schema(&self) -> Object {
        self.schema.clone()
    }
    async fn execute(
        &self,
        input: Object,
        context: ToolContext,
    ) -> Result<ToolExecutionResult, AppError> {
        let (content, failed) = (self.execute)(input, context).await;
        Ok(ToolExecutionResult {
            content: js(&content),
            is_error: failed.then_some(true),
            metadata: None,
        })
    }
}

impl ITool for Tool {}

pub fn read_only(names: &[&str]) -> LinkedHashMap<String, WorkerToolMetadata> {
    names
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                WorkerToolMetadata {
                    read_only: Some(true),
                    ..WorkerToolMetadata::default()
                },
            )
        })
        .collect()
}

// ─── the deployment ──────────────────────────────────────────────────────────

struct NoNetwork;

impl Fetch for NoNetwork {
    fn fetch(&self, url: &str, _: RequestInit) -> Task<Result<Response, Thrown>> {
        panic!("a request left the test: {url}");
    }
}

pub struct Rig {
    pub tmp: tempfile::TempDir,
    /// The temporary folder, as it is written (on macOS a link).
    pub base: String,
    pub db: sb_sqlite::Db,
    pub storage: Rc<DaemonStorage>,
    pub tracker: Rc<AgentBudgetTracker>,
    pub log: Rc<DelegationLog>,
}

/// What the manager of a case is built with; [`Rig::setup`] is bootstrap's with every hook off.
pub struct Setup {
    pub types: Vec<DelegationTypeConfig>,
    pub project: String,
    pub parent_tools: Vec<Rc<dyn ITool>>,
    pub metadata: Rc<RefCell<LinkedHashMap<String, WorkerToolMetadata>>>,
    pub shared: SharedOrchestratorDeps,
    pub factory: OrchestratorFactory,
    pub read_only: bool,
    pub rag: Option<Rc<dyn sb_contracts::rag::traits::IRAGPipeline>>,
    pub vaults: Option<sb_agent::agents::orchestrator::VaultRegistry>,
    pub leases: Option<Rc<dyn LeaseSource>>,
    pub api_key_of: &'static str,
}

pub fn types(name: &str, max_iterations: f64) -> Vec<DelegationTypeConfig> {
    vec![DelegationTypeConfig {
        name: name.to_owned(),
        tier: ModelTier::Cheap,
        timeout_ms: 60_000.0,
        max_iterations,
        system_prompt: None,
    }]
}

/// Bootstrap's shared deps with every optional hook off.
pub fn hooks_off() -> SharedOrchestratorDeps {
    SharedOrchestratorDeps {
        autonomous_default_enabled: Some(false),
        autonomous_default_hours: Some(24.0),
        conformance_enabled: Some(false),
        progress_assessment_enabled: Some(false),
        ..SharedOrchestratorDeps::default()
    }
}

impl Rig {
    pub fn new(project: &str) -> Self {
        let tmp = tempfile::TempDir::new().unwrap();
        let base = tmp.path().to_string_lossy().into_owned();
        std::fs::create_dir_all(format!("{base}/{project}")).unwrap();
        let db = sb_sqlite::Db::spawn().unwrap();
        let storage = Rc::new(
            DaemonStorage::new(db.clone(), format!("{base}/daemon.db"))
                .with_strada_home(format!("{base}/home")),
        );
        storage.initialize().unwrap();
        let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
        tracker.initialize().unwrap();
        let log = DelegationLog::new(db.clone(), storage.get_database().unwrap()).unwrap();
        Rig {
            tmp,
            base,
            db,
            storage,
            tracker,
            log,
        }
    }

    pub fn path(&self, rel: &str) -> String {
        format!("{}/{rel}", self.base)
    }

    pub fn setup(&self, project: &str, model: &Rc<Model>) -> Setup {
        Setup {
            types: types("code_review", 10.0),
            project: self.path(project),
            parent_tools: Vec::new(),
            metadata: Rc::default(),
            shared: hooks_off(),
            factory: factory(model, |_| {}),
            read_only: false,
            rag: None,
            vaults: None,
            leases: None,
            api_key_of: "deepseek",
        }
    }

    pub fn manager(&self, setup: Setup) -> Rc<DelegationManager> {
        let spec = format!("{}:deepseek-chat", setup.api_key_of);
        let tiers: Vec<(ModelTier, String)> = [
            ModelTier::Local,
            ModelTier::Cheap,
            ModelTier::Standard,
            ModelTier::Premium,
        ]
        .into_iter()
        .map(|tier| (tier, spec.clone()))
        .collect();
        let env = Env::default();
        let handle = self.storage.get_database().unwrap();
        DelegationManager::new(DelegationManagerOptions {
            authorized_paths_store: None,
            framework_prompt_generator: None,
            config: DelegationConfig {
                enabled: true,
                max_depth: 3.0,
                max_concurrent_per_parent: 3.0,
                tiers: tiers.clone(),
                types: setup.types,
                verbosity: DelegationVerbosity::Quiet,
            },
            tier_router: Rc::new(TierRouter::new(&tiers, Some((self.db.clone(), handle))).unwrap()),
            delegation_log: self.log.clone(),
            event_bus: Rc::new(Silent),
            budget_tracker: self.tracker.clone(),
            project_path: setup.project,
            read_only: setup.read_only,
            default_language: None,
            stream_initial_timeout_ms: None,
            stream_stall_timeout_ms: None,
            streaming_enabled: Some(false),
            strada_deps: StradaDepsStatus::default(),
            strada_config: None,
            parent_tools: setup.parent_tools,
            tool_metadata_by_name: setup.metadata,
            shared_orchestrator_deps: setup.shared,
            // Built from two pieces: no committed text looks like a key.
            api_keys: HashMap::from([(setup.api_key_of.to_owned(), ["test-", "key"].concat())]),
            provider_credentials: None,
            provider_base_urls: None,
            provider_models: None,
            provider_response_timeout_ms: None,
            preferences_db_path: Some(format!("{}/prefs", self.base)),
            verified_local_providers: Vec::new(),
            provider_chain: Vec::new(),
            chain_is_exhaustive: false,
            workspace_lease_manager: setup.leases,
            provider_router: None,
            vault_registry: setup.vaults,
            vault_write_hook_budget_ms: None,
            rag_pipeline: setup.rag,
            model_intelligence: None,
            get_agent_budget_cap: None,
            env: env.clone(),
            provider_deps: ProviderDeps {
                http: Rc::new(NoNetwork),
                env: env.clone(),
                spawn_sync: ProviderDeps::default().spawn_sync,
            },
            provider_db: self.db.clone(),
            provider_health: health(),
            create_orchestrator: setup.factory,
        })
    }

    /// The rows of a table of `daemon.db`, as JSON.
    pub fn daemon_rows(&self, sql: &str) -> Vec<Value> {
        let handle = self.storage.get_database().unwrap();
        let sql = sql.to_owned();
        self.db
            .with(&handle, move |c| sb_sqlite::all(c, &sql, &[]))
            .unwrap()
            .into_iter()
            .map(Value::Object)
            .collect()
    }
}

struct Silent;

impl sb_rt::Emit<sb_contracts::core::event_bus::LearningEvent> for Silent {
    fn emit(&self, _: &sb_contracts::core::event_bus::LearningEvent) {}
}

pub fn request(kind: &str, task: &str) -> DelegationRequest {
    DelegationRequest {
        r#type: kind.to_owned(),
        task: js(task),
        context: None,
        parent_agent_id: "parent-001".to_owned(),
        depth: 0.0,
        mode: DelegationMode::Sync,
        tool_context: ToolContext::default(),
        budget_slice: None,
    }
}

pub async fn delegate(
    manager: &Rc<DelegationManager>,
    task: &str,
) -> Result<DelegationResult, AppError> {
    manager.delegate(request("code_review", task)).await
}

pub fn run(test: impl AsyncFnOnce() + 'static) {
    logged();
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        test().await;
    })
    .unwrap();
}

/// A logger of its own, to a file and no console.
pub fn logged() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("sb-delt1-log-{}", std::process::id()));
        sb_log::logger::create_logger_with_console(
            "error",
            &dir.join("delt1.log").to_string_lossy(),
            Box::new(std::io::sink()),
        )
        .unwrap();
    });
}

pub fn now() -> f64 {
    date_now()
}

pub mod learning;

// ─── a run of the root's ─────────────────────────────────────────────────────

struct Quiet(sb_rt::AbortSignal);

impl sb_kernel::agent_core::runner::agent_runner::IOStrategy for Quiet {
    fn mode(&self) -> sb_kernel::agent_core::runner::agent_runner::RunnerMode {
        sb_kernel::agent_core::runner::agent_runner::RunnerMode::Background
    }
    fn on_event(
        &self,
        _: sb_contracts::agent_core::events::agent_event::ProgressInput,
    ) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn deliver_final(
        &self,
        _: &JsString,
        _: &sb_contracts::agents::agent_state::AgentState,
    ) -> Result<(), sb_rt::Thrown> {
        Ok(())
    }
    fn external_signal(&self) -> sb_rt::AbortSignal {
        self.0.clone()
    }
}

/// One background run of one epoch on `orchestrator`, then its disposal.
pub async fn background_run(
    orchestrator: Rc<Orchestrator>,
    prompt: &str,
    chat_id: &str,
    user_id: &str,
) {
    use sb_kernel::agent_core::runner::agent_runner::{AgentRunRequest, RunnerMode};

    let shell = sb_agent::agents::orchestrator::EngineShell(orchestrator.clone());
    let runner = sb_engine::agent_core::runner::runner_factory::select_agent_runner(
        &shell,
        RunnerMode::Background,
    )
    .unwrap();
    let request = AgentRunRequest {
        prompt: js(prompt),
        chat_id: chat_id.to_owned(),
        channel_type: "cli".to_owned(),
        conversation_id: None,
        user_id: Some(user_id.to_owned()),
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
        worker_mode: None,
        on_usage: None,
        interactive_session: None,
        max_epochs: Some(1.0),
        parent_clock_view: None,
        child_budget: None,
    };
    let controller = sb_rt::AbortController::new();
    let signal = controller.signal();
    sb_rt::start(runner.run(request, Rc::new(Quiet(signal.clone()))))
        .await
        .unwrap();
    orchestrator.dispose().await;
}

/// The budget crate's own store of the ledger.
#[path = "../../../sb-budget/tests/common/daemon_storage.rs"]
#[allow(dead_code, unused_imports, clippy::unwrap_used, clippy::expect_used)]
pub mod budget_store;
