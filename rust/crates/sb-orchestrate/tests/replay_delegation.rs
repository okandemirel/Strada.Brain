//! Whole delegations recorded from the original (`record-delegation.ts`): the real manager,
//! orchestrator, ledger, delegation log and tier router, with a provider answered in this process
//! and a scripted workspace lease.
#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Mutex, PoisonError};

use hashlink::LinkedHashMap;
use sb_agent::agents::orchestrator::{FrameworkKnowledge, WorkerToolMetadata};
use sb_budget::budget::unified_budget_manager::UnifiedBudgetManager;
use sb_engine::agent_core::runner::agent_runner::{AgentRunner, RunnerMode};
use sb_config::config::config_types::types::providers::{AnthropicAuthMode, OpenAiAuthMode};
use sb_config::config::model_selection_settings::{ModelSelectionConfig, ModelSelectionMode};
use sb_config::config::strada_deps::StradaDepsStatus;
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agents::multi::delegation::delegation_types::{
    DEFAULT_DELEGATION_TYPES, DelegationConfig, DelegationMode, DelegationRequest,
    DelegationResult, DelegationTypeConfig, ModelTier,
};
use sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult;
use sb_contracts::agents::multi::workspace_lease_manager::{WorkspaceLease, WorkspaceLeaseKind};
use sb_contracts::agents::tools::tool_core_interface::{
    IToolBase, ToolContext, ToolExecutionResult,
};
use sb_contracts::agents::tools::tool_interface::ITool;
use sb_contracts::config::subsystem_config_types::DelegationVerbosity;
use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_js::JsString;
use sb_js::json::{Object, Value, parse};
use sb_kernel::agent_core::control::budget::create_budget;
use sb_kernel::agent_core::routing::routing_presets::routing_preset;
use sb_log::logger::{get_log_ring_buffer, get_logger_safe};
use sb_net::net::{BodyStream, Fetch, Headers, RequestInit, Response, Thrown};
use sb_orchestrate::agents::multi::agent_budget_tracker::AgentBudgetTracker;
use sb_orchestrate::agents::multi::delegation::delegation_log::{
    DelegationCompletion, DelegationLog, DelegationStart,
};
use sb_orchestrate::agents::multi::delegation::delegation_manager::{
    DelegateOrchestrator, DelegationManager, DelegationManagerOptions, LeaseSource,
    OrchestratorFactory, orchestrator_factory,
};
use sb_orchestrate::agents::multi::delegation::delegation_tool::{
    DelegationParent, DelegationTool,
};
use sb_orchestrate::agents::multi::delegation::swarm_tool::SwarmTool;
use sb_orchestrate::agents::multi::delegation::tier_router::TierRouter;
use sb_providers::agents::providers::openai::ProviderDeps;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::provider_knowledge::{
    ModelCapabilitySnapshot, ModelIntelligenceLookup,
};
use sb_providers::agents::providers::provider_registry::{ProbeProvider, ProviderCredential};
use sb_providers::agents::providers::selection::model_chooser::{ChooserDeps, RosterChooser};
use sb_providers::agents::providers::selection::model_roster::ModelRosterStore;
use sb_providers::agents::providers::selection::model_selector::{
    ModelSelector, install_model_selector,
};
use sb_providers::agents::providers::selection::owner_limits::{
    OwnerLimits, OwnerLimitsDeps, PriceOf,
};
use sb_providers::agents::providers::selection::probe_seats::{ConfiguredSeat, ProbeSeats};
use sb_records::daemon::daemon_storage::DaemonStorage;
use sb_replay::{Outcome, assert_replay};
use sb_rt::{AbortController, AbortReason, Emit, Task, date_now, set_timeout, start};
use sb_security::security::browser_security::FetchBody;
use sb_values::common::cost_model::ModelRates;
use sb_workspace::agents::multi::workspace_lease_manager::WorkspaceLeaseRequest;

#[path = "delegation_world/deployment.rs"]
mod deployment;
use deployment::{Catalog, LOG_MARK, Sink, couples, install_selection, logged, pairs, tool_result};

const PARENT_TOOLS: [&str; 5] = [
    "file_read",
    "file_write",
    "delegate_code_review",
    "swarm_dispatch",
    "grep_search",
];

const LEDGER_REFUSES: &str = "CREATE TRIGGER ledger_refuses BEFORE INSERT ON budget_entries BEGIN SELECT RAISE(ABORT, 'database is locked'); END";

fn s(text: &str) -> Value {
    Value::String(JsString::from(text))
}

fn obj(entries: Vec<(&str, Value)>) -> Value {
    let mut object = Object::new();
    for (key, value) in entries {
        object.insert(key, value);
    }
    Value::Object(object)
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(|t| t.to_string_lossy())
}

fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], |a| a)
}

fn strings(v: &Value, key: &str) -> Vec<String> {
    list(v, key)
        .iter()
        .filter_map(|x| x.as_str().map(|t| t.to_string_lossy()))
        .collect()
}

fn names(items: &[String]) -> Value {
    Value::Array(items.iter().map(|t| s(t)).collect())
}

type Trace = Rc<RefCell<Vec<Value>>>;

// ─── the provider, answered here ─────────────────────────────────────────────

/// Cancels the caller or shuts the manager down from inside the seam named.
#[derive(Default)]
struct Inject {
    at: Option<String>,
    how: String,
    fired: Cell<bool>,
    controller: RefCell<Option<AbortController>>,
    manager: RefCell<Option<Rc<DelegationManager>>>,
    settle: Cell<Option<f64>>,
    report: RefCell<Option<Task<Value>>>,
}

impl Inject {
    fn fire(&self, point: &str) {
        if self.fired.get() || self.at.as_deref() != Some(point) {
            return;
        }
        self.fired.set(true);
        if self.how == "cancel" {
            let controller = self.controller.borrow().clone().unwrap();
            controller.abort(AbortReason::Aborted);
        } else {
            let manager = self.manager.borrow().clone().unwrap();
            *self.report.borrow_mut() = Some(shut_down(&manager, self.settle.get()));
        }
    }
}

fn shut_down(manager: &Rc<DelegationManager>, settle: Option<f64>) -> Task<Value> {
    let done: Task<Value> = Task::pending();
    let settled = done.clone();
    start(manager.shutdown_and_report(settle)).react(move |report| {
        let report = report.as_ref().unwrap();
        settled.settle(obj(vec![
            ("cancelled", Value::Number(report.cancelled as f64)),
            (
                "stillCommitting",
                Value::Number(report.still_committing as f64),
            ),
        ]));
    });
    done
}

// ─── the collaborators ───────────────────────────────────────────────────────

struct Tool(&'static str);

#[async_trait::async_trait(?Send)]
impl IToolBase for Tool {
    fn name(&self) -> String {
        self.0.to_owned()
    }
    fn description(&self) -> String {
        format!("The {} tool.", self.0)
    }
    fn input_schema(&self) -> Object {
        let mut schema = Object::new();
        schema.insert("type", s("object"));
        schema.insert("properties", obj(Vec::new()));
        schema
    }
    async fn execute(&self, _: Object, _: ToolContext) -> Result<ToolExecutionResult, AppError> {
        Err(AppError::new("the recordings run no tool"))
    }
}

impl ITool for Tool {}

struct Events(Trace, Rc<Inject>);

impl Emit<LearningEvent> for Events {
    fn emit(&self, event: &LearningEvent) {
        let tier = |t: ModelTier| s(t.as_str());
        let entry = match event {
            LearningEvent::DelegationStarted(e) => obj(vec![
                ("name", s("delegation:started")),
                ("parentAgentId", s(&e.parent_agent_id)),
                ("subAgentId", s(&e.sub_agent_id)),
                ("type", s(&e.r#type)),
                ("tier", tier(e.tier)),
                ("model", s(&e.model)),
                ("depth", Value::Number(e.depth)),
                ("mode", s("sync")),
                ("timestamp", Value::Number(e.timestamp)),
            ]),
            LearningEvent::DelegationCompleted(e) => obj(vec![
                ("name", s("delegation:completed")),
                ("parentAgentId", s(&e.parent_agent_id)),
                ("subAgentId", s(&e.sub_agent_id)),
                ("type", s(&e.r#type)),
                ("tier", tier(e.tier)),
                ("model", s(&e.model)),
                ("success", Value::Bool(e.success)),
                ("durationMs", Value::Number(e.duration_ms)),
                ("costUsd", Value::Number(e.cost_usd)),
                ("escalated", Value::Bool(e.escalated)),
                ("timestamp", Value::Number(e.timestamp)),
            ]),
            LearningEvent::DelegationFailed(e) => {
                let mut fields = vec![
                    ("name", s("delegation:failed")),
                    ("parentAgentId", s(&e.parent_agent_id)),
                    ("subAgentId", s(&e.sub_agent_id)),
                    ("type", s(&e.r#type)),
                    ("reason", s(&e.reason)),
                ];
                if let Some(original) = e.original_tier {
                    fields.push(("originalTier", tier(original)));
                }
                fields.push(("timestamp", Value::Number(e.timestamp)));
                obj(fields)
            }
            _ => return,
        };
        let name = text(&entry, "name").unwrap();
        self.0.borrow_mut().push(entry);
        self.1.fire(name.trim_start_matches("delegation:"));
    }
}

/// A durable write of the lease: in a stored run, a change on disk between two crash points.
fn durable(stored: bool, name: &str, effect: impl FnOnce()) {
    sb_replay::crash::point(&format!("before lease {name}"));
    if stored {
        effect();
    }
    sb_replay::crash::point(&format!("after lease {name}"));
}

struct Lease {
    stored: bool,
    inject: Rc<Inject>,
    commit_delay: Option<f64>,
    script: Value,
    path: String,
    root: String,
    calls: Trace,
}

#[async_trait::async_trait(?Send)]
impl WorkspaceLease for Lease {
    fn id(&self) -> String {
        "lease".to_owned()
    }
    fn kind(&self) -> WorkspaceLeaseKind {
        WorkspaceLeaseKind::TempCopy
    }
    fn source_root(&self) -> String {
        self.root.clone()
    }
    fn lease_root(&self) -> String {
        self.root.clone()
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
        self.calls.borrow_mut().push(obj(vec![("op", s("commit"))]));
        self.inject.fire("commit");
        durable(self.stored, "commit", || {
            std::fs::write(format!("{}/published.txt", self.root), "published").unwrap();
        });
        if let Some(delay) = self.commit_delay {
            let waited: Task<()> = Task::pending();
            let done = waited.clone();
            set_timeout(delay, move || done.settle(()));
            waited.await;
        }
        if let Some(message) = text(&self.script, "throws") {
            return Err(AppError::new(message));
        }
        let conflicts = strings(&self.script, "conflicts");
        Ok(WorkspaceCommitResult {
            written: strings(&self.script, "written"),
            quarantined: num(&self.script, "quarantined").unwrap_or(conflicts.len() as f64),
            conflicts,
            removed: strings(&self.script, "removed"),
            failed: strings(&self.script, "failed"),
            conflicts_quarantined_under: text(&self.script, "under"),
            refused_system_owned: None,
            refused_framework_package: None,
            deleted: Vec::new(),
            captures_pruned: None,
            commits_replayed: None,
            change_review: None,
        })
    }
    async fn release(&self) -> Result<(), AppError> {
        self.calls
            .borrow_mut()
            .push(obj(vec![("op", s("release"))]));
        self.inject.fire("release");
        durable(self.stored, "release", || {
            let _ = std::fs::remove_dir_all(&self.path);
        });
        Ok(())
    }
}

struct Leases {
    stored: bool,
    inject: Rc<Inject>,
    commit_delay: Option<f64>,
    script: Value,
    path: String,
    root: String,
    calls: Trace,
}

impl LeaseSource for Leases {
    fn acquire_lease(
        &self,
        request: WorkspaceLeaseRequest,
    ) -> LocalFuture<'static, Result<Rc<dyn WorkspaceLease>, AppError>> {
        let mut call = vec![
            ("op", s("acquire")),
            ("label", s(request.label.as_deref().unwrap_or_default())),
            ("forceTempCopy", Value::Bool(request.force_temp_copy)),
        ];
        call.extend(request.source_root.map(|root| ("sourceRoot", s(&root))));
        self.calls.borrow_mut().push(obj(call));
        self.inject.fire("acquire");
        durable(self.stored, "acquire", || {
            std::fs::create_dir_all(&self.path).unwrap();
        });
        let lease: Rc<dyn WorkspaceLease> = Rc::new(Lease {
            inject: self.inject.clone(),
            stored: self.stored,
            commit_delay: self.commit_delay,
            script: self.script.clone(),
            path: self.path.clone(),
            root: self.root.clone(),
            calls: self.calls.clone(),
        });
        Box::pin(std::future::ready(Ok(lease)))
    }
    fn dispose(&self) -> LocalFuture<'static, ()> {
        self.calls
            .borrow_mut()
            .push(obj(vec![("op", s("dispose"))]));
        Box::pin(std::future::ready(()))
    }
}

struct Clock;

impl RunClockView for Clock {
    fn now(&self) -> f64 {
        date_now()
    }
    fn remaining_task_ms(&self) -> f64 {
        f64::INFINITY
    }
}

struct Caller(Rc<dyn Budget>);

impl ParentRun for Caller {
    fn signal(&self) -> sb_rt::AbortSignal {
        AbortController::new().signal().clone()
    }
    fn budget(&self) -> Rc<dyn Budget> {
        self.0.clone()
    }
    fn clock_view(&self) -> Rc<dyn RunClockView> {
        Rc::new(Clock)
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

// ─── one scenario ────────────────────────────────────────────────────────────

fn tier_of(name: &str) -> ModelTier {
    match name {
        "local" => ModelTier::Local,
        "cheap" => ModelTier::Cheap,
        "standard" => ModelTier::Standard,
        "premium" => ModelTier::Premium,
        other => panic!("unknown tier {other}"),
    }
}

fn result_value(result: &DelegationResult) -> Value {
    let m = &result.metadata;
    let mut metadata = vec![
        ("model", s(&m.model)),
        ("tier", s(m.tier.as_str())),
        ("costUsd", Value::Number(m.cost_usd)),
        ("durationMs", Value::Number(m.duration_ms)),
        ("toolsUsed", names(&m.tools_used)),
        ("escalated", Value::Bool(m.escalated)),
    ];
    if let Some(from) = m.escalated_from {
        metadata.push(("escalatedFrom", s(from.as_str())));
    }
    if let Some(commit) = &m.commit {
        let mut fields = vec![
            ("written", Value::Number(commit.written)),
            ("conflicts", names(&commit.conflicts)),
            ("failed", names(&commit.failed)),
            ("removed", names(&commit.removed)),
        ];
        fields.push((
            "quarantinedUnder",
            commit.quarantined_under.as_deref().map_or(Value::Null, s),
        ));
        metadata.push(("commit", obj(fields)));
    }
    obj(vec![
        ("content", Value::String(result.content.clone())),
        ("metadata", obj(metadata)),
    ])
}

fn rows(db: &sb_sqlite::Db, handle: &sb_sqlite::Handle, sql: &'static str) -> Vec<Value> {
    db.with(handle, move |c| sb_sqlite::all(c, sql, &[]))
        .unwrap()
        .into_iter()
        .map(Value::Object)
        .collect()
}

/// One scenario over the stores in `scratch`. `stored`: the folder outlives the run, the lease
/// writes on disk and every time reads 0.
pub async fn scenario(input: Value, scratch: String, stored: bool) -> Value {
    let base = date_now();
    let answers: VecDeque<Value> = match input.get("answers") {
        Some(_) => list(&input, "answers").iter().cloned().collect(),
        None => VecDeque::from([obj(vec![("text", s("Done."))])]),
    };
    let inject = Rc::new(Inject {
        at: input.get("inject").and_then(|i| text(i, "at")),
        how: input
            .get("inject")
            .and_then(|i| text(i, "how"))
            .unwrap_or_default(),
        ..Inject::default()
    });
    inject.settle.set(num(&input, "settleMs"));
    let asked: Trace = Trace::default();
    let events: Trace = Trace::default();
    let lease_calls: Trace = Trace::default();

    let db = sb_sqlite::Db::spawn().unwrap();
    let path = format!("{scratch}/daemon.db");
    let storage = Rc::new(
        DaemonStorage::new(db.clone(), path.clone()).with_strada_home(format!("{scratch}/home")),
    );
    storage.initialize().unwrap();
    let tracker = Rc::new(AgentBudgetTracker::new(storage.clone()));
    tracker.initialize().unwrap();
    let handle = storage.get_database().unwrap();
    let log = DelegationLog::new(db.clone(), handle.clone()).unwrap();
    if input.get("ledgerRefuses").is_some() {
        db.with(&handle, |c| sb_sqlite::exec(c, LEDGER_REFUSES))
            .unwrap();
    }
    for status in strings(&input, "history") {
        let id = log
            .start(&DelegationStart {
                parent_agent_id: "parent-1".to_owned(),
                sub_agent_id: format!("old-{status}"),
                r#type: "code_review".to_owned(),
                model: "m".to_owned(),
                tier: "cheap".to_owned(),
                depth: 0.0,
            })
            .unwrap();
        if status == "timeout" {
            log.timeout(id, Some(60_000.0), Some(0.0)).unwrap();
        } else {
            log.complete(
                id,
                &DelegationCompletion {
                    duration_ms: 1000.0,
                    cost_usd: 0.0,
                    result_summary: JsString::from("ok"),
                    ..DelegationCompletion::default()
                },
            )
            .unwrap();
        }
        sb_rt::pass_virtual_time(1000);
    }

    let tiers: Vec<(ModelTier, String)> = ["local", "cheap", "standard", "premium"]
        .iter()
        .map(|name| {
            let spec = input
                .get("tiers")
                .and_then(|t| text(t, name))
                .unwrap_or_else(|| format!("groq:model-{name}"));
            (tier_of(name), spec)
        })
        .collect();
    let router = TierRouter::new(&tiers, Some((db.clone(), handle.clone()))).unwrap();
    let types: Vec<DelegationTypeConfig> = match input.get("types") {
        Some(_) => list(&input, "types")
            .iter()
            .map(|t| DelegationTypeConfig {
                name: text(t, "name").unwrap(),
                tier: tier_of(&text(t, "tier").unwrap()),
                timeout_ms: num(t, "timeoutMs").unwrap(),
                max_iterations: num(t, "maxIterations").unwrap(),
                system_prompt: t.get("systemPrompt").and_then(Value::as_str).cloned(),
            })
            .collect(),
        None => DEFAULT_DELEGATION_TYPES.clone(),
    };

    for (kind, tier) in couples(&input, "overrides") {
        router.set_override(&kind, tier_of(&tier)).unwrap();
    }
    let env = sb_log::runtime_paths::Env::default();
    let health = ProviderHealthRegistry::new(Default::default(), env.clone());
    for (method, provider) in couples(&input, "health") {
        match method.as_str() {
            "recordQuotaExhausted" => health.record_quota_exhausted(&provider, "refused"),
            "recordOverloaded" => health.record_overloaded(&provider, "refused"),
            "recordOverloadedShort" => health.record_overloaded_short(&provider, "refused"),
            "recordFailure" => health.record_failure(&provider, "refused"),
            other => panic!("health {other}"),
        }
    }
    if !stored {
        let _ = get_logger_safe().info(LOG_MARK, None);
    }
    let uninstall =
        (input.get("selection") == Some(&Value::Bool(true))).then(|| install_selection(&db));
    let credentials = match input.get("credentials") {
        Some(given) => given
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, c)| {
                let credential = ProviderCredential {
                    api_key: text(c, "apiKey"),
                    anthropic_auth_mode: text(c, "anthropicAuthMode")
                        .map(|_| AnthropicAuthMode::ClaudeSubscription),
                    anthropic_auth_token: text(c, "anthropicAuthToken"),
                    openai_auth_mode: text(c, "openaiAuthMode")
                        .map(|_| OpenAiAuthMode::ChatgptSubscription),
                    openai_chatgpt_auth_file: text(c, "openaiChatgptAuthFile"),
                    openai_subscription_access_token: text(c, "openaiSubscriptionAccessToken"),
                    openai_subscription_account_id: text(c, "openaiSubscriptionAccountId"),
                };
                (name.to_string_lossy(), credential)
            })
            .collect(),
        None => vec![(
            "groq".to_owned(),
            ProviderCredential {
                api_key: Some(["sink", "-key"].concat()),
                ..ProviderCredential::default()
            },
        )],
    };
    let metadata: LinkedHashMap<String, WorkerToolMetadata> = PARENT_TOOLS
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                WorkerToolMetadata {
                    read_only: Some(*name != "file_write"),
                    ..WorkerToolMetadata::default()
                },
            )
        })
        .collect();
    let lease_path = format!("{scratch}/lease");
    let cap = num(&input, "cap");
    let kinds = types.clone();
    let manager = DelegationManager::new(DelegationManagerOptions {
        authorized_paths_store: None,
        framework_prompt_generator: None,
        config: DelegationConfig {
            enabled: true,
            max_depth: 2.0,
            max_concurrent_per_parent: num(&input, "maxConcurrent").unwrap_or(3.0),
            tiers,
            types,
            verbosity: DelegationVerbosity::Normal,
        },
        tier_router: Rc::new(router),
        delegation_log: log,
        event_bus: Rc::new(Events(events.clone(), inject.clone())),
        budget_tracker: tracker.clone(),
        project_path: scratch.clone(),
        read_only: false,
        default_language: None,
        stream_initial_timeout_ms: None,
        stream_stall_timeout_ms: None,
        streaming_enabled: Some(false),
        strada_deps: StradaDepsStatus::default(),
        strada_config: None,
        parent_tools: PARENT_TOOLS
            .iter()
            .map(|name| Rc::new(Tool(name)) as Rc<dyn ITool>)
            .collect(),
        tool_metadata_by_name: Rc::new(RefCell::new(metadata)),
        shared_orchestrator_deps: Default::default(),
        api_keys: pairs(&input, "apiKeys").into_iter().flatten().collect(),
        provider_credentials: Some(credentials),
        provider_base_urls: pairs(&input, "baseUrls"),
        provider_models: pairs(&input, "models"),
        provider_response_timeout_ms: None,
        preferences_db_path: Some(format!("{scratch}/prefs.db")),
        verified_local_providers: strings(&input, "locals"),
        provider_chain: strings(&input, "chain"),
        chain_is_exhaustive: input.get("exhaustive") == Some(&Value::Bool(true)),
        workspace_lease_manager: input.get("lease").map(|script| {
            Rc::new(Leases {
                stored,
                inject: inject.clone(),
                commit_delay: num(&input, "commitDelayMs"),
                script: script.clone(),
                path: lease_path.clone(),
                root: scratch.clone(),
                calls: lease_calls.clone(),
            }) as Rc<dyn LeaseSource>
        }),
        provider_router: None,
        vault_registry: None,
        vault_write_hook_budget_ms: None,
        rag_pipeline: None,
        model_intelligence: input.get("catalog").map(|models| {
            Rc::new(Catalog {
                models: models.clone(),
                prices: input.get("seatPrices").cloned(),
            }) as Rc<dyn ModelIntelligenceLookup>
        }),
        get_agent_budget_cap: cap.map(|cap| Rc::new(move |_: &str| Ok(Some(cap))) as _),
        env: env.clone(),
        provider_deps: ProviderDeps {
            http: Rc::new(Sink {
                show_brief: input.get("showBrief").is_some(),
                inject: inject.clone(),
                answers: RefCell::new(answers),
                asked: asked.clone(),
            }),
            env,
            spawn_sync: ProviderDeps::default().spawn_sync,
        },
        provider_db: db.clone(),
        provider_health: health,
        create_orchestrator: seamed_factory(inject.clone()),
    });

    let controller = AbortController::new();
    *inject.controller.borrow_mut() = Some(controller.clone());
    *inject.manager.borrow_mut() = Some(manager.clone());
    if input.get("cancelBefore").is_some() {
        controller.abort(AbortReason::Aborted);
    }
    if let Some(spent) = num(&input, "spent") {
        tracker
            .record_cost(&"parent-1".to_owned(), spent, None)
            .unwrap();
    }
    let caller_path = match text(&input, "caller") {
        Some(caller) => {
            let path = format!("{scratch}/{caller}");
            match caller.as_str() {
                "tree" => std::fs::create_dir(&path).unwrap(),
                "link" => std::os::unix::fs::symlink(&scratch, &path).unwrap(),
                _ => {}
            }
            path
        }
        None => scratch.clone(),
    };
    let budget_of = |key: &str| {
        let b = input.get(key)?;
        let (tokens, cost) = (num(b, "outputTokens").unwrap(), num(b, "costUsd").unwrap());
        Some(create_budget(tokens, cost, None))
    };
    let live_budget = budget_of("liveBudget");
    let parent_run = live_budget
        .clone()
        .or_else(|| budget_of("runBudget"))
        .map(|budget| Rc::new(Caller(budget)) as Rc<dyn ParentRun>);
    if let Some(at) = num(&input, "cancelAtMs") {
        let controller = controller.clone();
        set_timeout(at, move || controller.abort(AbortReason::Aborted));
    }
    let shutdown: Task<Value> = Task::pending();
    let stopping = num(&input, "shutdownAtMs").map(|at| {
        let (manager, shutdown) = (manager.clone(), shutdown.clone());
        let settle = num(&input, "settleMs");
        set_timeout(at, move || {
            let report = start(manager.shutdown_and_report(settle));
            report.react(move |report| {
                let report = report.as_ref().unwrap();
                shutdown.settle(obj(vec![
                    ("cancelled", Value::Number(report.cancelled as f64)),
                    (
                        "stillCommitting",
                        Value::Number(report.still_committing as f64),
                    ),
                ]));
            });
        });
    });

    let calls: Vec<Task<Value>> = list(&input, "calls")
        .iter()
        .map(|call| {
            let tool_context = ToolContext {
                project_path: caller_path.clone(),
                working_directory: caller_path.clone(),
                signal: Some(controller.signal().clone()),
                parent_run: parent_run.clone(),
                ..ToolContext::default()
            };
            let kind = text(call, "type").unwrap();
            if let Some(given) = call.get("input") {
                let given = given.as_object().unwrap().clone();
                let parent = DelegationParent::Id("parent-1".to_owned());
                let tool: Rc<dyn ITool> = if kind == "swarm" {
                    let width = num(&input, "maxConcurrent").unwrap_or(3.0);
                    let types = kinds.clone();
                    Rc::new(SwarmTool::new(types, manager.clone(), parent, 1.0, width))
                } else {
                    let config = kinds.iter().find(|t| t.name == kind).unwrap().clone();
                    Rc::new(DelegationTool::new(config, manager.clone(), parent, 1.0))
                };
                return start(async move {
                    match tool.execute(given, tool_context).await {
                        Ok(result) => obj(vec![("tool", tool_result(result))]),
                        Err(error) => {
                            // What the call left running ends within the scenario.
                            let ended = Task::pending();
                            let end = ended.clone();
                            set_timeout(5000.0, move || end.settle(()));
                            ended.await;
                            let said = vec![s(&error.name), s(&error.message)];
                            obj(vec![("rejected", Value::Array(said))])
                        }
                    }
                });
            }
            let request = DelegationRequest {
                r#type: kind,
                task: JsString::from(
                    text(call, "task").unwrap_or_else(|| "Check the parser module.".to_owned()),
                ),
                context: text(call, "context").map(JsString::from),
                parent_agent_id: "parent-1".to_owned(),
                depth: 0.0,
                mode: DelegationMode::Sync,
                tool_context,
                budget_slice: None,
            };
            let manager = manager.clone();
            start(async move {
                match manager.delegate(request).await {
                    Ok(result) => obj(vec![("ok", result_value(&result))]),
                    Err(error) => obj(vec![("err", s(&error.message))]),
                }
            })
        })
        .collect();
    let mut outcomes = Vec::new();
    for call in calls {
        outcomes.push(call.await);
    }
    let injected = inject.report.borrow().clone();
    let report = match (stopping, injected) {
        (Some(()), _) => Some(shutdown.await),
        (None, Some(report)) => Some(report.await),
        (None, None) => None,
    };
    *inject.manager.borrow_mut() = None;
    if let Some(uninstall) = uninstall {
        uninstall();
    }

    let mut log_rows = rows(
        &db,
        &handle,
        "SELECT parent_agent_id, sub_agent_id, type, model, tier, depth, status, duration_ms, cost_usd, result_summary, escalated_from, started_at, completed_at FROM delegation_log ORDER BY id",
    );
    let budget = rows(
        &db,
        &handle,
        "SELECT agent_id, cost_usd, model, tokens_in, tokens_out, source FROM budget_entries ORDER BY id",
    );
    let ids: Vec<String> = log_rows
        .iter()
        .map(|row| text(row, "sub_agent_id").unwrap())
        .collect();
    let mut events = Value::Array(events.borrow().clone());
    let mut log_rows = Value::Array(std::mem::take(&mut log_rows));
    // Times are counted from the start of the scenario.
    let base = if stored { None } else { Some(base) };
    shift(&mut events, base);
    shift(&mut log_rows, base);
    let mut fields = vec![
        ("outcomes", Value::Array(outcomes)),
        ("events", events),
        ("rows", log_rows),
        ("budget", Value::Array(budget)),
        (
            "reserved",
            Value::Number(tracker.get_agent_reserved_usd(&"parent-1".to_owned())),
        ),
        (
            "active",
            Value::Number(manager.get_active_delegations(None).len() as f64),
        ),
        ("asked", Value::Array(asked.borrow().clone())),
        ("leaseCalls", Value::Array(lease_calls.borrow().clone())),
    ];
    if !stored {
        fields.push(("logs", logged()));
    }
    if let Some(left) = &live_budget {
        let left = [left.remaining_cost_usd(), left.remaining_output_tokens()];
        fields.push(("left", Value::Array(left.map(Value::Number).to_vec())));
    }
    if let Some(report) = report {
        fields.push(("shutdown", report));
    }
    let mut out = sb_js::json::stringify(&obj(fields)).unwrap();
    for (i, id) in ids.iter().enumerate() {
        out = out.replace(id, &format!("sub-{i}"));
    }
    parse(&out.replace(&scratch, "<root>")).unwrap()
}

fn shift(value: &mut Value, base: Option<f64>) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(|v| shift(v, base)),
        Value::Object(object) => {
            for key in ["timestamp", "started_at", "completed_at"] {
                if let Some(Value::Number(n)) = object.get(key) {
                    let shifted = Value::Number(base.map_or(0.0, |base| n - base));
                    object.insert(key, shifted);
                }
            }
        }
        _ => {}
    }
}

/// The product's factory, with a seam at the orchestrator's dispose.
fn seamed_factory(inject: Rc<Inject>) -> OrchestratorFactory {
    let product = orchestrator_factory();
    Rc::new(move |options| {
        Ok(Rc::new(Seamed(product(options)?, inject.clone())) as Rc<dyn DelegateOrchestrator>)
    })
}

struct Seamed(Rc<dyn DelegateOrchestrator>, Rc<Inject>);

impl DelegateOrchestrator for Seamed {
    fn set_unified_budget_manager(&self, manager: Rc<UnifiedBudgetManager>) {
        self.0.set_unified_budget_manager(manager);
    }
    fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        self.0.seed_user_authorized_paths(chat_id, paths);
    }
    fn set_framework_prompt_generator(
        &self,
        generator: Rc<dyn FrameworkKnowledge>,
    ) -> Result<(), AppError> {
        self.0.set_framework_prompt_generator(generator)
    }
    fn select_runner(&self, mode: RunnerMode) -> Result<Rc<dyn AgentRunner>, AppError> {
        self.0.select_runner(mode)
    }
    fn dispose(&self) -> Task<()> {
        self.1.fire("dispose");
        self.0.dispose()
    }
}

/// The log's ring is the process's: one replay at a time.
static LOGS: Mutex<()> = Mutex::new(());

fn replay(fixture: impl AsRef<Path>) {
    let _alone = LOGS.lock().unwrap_or_else(PoisonError::into_inner);
    let logs = tempfile::TempDir::new().unwrap();
    sb_log::logger::create_logger("info", &logs.path().join("del1.log").to_string_lossy()).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-orchestrate/W8-DEL1")
        .join(fixture);
    assert_replay(&fixture, |case| {
        let dir = tempfile::TempDir::new().unwrap();
        let scratch = dir.path().to_string_lossy().into_owned();
        let input = case.input.clone();
        let out: Rc<RefCell<Value>> = Rc::new(RefCell::new(Value::Null));
        let kept = out.clone();
        sb_rt::run(async move {
            sb_rt::use_virtual_time();
            let value = scenario(input, scratch, false).await;
            *kept.borrow_mut() = value;
        })
        .unwrap();
        Outcome::Ok(out.borrow().clone())
    });
}

#[test]
fn whole_delegations_answer_as_the_original_did() {
    replay("delegation.json");
}

/// `SB_HELD_OUT_DEL1`: a file of `record-delegation-providers.ts` under another seed.
#[test]
fn delegations_over_drawn_deployments_answer_as_the_original_did() {
    replay("providers.json");
    if let Ok(more) = std::env::var("SB_HELD_OUT_DEL1") {
        replay(more);
    }
}

/// A cancel or a shutdown while the sub-agent's orchestrator is disposed, and in the grace wait
/// for a run that does not hear its abort.
#[test]
fn cancels_at_dispose_and_in_the_grace_wait_end_as_the_original_s_did() {
    replay("../W12-ENG1/delegation-cancel.json");
}
