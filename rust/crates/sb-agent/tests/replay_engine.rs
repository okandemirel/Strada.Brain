//! `fixtures/sb-agent/W8-AG1/engine.ts`: the class wired to the real engine, with no stand-in
//! for any record.

#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use common::*;
use sb_agent::agents::orchestrator::{EngineShell, Orchestrator, TaskExecutionContext};
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::RoutingPreset;
use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTrace, PhaseOutcome, PhaseOutcomeStatus, PhaseOutcomeTelemetry,
    TaskClassification,
};
use sb_contracts::agents::agent_state::{AgentPhase, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, TokenUsage,
    ToolDefinition,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_engine::agent_core::engine::accounting::{
    RecordExecutionTraceParams, RecordPhaseOutcomeParams,
};
use sb_engine::agent_core::engine::engine_deps::{EngineRunContext, ToolExecutionMode};
use sb_engine::agent_core::engine::port::PortDeps;
use sb_engine::agent_core::engine::reflection::ReflectionDeps;
use sb_engine::agent_core::engine::synthesis::EngineProviderManager;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter;
use sb_kernel::agent_core::routing::provider_router::{
    AvailableProvider as RouterProvider, ProviderManagerRef, ProviderRouter, ProviderRouterOptions,
};
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_memory::memory::unified::task_execution_store::TaskExecutionStore;
use sb_providers::agents::providers::selection::model_selector::AvailableProvider;
use sb_records::dashboard::metrics::MetricsCollector;
use sb_replay::{Outcome, TempDir};
use sb_security::security::rate_limiter::{RateLimitOptions, RateLimiter};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_session::agents::recall_ledger::RecallLedger;
use sb_sqlite::Db;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{SynthesisParams, UsageHandler};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorExecutionStrategy,
};
use sb_verify::agents::autonomy::control_loop_tracker::{ControlLoopConfig, ControlLoopTracker};
use sb_verify::agents::autonomy::error_recovery::ErrorRecoveryEngine;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::task_planner::{TaskPlanner, TaskPlannerOptions};

thread_local! {
    static STARTED: Cell<f64> = const { Cell::new(0.0) };
}

/// A time on the recorder's pinned clock; this one stands still during a case.
fn stamp(at: f64) -> Value {
    Value::from(1_800_000_000_000.0 + (at - STARTED.get()))
}

fn undefined() -> Value {
    obj(vec![("$js", s("undefined"))])
}

fn opt(text: Option<&str>) -> Value {
    text.map_or_else(undefined, s)
}

fn count(value: Option<f64>) -> Value {
    value.map_or_else(undefined, Value::from)
}

fn array(items: Vec<Value>) -> Value {
    Value::Array(items)
}

fn usage() -> TokenUsage {
    TokenUsage {
        input_tokens: 120.0,
        output_tokens: 45.0,
        total_tokens: 165.0,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: Some(20.0),
        cache_read_field: None,
    }
}

struct Provider(Value);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Provider {
    fn name(&self) -> String {
        "mock".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        capabilities(false)
    }
    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        if truthy(&self.0, "throws") {
            return Err(AppError::new("synthesis down"));
        }
        let reply = text(&self.0, "reply").unwrap_or_else(|| "All three towers stand.".to_owned());
        let mut out = response(JsString::from(reply.as_str()));
        out.usage = Some(usage());
        out.served_by = self.0.get("servedBy").map(|served| ProviderServedBy {
            provider: text(served, "provider").unwrap(),
            model: text(served, "model"),
        });
        Ok(out)
    }
}

struct Manager(Rc<Provider>);

impl EngineProviderManager for Manager {}

impl RoutingProviders for Manager {
    fn get_provider(&self, _: &str) -> Result<Rc<dyn IAIProvider>, AppError> {
        Ok(self.0.clone())
    }
    fn get_provider_by_name(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        Ok(Some(self.0.clone()))
    }
}

impl sb_providers::agents::providers::selection::model_selector::PickedProviders for Manager {
    fn get_active_info(
        &self,
        _: &str,
    ) -> Result<
        Option<sb_providers::agents::providers::selection::model_selector::ActiveInfo>,
        AppError,
    > {
        Ok(Some(
            sb_providers::agents::providers::selection::model_selector::ActiveInfo {
                provider_name: Some("mock".to_owned()),
                model: Some("default".to_owned()),
                selection_mode: None,
            },
        ))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        Ok(vec![AvailableProvider {
            name: "mock".to_owned(),
            default_model: Some("default".to_owned()),
        }])
    }
}

impl ProviderManagerRef for Manager {
    fn list_available(&self) -> Result<Vec<RouterProvider>, AppError> {
        Ok(vec![RouterProvider {
            name: "mock".to_owned(),
            label: "mock".to_owned(),
            default_model: "default".to_owned(),
            ..RouterProvider::default()
        }])
    }
}

struct World {
    o: Rc<Orchestrator>,
    provider: Rc<Provider>,
    router: Option<Rc<ProviderRouter>>,
    metrics: Rc<MetricsCollector>,
    limiter: Rc<RateLimiter>,
    store: Rc<TaskExecutionStore>,
    _dir: TempDir,
}

fn world(input: &Value) -> World {
    let provider = Rc::new(Provider(input.clone()));
    let manager = Rc::new(Manager(provider.clone()));
    let router = (!truthy(input, "noRouter")).then(|| {
        Rc::new(ProviderRouter::new(
            manager.clone(),
            RoutingPreset::Balanced,
            ProviderRouterOptions::default(),
        ))
    });
    let metrics = Rc::new(MetricsCollector::new());
    let limiter = Rc::new(RateLimiter::new(RateLimitOptions::default(), None).unwrap());
    let dir = TempDir::new().unwrap();
    let db = Db::spawn().unwrap();
    let handle = db.open(&format!("{}/tasks.db", dir.path())).unwrap();
    let store = Rc::new(TaskExecutionStore::new(db, handle).unwrap());
    let mut opts = options(manager, Vec::new(), Rc::default(), "/project");
    with_write_host(&mut opts);
    opts.provider_router = router.clone();
    opts.metrics = Some(metrics.clone());
    opts.rate_limiter = Some(limiter.clone());
    opts.streaming_enabled = Some(false);
    opts.task_execution_store = Some(store.clone());
    World {
        o: Orchestrator::new(opts).unwrap(),
        provider,
        router,
        metrics,
        limiter,
        store,
        _dir: dir,
    }
}

fn task_value(task: TaskClassification) -> Value {
    obj(vec![
        ("type", s(task.r#type.as_str())),
        ("complexity", s(task.complexity.as_str())),
        ("criticality", s(task.criticality.as_str())),
    ])
}

fn trace_value(t: &ExecutionTrace) -> Value {
    obj(vec![
        ("provider", s(&t.provider)),
        ("model", opt(t.model.as_deref())),
        ("role", s(t.role.as_str())),
        ("phase", s(t.phase.as_str())),
        ("source", s(t.source.as_str())),
        ("reason", s(&t.reason)),
        ("task", task_value(t.task)),
        ("timestamp", stamp(t.timestamp)),
        ("identityKey", opt(t.identity_key.as_deref())),
        ("chatId", opt(t.chat_id.as_deref())),
        ("taskRunId", opt(t.task_run_id.as_deref())),
    ])
}

/// The original adds the verdict to what it was given, or makes a record of the verdict alone.
fn telemetry_value(t: &PhaseOutcomeTelemetry) -> Value {
    if t.retry_count.is_none() {
        return obj(vec![
            ("phaseVerdict", opt(t.phase_verdict.map(|d| d.as_str()))),
            ("phaseVerdictScore", count(t.phase_verdict_score)),
        ]);
    }
    let mut entries = vec![
        (
            "verifierDecision",
            opt(t.verifier_decision.map(|d| d.as_str())),
        ),
        ("retryCount", count(t.retry_count)),
        ("rollbackDepth", count(t.rollback_depth)),
        ("failureFingerprint", opt(t.failure_fingerprint.as_deref())),
        (
            "projectWorldFingerprint",
            opt(t.project_world_fingerprint.as_deref()),
        ),
        ("inputTokens", count(t.input_tokens)),
        ("outputTokens", count(t.output_tokens)),
    ];
    if let Some(verdict) = t.phase_verdict {
        entries.push(("phaseVerdict", s(verdict.as_str())));
    }
    if let Some(score) = t.phase_verdict_score {
        entries.push(("phaseVerdictScore", Value::from(score)));
    }
    obj(entries)
}

fn outcome_value(o: &PhaseOutcome) -> Value {
    let mut entries = vec![
        ("provider", s(&o.provider)),
        ("model", opt(o.model.as_deref())),
        ("role", s(o.role.as_str())),
        ("phase", s(o.phase.as_str())),
        ("source", s(o.source.as_str())),
        ("status", s(o.status.as_str())),
        (
            "awaitsOwner",
            o.awaits_owner.map_or_else(undefined, Value::from),
        ),
        ("reason", Value::String(o.reason.clone())),
        ("task", task_value(o.task)),
        ("timestamp", stamp(o.timestamp)),
        ("identityKey", opt(o.identity_key.as_deref())),
        ("chatId", opt(o.chat_id.as_deref())),
        ("taskRunId", opt(o.task_run_id.as_deref())),
    ];
    if let Some(telemetry) = &o.telemetry {
        entries.push(("telemetry", telemetry_value(telemetry)));
    }
    obj(entries)
}

fn usage_event(e: &TaskUsageEvent) -> Value {
    obj(vec![
        ("provider", s(&e.provider)),
        ("model", opt(e.model.as_deref())),
        ("inputTokens", Value::from(e.input_tokens)),
        ("outputTokens", Value::from(e.output_tokens)),
        (
            "cacheCreationInputTokens",
            count(e.cache_creation_input_tokens),
        ),
        ("cacheReadInputTokens", count(e.cache_read_input_tokens)),
    ])
}

fn records(world: &World) -> Vec<(&'static str, Value)> {
    let router = world.router.as_ref();
    let snapshot = world.metrics.get_snapshot(None);
    vec![
        (
            "traces",
            array(router.map_or_else(Vec::new, |r| {
                r.get_recent_execution_traces(50.0, None)
                    .iter()
                    .map(trace_value)
                    .collect()
            })),
        ),
        (
            "outcomes",
            array(router.map_or_else(Vec::new, |r| {
                r.get_recent_phase_outcomes(50.0, None)
                    .iter()
                    .map(outcome_value)
                    .collect()
            })),
        ),
        (
            "tokens",
            obj(vec![
                ("input", Value::from(snapshot.total_tokens.input)),
                ("output", Value::from(snapshot.total_tokens.output)),
            ]),
        ),
        (
            "tokensToday",
            Value::from(world.limiter.get_snapshot().tokens_today),
        ),
    ]
}

fn strategy_of(world: &World, pinned: bool) -> SupervisorExecutionStrategy {
    let mut strategy = world
        .o
        .fixed_strategy_for_tests(
            "build a tower",
            "id-1",
            "mock",
            Some("m-1"),
            world.provider.clone(),
        )
        .unwrap();
    strategy.uses_multiple_providers = !pinned;
    strategy
}

fn sink() -> (Rc<RefCell<Vec<Value>>>, UsageHandler) {
    let used = Rc::new(RefCell::new(Vec::new()));
    let seen = used.clone();
    (
        used,
        Rc::new(move |event| {
            seen.borrow_mut().push(usage_event(&event));
            Ok(())
        }),
    )
}

async fn synthesis(input: Value) -> Value {
    let world = world(&input);
    let strategy = strategy_of(&world, truthy(&input, "pinned"));
    let (used, handler) = sink();
    let params = SynthesisParams {
        chat_id: "chat-1".to_owned(),
        identity_key: "id-1".to_owned(),
        prompt: "build a tower".into(),
        draft: "Three towers were built. DONE".into(),
        agent_state: create_initial_state("build a tower".into()),
        strategy,
        system_prompt: "base".into(),
        usage_handler: Some(handler),
    };
    let o = world.o.clone();
    let result = match text(&input, "run") {
        Some(run) => {
            let context = TaskExecutionContext {
                chat_id: "chat-1".to_owned(),
                user_id: Some("u-1".to_owned()),
                task_run_id: Some(run),
                ..TaskExecutionContext::default()
            };
            let inner = EngineShell(o.clone());
            o.with_task_execution_context(context, move || async move {
                Ok(inner.synthesize_user_facing_response(params).await?)
            })
            .await
            .unwrap()
        }
        None => EngineShell(o)
            .synthesize_user_facing_response(params)
            .await
            .unwrap(),
    };
    let used = used.borrow().clone();
    let mut entries = vec![("result", Value::String(result)), ("used", array(used))];
    entries.extend(records(&world));
    obj(entries)
}

fn three_records() -> Value {
    let world = world(&obj(vec![]));
    let strategy = strategy_of(&world, false);
    let (used, handler) = sink();
    let o = &world.o;
    o.provider_usage_for_tests("mock", Some(&usage()), Some(&handler), Some("m-1"))
        .unwrap();
    o.provider_usage_for_tests("mock", None, Some(&handler), None)
        .unwrap();
    o.execution_trace_for_tests(&RecordExecutionTraceParams {
        chat_id: Some("chat-1".to_owned()),
        identity_key: "id-1".to_owned(),
        assignment: strategy.planner.clone(),
        phase: ExecutionPhase::Planning,
        source: None,
        task: strategy.task,
        reason: Some("why".to_owned()),
        task_run_id: None,
    })
    .unwrap();
    o.phase_outcome_for_tests(&RecordPhaseOutcomeParams {
        chat_id: Some("chat-1".to_owned()),
        identity_key: "id-1".to_owned(),
        assignment: strategy.reviewer.clone(),
        phase: ExecutionPhase::CompletionReview,
        status: PhaseOutcomeStatus::Approved,
        task: strategy.task,
        source: None,
        reason: None,
        telemetry: None,
        task_run_id: Some("given".to_owned()),
        awaits_owner: None,
    })
    .unwrap();
    let used = used.borrow().clone();
    let mut entries = vec![("used", array(used))];
    entries.extend(records(&world));
    obj(entries)
}

fn run_context(world: &World, input: &Value, planner: TaskPlanner) -> EngineRunContext {
    let health = Rc::new(IterationHealthTracker::new());
    let kind = text(input, "tracker").unwrap();
    let tracker = (kind != "absent").then(|| {
        let mut tracker = ControlLoopTracker::new(ControlLoopConfig::default());
        if kind == "read" {
            for i in 0..3 {
                tracker.mark_tool_execution(
                    Some("file_read"),
                    Some(&format!("f{i}").into()),
                    Some(&format!("r{i}").into()),
                );
            }
        } else {
            tracker.mark_tool_execution(Some("file_write"), Some(&"f".into()), Some(&"r".into()));
        }
        Rc::new(RefCell::new(tracker))
    });
    let session: SessionRef = Rc::new(RefCell::new(Session::default()));
    EngineRunContext {
        on_usage: None,
        iteration_health: health.clone(),
        health_adapter: Rc::new(IterationHealthCoreAdapter::new(health, "")),
        session,
        request_text: "build a tower".into(),
        chat_id: "chat-1".to_owned(),
        metric_id: None,
        tool_exec_mode: ToolExecutionMode::Background,
        workspace_lease: None,
        workspace_lease_retained: None,
        goal_context: None,
        real_tree_run: false,
        execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&"build a tower".into()))),
        self_verification: Rc::new(RefCell::new(SelfVerification::new())),
        strada_conformance: Rc::new(StradaConformanceGuard::new(
            None,
            ConformanceGuardOptions::default(),
        )),
        error_recovery: Rc::new(ErrorRecoveryEngine::new()),
        task_planner: Rc::new(RefCell::new(planner)),
        control_loop_tracker: tracker,
        system_prompt: RefCell::default(),
        goals_decomposed: Cell::new(false),
        restrict_to_progress_tools: Cell::new(false),
        identity_key: "id-1".to_owned(),
        user_id: None,
        memory_owner_id: None,
        channel_type: None,
        attachments: None,
        conversation_scope: None,
        project_world_fingerprint: Some("fp-1".to_owned()),
        execution_strategy: RefCell::new(
            truthy(input, "strategy").then(|| strategy_of(world, false)),
        ),
        last_assignment: RefCell::new(None),
        last_tool_names: RefCell::default(),
        last_provider_capabilities: RefCell::new(None),
        cumulative_output_tokens: Cell::new(0.0),
        task_started_at_ms: 0.0,
        progress_language: ProgressLanguage::En,
        progress_title: JsString::new(),
        emit_progress: Rc::new(|_| Ok(())),
        worker_collector: None,
        profile_language: None,
        joins_parent_episode: false,
        worker_monitor_scope: None,
        memory_refresher: None,
        recall_ledger: RefCell::new(RecallLedger::default()),
        fixed_execution_strategy: None,
        plain_loop_step_index: Cell::new(0.0),
    }
}

fn rollover(input: Value) -> Value {
    let world = world(&obj(vec![]));
    let mut planner = TaskPlanner::new(TaskPlannerOptions::default());
    for _ in 0..200 {
        planner.track_tool_call("file_read", false, None, Some(&"ok".into()), None);
    }
    let context = run_context(&world, &input, planner);
    let mut state = create_initial_state("build a tower".into());
    state.iteration = 7.0;
    state.phase = AgentPhase::Executing;
    let before = context.task_planner.borrow().get_state_injection();
    mark();
    // Through the engine's own trait, as the port calls it.
    let shell = EngineShell(world.o.clone());
    let continued = truthy(&input, "continued");
    shell
        .port_on_epoch_rollover(continued, 3.0, &state, &context)
        .unwrap();
    let warned = logs()
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l.as_str().unwrap().to_string_lossy().starts_with("warn"))
        .cloned()
        .collect();
    let tracker = context.control_loop_tracker.as_ref();
    let mut entries = records(&world);
    entries.extend([
        (
            "persisted",
            Value::from(world.store.get_memory("id-1").unwrap().is_some()),
        ),
        ("before", Value::String(before)),
        (
            "after",
            Value::String(context.task_planner.borrow().get_state_injection()),
        ),
        (
            "mutated",
            tracker.map_or(Value::Null, |t| {
                Value::from(t.borrow().had_mutations_since_last_reset())
            }),
        ),
        (
            "readOnly",
            tracker.map_or(Value::Null, |t| {
                Value::from(f64::from(t.borrow().get_consecutive_read_only_tool_calls()))
            }),
        ),
        ("logs", array(warned)),
    ]);
    obj(entries)
}

#[test]
fn the_wired_engine_records_what_the_original_recorded() {
    let logs = TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/engine.log", logs.path())).unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-agent/W8-AG1/engine.json");
    let cases = sb_replay::load(&fixture).unwrap();
    let report = sb_replay::replay(&cases, |case| {
        let (op, input) = (case.op.clone(), case.input.clone());
        let out = Rc::new(RefCell::new(Value::Null));
        let kept = out.clone();
        let ran = sb_rt::run(async move {
            sb_rt::use_virtual_time();
            STARTED.set(sb_rt::date_now());
            *kept.borrow_mut() = match op.as_str() {
                "synthesis" => synthesis(input).await,
                "records" => three_records(),
                "rollover" => rollover(input),
                other => panic!("unknown op {other}"),
            };
        });
        ran.unwrap();
        Outcome::Ok(out.borrow().clone())
    });
    assert!(report.failed == 0, "{report}");
}
