//! Replays `W7-ENG2/pure.ts`: accounting, the result projection, the step preparation and the
//! rendering, with what each asked of its collaborators. `SB_HELD_OUT_ENG2` names a folder with
//! further recordings.
#![allow(clippy::unwrap_used)]

mod common_eng2;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use common_eng2::*;
use sb_budget::agents::providers::billed_call::{
    OwnerlessBilling, ProviderCallBilling, RunBilling, ServedUsage,
};
use sb_budget::budget::budget_types::{BudgetSource, CostMetadata};
use sb_config::config::config_types::types::tasks::TaskConfig;
use sb_contracts::AppError;
use sb_contracts::agent_core::control::budget::{Budget, BudgetSlice, TokenUsage as Debit};
use sb_contracts::agent_core::events::agent_event::{AgentEvent, AgentEventBase, EmittableEvent};
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, StepResult, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{
    ProviderServedBy, TokenUsage, ToolDefinition,
};
use sb_contracts::agents::supervisor::supervisor_types::*;
use sb_contracts::learning::feedback::response_attribution::{ResponseAttribution, RunResponse};
use sb_contracts::tasks::types::TaskUsageEvent;
use sb_engine::agent_core::engine::accounting::*;
use sb_engine::agent_core::engine::budget::{BudgetDeps, BudgetManagerView};
use sb_engine::agent_core::engine::engine_deps::RoutingContextSource;
use sb_engine::agent_core::engine::prepare_iteration::*;
use sb_engine::agent_core::engine::render::*;
use sb_engine::agent_core::engine::synthesis::*;
use sb_engine::agent_core::runner::orchestrator_port::ResultProjectionParams;
use sb_engine::agent_core::runner::orchestrator_port::SynthesizedFinal;
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_kernel::agent_core::control::budget_scope::with_run_budget;
use sb_kernel::agents::iteration_health_tracker::IterationHealthTracker;
use sb_log::get_log_ring_buffer;
use sb_memory::memory::unified::user_profile_store::UserProfile;
use sb_providers::agents::providers::selection::model_selector::{ActiveInfo, PickedProviders};
use sb_records::metrics::metrics_recorder::{TaskEnd, TaskStart};
use sb_replay::{Outcome, assert_replay};
use sb_turn::agents::orchestrator_intervention_pipeline::WorkerRunCollector;
use sb_turn::agents::orchestrator_supervisor_routing::accounting::{
    UsageMetrics, UsageRateLimiter,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    RoutingProviders, SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRoutingContext,
    TaskClassifying,
};
use sb_values::common::cost_model::CacheableTokenUsage;
use sb_verify::agents::autonomy::completion_review::{
    CompletionReviewDecision, CompletionReviewStageName, CompletionReviewStageResult,
    CompletionReviewStageStatus, CompletionReviews,
};
use sb_verify::agents::autonomy::verifier_pipeline::VerifierPipelineParams;
use sb_verify::agents::autonomy::verifier_pipeline::{
    VerifierCheck, VerifierCheckStatus, VerifierName, VerifierPipelineDecision,
    VerifierPipelineResult,
};

type Calls = Rc<RefCell<Vec<Value>>>;

fn note(calls: &Calls, values: Vec<Value>) {
    calls.borrow_mut().push(array(values));
}

/// The warnings and lines since `mark`, as `logs()` of the recorder writes them.
fn logs(mark: &str) -> Value {
    let all = get_log_ring_buffer();
    let from = all.iter().rposition(|e| e.message == *mark).unwrap() + 1;
    array(
        all[from..]
            .iter()
            .map(|e| {
                format!(
                    "{}|{}|{}",
                    e.level.name(),
                    e.message.to_string_lossy(),
                    json::stringify(&Value::Object(e.meta.clone().unwrap_or_default())).unwrap()
                )
                .as_str()
                .into()
            })
            .collect(),
    )
}

fn mark(case: &str) {
    sb_log::get_logger_safe().debug(case, None).unwrap();
}

fn provider_usage(v: &Value) -> TokenUsage {
    TokenUsage {
        input_tokens: number(v, "inputTokens").unwrap(),
        output_tokens: number(v, "outputTokens").unwrap(),
        total_tokens: number(v, "totalTokens").unwrap(),
        cache_creation_input_tokens: number(v, "cacheCreationInputTokens"),
        cache_read_input_tokens: number(v, "cacheReadInputTokens"),
        cache_read_field: None,
    }
}

fn event_of(v: &Value) -> TaskUsageEvent {
    TaskUsageEvent {
        provider: text(v, "provider").unwrap(),
        model: text(v, "model"),
        input_tokens: number(v, "inputTokens").unwrap(),
        output_tokens: number(v, "outputTokens").unwrap(),
        cache_creation_input_tokens: number(v, "cacheCreationInputTokens"),
        cache_read_input_tokens: number(v, "cacheReadInputTokens"),
    }
}

fn usage_values(label: &str, u: &TaskUsageEvent) -> Vec<Value> {
    vec![
        label.into(),
        u.provider.as_str().into(),
        opt(u.model.as_deref()),
        num(u.input_tokens),
        num(u.output_tokens),
        opt(u.cache_creation_input_tokens.map(num)),
        opt(u.cache_read_input_tokens.map(num)),
    ]
}

struct Metrics(Calls);

impl UsageMetrics for Metrics {
    fn record_token_usage(&self, input: f64, output: f64, provider: &str) {
        note(
            &self.0,
            vec!["metrics".into(), num(input), num(output), provider.into()],
        );
    }
}

struct Limiter(Calls, bool);

impl UsageRateLimiter for Limiter {
    fn record_token_usage(
        &self,
        usage: CacheableTokenUsage,
        provider: &str,
    ) -> Result<(), AppError> {
        note(
            &self.0,
            vec![
                "limiter".into(),
                num(usage.input_tokens),
                num(usage.output_tokens),
                provider.into(),
                opt(usage.model.as_deref()),
                opt(usage.cache_creation_input_tokens.map(num)),
                opt(usage.cache_read_input_tokens.map(num)),
            ],
        );
        if self.1 {
            return Err(AppError::new("limiter refused"));
        }
        Ok(())
    }
}

struct Book(Calls, bool);

impl CostBook for Book {
    fn record_cost(
        &self,
        amount: f64,
        source: BudgetSource,
        m: CostMetadata,
    ) -> Result<(), AppError> {
        note(
            &self.0,
            vec![
                "cost".into(),
                num(amount),
                source.as_str().into(),
                opt(m.model.as_deref()),
                opt(m.tokens_in.map(num)),
                opt(m.tokens_out.map(num)),
                opt(m.trigger_name.as_deref()),
                opt(m.campaign_id.as_deref()),
            ],
        );
        if self.1 {
            return Err(AppError::new("ledger refused"));
        }
        Ok(())
    }
}

/// The record as the router is handed it; the pinned time is written as itself.
fn timestamp(t: f64) -> Value {
    assert!((t - sb_rt::date_now()).abs() < 60_000.0, "stamped {t}");
    num(1_800_000_000_000.0)
}

fn task_json(t: &TaskClassification) -> Value {
    object(vec![
        ("type", Some(t.r#type.as_str().into())),
        ("complexity", Some(t.complexity.as_str().into())),
        ("criticality", Some(t.criticality.as_str().into())),
    ])
}

struct Router(Calls);

impl PhaseRecorder for Router {
    fn record_execution_trace(&self, r: ExecutionTrace) -> Result<(), AppError> {
        let record = object(vec![
            ("provider", Some(r.provider.into())),
            ("model", r.model.map(Value::from)),
            ("modelUnconfirmed", r.model_unconfirmed.map(Value::Bool)),
            ("role", Some(r.role.as_str().into())),
            ("phase", Some(r.phase.as_str().into())),
            ("source", Some(r.source.as_str().into())),
            ("reason", Some(r.reason.into())),
            ("task", Some(task_json(&r.task))),
            ("timestamp", Some(timestamp(r.timestamp))),
            ("identityKey", r.identity_key.map(Value::from)),
            ("chatId", r.chat_id.map(Value::from)),
            ("taskRunId", r.task_run_id.map(Value::from)),
        ]);
        note(&self.0, vec!["trace".into(), record]);
        Ok(())
    }

    fn record_phase_outcome(&self, r: PhaseOutcome) -> Result<(), AppError> {
        let telemetry = r.telemetry.map(|t| {
            object(vec![
                (
                    "verifierDecision",
                    t.verifier_decision.map(|d| d.as_str().into()),
                ),
                ("retryCount", t.retry_count.map(num)),
                ("inputTokens", t.input_tokens.map(num)),
                ("outputTokens", t.output_tokens.map(num)),
                ("phaseVerdict", t.phase_verdict.map(|v| v.as_str().into())),
                ("phaseVerdictScore", t.phase_verdict_score.map(num)),
            ])
        });
        let record = object(vec![
            ("provider", Some(r.provider.into())),
            ("model", r.model.map(Value::from)),
            ("modelUnconfirmed", r.model_unconfirmed.map(Value::Bool)),
            ("role", Some(r.role.as_str().into())),
            ("phase", Some(r.phase.as_str().into())),
            ("source", Some(r.source.as_str().into())),
            ("status", Some(r.status.as_str().into())),
            ("awaitsOwner", r.awaits_owner.map(Value::Bool)),
            ("reason", Some(Value::String(r.reason))),
            ("task", Some(task_json(&r.task))),
            ("timestamp", Some(timestamp(r.timestamp))),
            ("identityKey", r.identity_key.map(Value::from)),
            ("chatId", r.chat_id.map(Value::from)),
            ("taskRunId", r.task_run_id.map(Value::from)),
            ("telemetry", telemetry),
        ]);
        note(&self.0, vec!["outcome".into(), record]);
        Ok(())
    }
}

struct Recorder(Calls);

impl MetricsRecording for Recorder {
    fn start_task(&self, _task: TaskStart) -> Result<String, AppError> {
        Err(AppError::new("not called"))
    }

    fn end_task(&self, id: &str, r: TaskEnd) -> Result<(), AppError> {
        let result = object(vec![
            ("agentPhase", Some(r.agent_phase.as_str().into())),
            ("iterations", Some(num(r.iterations))),
            ("toolCallCount", Some(num(r.tool_call_count))),
            ("hitMaxIterations", r.hit_max_iterations.map(Value::Bool)),
            (
                "terminatedByIterationBudget",
                r.terminated_by_iteration_budget.map(Value::Bool),
            ),
        ]);
        note(&self.0, vec!["endTask".into(), id.into(), result]);
        Ok(())
    }
}

struct NoProviders;
impl PickedProviders for NoProviders {}
impl RoutingProviders for NoProviders {
    fn get_provider(
        &self,
        _k: &str,
    ) -> Result<Rc<dyn sb_contracts::agents::providers::provider_interface::IAIProvider>, AppError>
    {
        Ok(provider("none"))
    }
}

struct NoTask;
impl TaskClassifying for NoTask {
    fn classify(&self, _p: &str) -> TaskClassification {
        unreachable!("the strategy is fixed")
    }
}

fn routing(
    metrics: Option<Rc<dyn UsageMetrics>>,
    rate_limiter: Option<Rc<dyn UsageRateLimiter>>,
) -> SupervisorRoutingContext {
    SupervisorRoutingContext {
        provider_manager: Rc::new(NoProviders),
        provider_router: None,
        model_intelligence: None,
        metrics,
        rate_limiter,
        task_classifier: Rc::new(NoTask),
        health: sb_providers::agents::providers::provider_health::ProviderHealthRegistry::new(
            Default::default(),
            Default::default(),
        ),
    }
}

struct Accounting {
    calls: Calls,
    metrics: Option<Rc<dyn UsageMetrics>>,
    limiter: Option<Rc<dyn UsageRateLimiter>>,
    router: Option<Rc<dyn PhaseRecorder>>,
    recorder: Option<Rc<dyn MetricsRecording>>,
    task_run: Option<String>,
}

impl RoutingContextSource for Accounting {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        note(&self.calls, vec!["ctx".into()]);
        routing(self.metrics.clone(), self.limiter.clone())
    }
}

impl AccountingDeps for Accounting {
    fn resolve_task_run_id(&self, chat: Option<&str>, explicit: Option<&str>) -> Option<String> {
        note(
            &self.calls,
            vec!["resolve".into(), opt(chat), opt(explicit)],
        );
        explicit
            .map(str::to_owned)
            .or_else(|| self.task_run.clone())
    }
    fn provider_router(&self) -> Option<Rc<dyn PhaseRecorder>> {
        self.router.clone()
    }
    fn metrics_recorder(&self) -> Option<Rc<dyn MetricsRecording>> {
        self.recorder.clone()
    }
    fn metrics(&self) -> Option<Rc<dyn UsageMetrics>> {
        self.metrics.clone()
    }
    fn rate_limiter(&self) -> Option<Rc<dyn UsageRateLimiter>> {
        self.limiter.clone()
    }
}

struct Debits(Calls);

impl Budget for Debits {
    fn remaining_output_tokens(&self) -> f64 {
        0.0
    }
    fn remaining_cost_usd(&self) -> f64 {
        0.0
    }
    fn input_tokens_seen(&self) -> f64 {
        0.0
    }
    fn debit(&self, u: Debit) {
        note(
            &self.0,
            vec![
                "debit".into(),
                num(u.input_tokens),
                num(u.output_tokens),
                opt(u.cost_usd.map(num)),
            ],
        );
    }
    fn carve_child(&self, _w: f64, _t: f64) -> BudgetSlice {
        unreachable!()
    }
    fn raise_output_cap(&self, _c: f64) -> bool {
        false
    }
    fn output_token_cap(&self) -> f64 {
        0.0
    }
    fn spent_output_tokens(&self) -> f64 {
        0.0
    }
}

fn parse_word<T: Copy>(all: &[T], name: fn(T) -> &'static str, word: &str) -> T {
    *all.iter().find(|v| name(**v) == word).unwrap()
}

fn execution_phase(word: &str) -> ExecutionPhase {
    use ExecutionPhase::*;
    parse_word(
        &[Planning, Executing, Reflecting, Replanning],
        ExecutionPhase::as_str,
        word,
    )
}

fn trace_source(word: &str) -> ExecutionTraceSource {
    use ExecutionTraceSource::*;
    parse_word(
        &[
            ToolTurnAffinity,
            ShellReview,
            SupervisorStrategy,
            ConsensusReview,
        ],
        ExecutionTraceSource::as_str,
        word,
    )
}

fn classification(v: &Value) -> TaskClassification {
    let parse = |key: &str| text(v, key).unwrap();
    TaskClassification {
        r#type: serde_word_type(&parse("type")),
        complexity: serde_word_complexity(&parse("complexity")),
        criticality: serde_word_criticality(&parse("criticality")),
    }
}

fn serde_word_type(word: &str) -> TaskType {
    parse_word(
        &[
            TaskType::Debugging,
            TaskType::Analysis,
            TaskType::SimpleQuestion,
            TaskType::CodeGeneration,
        ],
        TaskType::as_str,
        word,
    )
}

fn serde_word_complexity(word: &str) -> TaskComplexity {
    use TaskComplexity::*;
    parse_word(
        &[Trivial, Simple, Moderate, Complex],
        TaskComplexity::as_str,
        word,
    )
}

fn serde_word_criticality(word: &str) -> TaskCriticality {
    use TaskCriticality::*;
    parse_word(&[Low, Medium, High], TaskCriticality::as_str, word)
}

fn role(word: &str) -> ExecutionRole {
    use ExecutionRole::*;
    parse_word(
        &[Planner, Executor, Reviewer, Synthesizer],
        ExecutionRole::as_str,
        word,
    )
}

fn assignment(v: &Value) -> SupervisorAssignment {
    SupervisorAssignment {
        role: role(&text(v, "role").unwrap()),
        provider_name: text(v, "providerName").unwrap(),
        model_id: text(v, "modelId"),
        provider: provider(&text(v, "providerLabel").unwrap_or_default()),
        reason: text(v, "reason").unwrap(),
        trace_source: text(v, "traceSource").map(|s| trace_source(&s)),
        assignment_version: None,
        catalog_version: None,
        served_by: get(v, "servedBy").map(|s| ProviderServedBy {
            provider: text(s, "provider").unwrap(),
            model: text(s, "model"),
        }),
        substitution: None,
    }
}

fn accounting(input: &Value, case: &str) -> Value {
    let calls: Calls = Rc::default();
    let metrics: Option<Rc<dyn UsageMetrics>> =
        flag(input, "metrics").then(|| Rc::new(Metrics(calls.clone())) as _);
    let limiter_throws = flag(input, "limiterThrows");
    let limiter: Option<Rc<dyn UsageRateLimiter>> =
        flag(input, "limiter").then(|| Rc::new(Limiter(calls.clone(), limiter_throws)) as _);
    let deps = Rc::new(Accounting {
        calls: calls.clone(),
        metrics: metrics.clone(),
        limiter: limiter.clone(),
        router: flag(input, "router").then(|| Rc::new(Router(calls.clone())) as _),
        recorder: flag(input, "recorder").then(|| Rc::new(Recorder(calls.clone())) as _),
        task_run: text(input, "taskRun"),
    });
    let sink_throws = flag(input, "sinkThrows");
    let tracker = Rc::new(IterationHealthTracker::new());
    let mut run_ctx = run_context();
    run_ctx.health_adapter = Rc::new(
        sb_kernel::agent_core::control::iteration_health_core_adapter::IterationHealthCoreAdapter::new(
            tracker.clone(),
            "",
        ),
    );
    let debits: Rc<dyn Budget> = Rc::new(Debits(calls.clone()));
    mark(case);
    let mut results: Vec<Value> = Vec::new();
    for op in items(input, "ops") {
        let usage_sink = |label: &'static str| {
            let calls = calls.clone();
            Rc::new(move |u: TaskUsageEvent| {
                note(&calls, usage_values(label, &u));
                Ok(())
            }) as Rc<dyn Fn(TaskUsageEvent) -> Result<(), sb_contracts::AppError>>
        };
        let mut run = || -> Result<(), AppError> {
            match text(op, "kind").unwrap().as_str() {
                "usage" => {
                    let sink = flag(op, "sink").then(|| usage_sink("onUsage"));
                    record_provider_usage(
                        deps.as_ref(),
                        &text(op, "provider").unwrap(),
                        get(op, "usage").map(provider_usage).as_ref(),
                        sink.as_deref(),
                        text(op, "model").as_deref(),
                    )?;
                }
                "aux" => {
                    let sink = flag(op, "sink").then(|| usage_sink("sink"));
                    record_auxiliary_usage(
                        deps.as_ref(),
                        &text(op, "provider").unwrap(),
                        get(op, "usage").map(provider_usage).as_ref(),
                        sink.as_deref(),
                        text(op, "model").as_deref(),
                    )?;
                }
                "consensus" => {
                    let sink = flag(op, "sink").then(|| usage_sink("onUsage"));
                    let consensus = consensus_usage_sink(deps.clone(), sink);
                    for e in items(op, "events") {
                        consensus(event_of(e))?;
                    }
                }
                "ledger" => {
                    let ledger = create_provider_usage_ledger(ProviderUsageLedgerDeps {
                        metrics: metrics.clone(),
                        rate_limiter: limiter.clone(),
                        budget: flag(input, "ledgerBudget").then(|| {
                            Rc::new(Book(calls.clone(), flag(input, "ledgerThrows"))) as _
                        }),
                    });
                    let served = get(op, "served").unwrap();
                    let b = get(op, "billing").unwrap();
                    let billing = if let Some(run) = get(b, "run") {
                        let calls = calls.clone();
                        ProviderCallBilling::Run(RunBilling {
                            purpose: text(b, "purpose").unwrap(),
                            on_usage: flag(run, "onUsage").then(|| {
                                Rc::new(move |u: TaskUsageEvent| {
                                    note(&calls, usage_values("ledgerUsage", &u));
                                    if sink_throws {
                                        return Err(AppError::new("sink refused"));
                                    }
                                    Ok(())
                                })
                                    as Rc<dyn Fn(TaskUsageEvent) -> Result<(), AppError>>
                            }),
                            served: None,
                        })
                    } else {
                        ProviderCallBilling::Ownerless(OwnerlessBilling {
                            purpose: text(b, "purpose").unwrap(),
                            ownerless: match text(b, "ownerless").unwrap().as_str() {
                                "daemon" => BudgetSource::Daemon,
                                "agent" => BudgetSource::Agent,
                                "chat" => BudgetSource::Chat,
                                _ => BudgetSource::Verification,
                            },
                            campaign_id: text(b, "campaignId"),
                            served: None,
                        })
                    };
                    ledger.record(
                        ServedUsage {
                            provider: text(served, "provider").unwrap(),
                            model: text(served, "model"),
                            usage: provider_usage(get(served, "usage").unwrap()),
                        },
                        &billing,
                    )?;
                }
                "trace" | "outcome" => {
                    let p = get(op, "params").unwrap();
                    let assignment = assignment(get(p, "assignment").unwrap());
                    let phase = execution_phase(&text(p, "phase").unwrap());
                    let source = text(p, "source").map(|s| trace_source(&s));
                    let task = classification(get(p, "task").unwrap());
                    let chat_id = text(p, "chatId");
                    let identity_key = text(p, "identityKey").unwrap();
                    let task_run_id = text(p, "taskRunId");
                    if text(op, "kind").unwrap() == "trace" {
                        record_execution_trace(
                            deps.as_ref(),
                            &RecordExecutionTraceParams {
                                chat_id,
                                identity_key,
                                assignment,
                                phase,
                                source,
                                task,
                                reason: text(p, "reason"),
                                task_run_id,
                            },
                        )?;
                    } else {
                        let status = text(p, "status").unwrap();
                        use PhaseOutcomeStatus::*;
                        record_phase_outcome(
                            deps.as_ref(),
                            &RecordPhaseOutcomeParams {
                                chat_id,
                                identity_key,
                                assignment,
                                phase,
                                status: parse_word(
                                    &[Approved, Continued, Failed, Replanned],
                                    PhaseOutcomeStatus::as_str,
                                    &status,
                                ),
                                task,
                                source,
                                reason: js_text(p, "reason"),
                                telemetry: get(p, "telemetry").map(|t| PhaseOutcomeTelemetry {
                                    verifier_decision: text(t, "verifierDecision").map(|d| {
                                        use VerifierDecision::*;
                                        parse_word(
                                            &[Approve, Continue, Replan],
                                            VerifierDecision::as_str,
                                            &d,
                                        )
                                    }),
                                    retry_count: number(t, "retryCount"),
                                    input_tokens: number(t, "inputTokens"),
                                    output_tokens: number(t, "outputTokens"),
                                    ..PhaseOutcomeTelemetry::default()
                                }),
                                task_run_id,
                                awaits_owner: get(p, "awaitsOwner").and_then(Value::as_bool),
                            },
                        )?;
                    }
                }
                "metricEnd" => {
                    let r = get(op, "result").unwrap();
                    record_metric_end(
                        deps.as_ref(),
                        text(op, "metricId").as_deref(),
                        TaskEnd {
                            agent_phase: if text(r, "agentPhase").unwrap() == "complete" {
                                AgentPhase::Complete
                            } else {
                                AgentPhase::Failed
                            },
                            iterations: number(r, "iterations").unwrap(),
                            tool_call_count: number(r, "toolCallCount").unwrap(),
                            hit_max_iterations: get(r, "hitMaxIterations").and_then(Value::as_bool),
                            terminated_by_iteration_budget: get(r, "terminatedByIterationBudget")
                                .and_then(Value::as_bool),
                        },
                    )?;
                }
                "classify" => {
                    let times = number(op, "times").unwrap() as usize;
                    for _ in 0..times {
                        let verdict =
                            classify_agent_core_failure(&text(op, "provider").unwrap(), &run_ctx);
                        assert_eq!(verdict.task_cancel_reason, None);
                        results.push(object(vec![("taskCancelReason", Some(Value::Null))]));
                    }
                }
                other => panic!("{other}"),
            }
            Ok(())
        };
        let done = if flag(input, "runBudget") {
            with_run_budget(Some(debits.clone()), &mut run)
        } else {
            run()
        };
        results.push(match done {
            Ok(()) => "ok".into(),
            Err(e) => object(vec![("err", Some(e.message.into()))]),
        });
    }
    let calls = std::mem::take(&mut *calls.borrow_mut());
    object(vec![
        ("calls", Some(array(calls))),
        ("results", Some(array(results))),
        (
            "health",
            Some(array(vec![
                num(tracker.get_total_failures()),
                num(tracker.get_failure_rate()),
            ])),
        ),
        ("logs", Some(logs(case))),
    ])
}

struct Providers {
    calls: Calls,
    info: Option<ActiveInfo>,
    snapshot: Option<f64>,
}

impl PickedProviders for Providers {
    fn get_active_info(&self, key: &str) -> Result<Option<ActiveInfo>, AppError> {
        note(&self.calls, vec!["info".into(), key.into()]);
        Ok(self.info.clone())
    }
}

impl RoutingProviders for Providers {
    fn get_provider(
        &self,
        _k: &str,
    ) -> Result<Rc<dyn sb_contracts::agents::providers::provider_interface::IAIProvider>, AppError>
    {
        Ok(provider("none"))
    }
}

impl EngineProviderManager for Providers {
    fn get_catalog_snapshot(&self, key: &str) -> Result<Option<f64>, AppError> {
        note(&self.calls, vec!["snapshot".into(), key.into()]);
        Ok(self.snapshot)
    }
}

struct Synthesis(Rc<Providers>);

impl SynthesisDeps for Synthesis {
    fn provider_manager(&self) -> Rc<dyn EngineProviderManager> {
        self.0.clone()
    }
}

/// The evidence of an empty run; the projection does not read it.
fn blank_result() -> VerifierPipelineResult {
    let empty = JsString::new();
    let state = create_initial_state(empty.clone());
    let task = sb_verify::agents::autonomy::verifier_pipeline::ReviewTask {
        r#type: String::new(),
        complexity: TaskComplexity::Simple,
        criticality: TaskCriticality::Low,
    };
    let verification =
        sb_verify::agents::autonomy::self_verification::SelfVerification::new().get_state();
    let evidence =
        sb_verify::agents::autonomy::verifier_pipeline::collect_verifier_pipeline_evidence(
            &VerifierPipelineParams {
                prompt: &empty,
                draft: &empty,
                state: &state,
                task: &task,
                verification_state: &verification,
                build_verification_gate: None,
                conformance_gate: None,
                log_entries: &[],
                chat_id: "chat-1",
                task_started_at_ms: 0.0,
                build_tools_available: None,
                available_tool_names: None,
                project_path: None,
                tools_root: None,
            },
            None,
        )
        .unwrap();
    VerifierPipelineResult {
        decision: VerifierPipelineDecision::Approve,
        gate: None,
        summary: String::new(),
        checks: Vec::new(),
        evidence,
        review_decision: None,
        stage_results: None,
    }
}

fn check_status(word: &str) -> VerifierCheckStatus {
    use VerifierCheckStatus::*;
    parse_word(
        &[Clean, Issues, NotApplicable],
        VerifierCheckStatus::as_str,
        word,
    )
}

fn stage_status(word: &str) -> CompletionReviewStageStatus {
    match word {
        "clean" => CompletionReviewStageStatus::Clean,
        "issues" => CompletionReviewStageStatus::Issues,
        _ => CompletionReviewStageStatus::NotApplicable,
    }
}

fn verifier_result(v: &Value) -> VerifierPipelineResult {
    use VerifierName::*;
    let mut result = blank_result();
    result.decision = match text(v, "decision").unwrap().as_str() {
        "approve" => VerifierPipelineDecision::Approve,
        "continue" => VerifierPipelineDecision::Continue,
        _ => VerifierPipelineDecision::Replan,
    };
    result.checks = items(v, "checks")
        .iter()
        .map(|c| VerifierCheck {
            name: parse_word(
                &[
                    Build,
                    TargetedRepro,
                    Conformance,
                    Logs,
                    CompletionReview,
                    UnityConsole,
                ],
                VerifierName::as_str,
                &text(c, "name").unwrap(),
            ),
            escalate: None,
            status: check_status(&text(c, "status").unwrap()),
            summary: js_text(c, "summary").unwrap(),
            gate: js_text(c, "gate"),
        })
        .collect();
    let list = |v: &Value, key: &str| {
        get(v, key).map(|_| {
            items(v, key)
                .iter()
                .map(|s| match s {
                    Value::String(s) => s.clone(),
                    _ => unreachable!(),
                })
                .collect::<Vec<_>>()
        })
    };
    result.review_decision = get(v, "reviewDecision").map(|d| CompletionReviewDecision {
        reviews: get(d, "reviews").map(|r| CompletionReviews {
            code: js_text(r, "code"),
            simplify: js_text(r, "simplify"),
            security: js_text(r, "security"),
        }),
        findings: list(d, "findings"),
        ..CompletionReviewDecision::default()
    });
    result.stage_results = get(v, "stageResults").map(|_| {
        items(v, "stageResults")
            .iter()
            .map(|s| CompletionReviewStageResult {
                stage: match text(s, "stage").unwrap().as_str() {
                    "code" => CompletionReviewStageName::Code,
                    "simplify" => CompletionReviewStageName::Simplify,
                    _ => CompletionReviewStageName::Security,
                },
                status: stage_status(&text(s, "status").unwrap()),
                summary: None,
                findings: list(s, "findings"),
                required_actions: None,
                open_investigations: None,
            })
            .collect()
    });
    result
}

fn worker_result(files: Vec<String>) -> WorkerRunResult {
    WorkerRunResult {
        status: WorkerRunStatus::Completed,
        final_summary: JsString::new(),
        visible_response: JsString::new(),
        provider: String::new(),
        model: None,
        catalog_version: String::new(),
        assignment_version: 0.0,
        workspace_id: None,
        touched_files: files,
        tool_trace: Vec::new(),
        verification_results: Vec::new(),
        review_findings: Vec::new(),
        artifacts: Vec::new(),
        reason: None,
    }
}

struct Lease(String, String);

#[async_trait::async_trait(?Send)]
impl sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLease for Lease {
    fn id(&self) -> String {
        self.0.clone()
    }
    fn kind(&self) -> sb_contracts::agents::multi::workspace_lease_manager::WorkspaceLeaseKind {
        unreachable!()
    }
    fn source_root(&self) -> String {
        String::new()
    }
    fn lease_root(&self) -> String {
        String::new()
    }
    fn path(&self) -> String {
        self.1.clone()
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
    async fn commit(
        &self,
    ) -> Result<sb_contracts::agents::multi::workspace_commit_result::WorkspaceCommitResult, AppError>
    {
        unreachable!()
    }
    async fn release(&self) -> Result<(), AppError> {
        unreachable!()
    }
}

fn projection(input: &Value) -> Value {
    let calls: Calls = Rc::default();
    let mut ctx = run_context();
    {
        let mut verification = ctx.self_verification.borrow_mut();
        for file in strings(input, "verified") {
            let mut o = Object::new();
            o.insert("path", file.as_str());
            verification
                .track(
                    "file_write",
                    &o,
                    &sb_contracts::agents::providers::provider_core_interface::ToolResult {
                        tool_call_id: Value::from("1"),
                        content: "ok".into(),
                        is_error: Some(false),
                        metadata: None,
                    },
                )
                .unwrap();
        }
    }
    ctx.worker_collector = get(input, "collector").map(|c| {
        Rc::new(RefCell::new(WorkerRunCollector {
            child_worker_results: items(c, "children")
                .iter()
                .map(|f| {
                    worker_result(
                        f.as_array()
                            .unwrap()
                            .iter()
                            .map(|s| match s {
                                Value::String(s) => s.to_string_lossy(),
                                _ => unreachable!(),
                            })
                            .collect(),
                    )
                })
                .collect(),
            verifier_result: get(c, "result").map(verifier_result),
            ..WorkerRunCollector::default()
        }))
    });
    ctx.last_assignment = RefCell::new(get(input, "assignment").map(|a| SupervisorAssignment {
        role: ExecutionRole::Executor,
        provider_name: text(a, "providerName").unwrap(),
        model_id: text(a, "modelId"),
        provider: provider("p"),
        reason: String::new(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }));
    ctx.workspace_lease = get(input, "lease")
        .map(|l| Rc::new(Lease(text(l, "id").unwrap(), text(l, "path").unwrap())) as _);
    ctx.workspace_lease_retained = get(input, "retained").and_then(Value::as_bool);
    let deps = Synthesis(Rc::new(Providers {
        calls: calls.clone(),
        info: get(input, "info").map(|i| ActiveInfo {
            provider_name: text(i, "providerName"),
            model: text(i, "model"),
            selection_mode: None,
        }),
        snapshot: get(input, "snapshot").map(|s| number(s, "assignmentVersion").unwrap()),
    }));
    let trace = items(input, "trace")
        .iter()
        .map(|t| ToolTraceRow {
            tool_name: text(t, "toolName").unwrap(),
            success: flag(t, "success"),
            args: js_text(t, "args"),
            tool_call_id: text(t, "toolCallId").unwrap().into(),
            result_text: js_text(t, "resultText"),
        })
        .collect();
    let out = build_result_projection(
        &deps,
        &ResultProjectionParams {
            r#final: SynthesizedFinal {
                text: JsString::new(),
                summary: js_text(input, "summary").unwrap(),
            },
            tool_trace: trace,
            touched_files: strings(input, "touched"),
        },
        &ctx,
    )
    .unwrap();
    let names = |files: Vec<String>| array(files.into_iter().map(Value::from).collect());
    let projection = object(vec![
        ("provider", Some(out.provider.into())),
        ("model", out.model.map(Value::from)),
        ("catalogVersion", Some(out.catalog_version.into())),
        ("assignmentVersion", Some(num(out.assignment_version))),
        ("workspaceId", out.workspace_id.map(Value::from)),
        ("touchedFiles", Some(names(out.touched_files))),
        (
            "toolTrace",
            Some(array(
                out.tool_trace
                    .into_iter()
                    .map(|t| {
                        object(vec![
                            ("toolName", Some(t.tool_name.into())),
                            ("toolCallId", t.tool_call_id.map(Value::from)),
                            ("success", Some(Value::Bool(t.success))),
                            ("summary", Some(Value::String(t.summary))),
                            ("args", t.args.map(Value::String)),
                            ("timestamp", Some(num(t.timestamp))),
                        ])
                    })
                    .collect(),
            )),
        ),
        (
            "verificationResults",
            Some(array(
                out.verification_results
                    .into_iter()
                    .map(|v| {
                        object(vec![
                            ("name", Some(v.name.into())),
                            ("status", Some(v.status.as_str().into())),
                            ("summary", Some(Value::String(v.summary))),
                        ])
                    })
                    .collect(),
            )),
        ),
        (
            "reviewFindings",
            Some(array(
                out.review_findings
                    .into_iter()
                    .map(|f| {
                        object(vec![
                            ("source", Some(f.source.as_str().into())),
                            ("severity", Some(f.severity.as_str().into())),
                            ("message", Some(Value::String(f.message))),
                        ])
                    })
                    .collect(),
            )),
        ),
        (
            "artifacts",
            Some(array(
                out.artifacts
                    .into_iter()
                    .map(|a| {
                        object(vec![
                            ("kind", Some(a.kind.as_str().into())),
                            ("summary", Some(Value::String(a.summary))),
                            ("path", a.path.map(Value::from)),
                        ])
                    })
                    .collect(),
            )),
        ),
    ]);
    let calls = std::mem::take(&mut *calls.borrow_mut());
    let verified = names(ctx.self_verification.borrow().get_state().touched_files);
    object(vec![
        ("calls", Some(array(calls))),
        ("projection", Some(projection)),
        ("verified", Some(verified)),
    ])
}

struct Prep {
    calls: Calls,
    tools: Vec<String>,
}

impl RoutingContextSource for Prep {
    fn get_supervisor_routing_context(&self) -> SupervisorRoutingContext {
        self.calls.borrow_mut().push("ctx".into());
        routing(None, None)
    }
}

impl PrepareIterationDeps for Prep {
    fn build_worker_tool_definitions(
        &self,
        task: &TaskClassification,
    ) -> Result<Vec<ToolDefinition>, AppError> {
        note(&self.calls, vec!["tools".into(), task_json(task)]);
        let mut schema = Object::new();
        schema.insert("type", "object");
        Ok(self
            .tools
            .iter()
            .map(|name| ToolDefinition {
                name: name.clone(),
                description: format!("d {name}"),
                input_schema: schema.clone(),
            })
            .collect())
    }
}

fn phase(word: &str) -> AgentPhase {
    use AgentPhase::*;
    parse_word(
        &[
            Planning, Executing, Reflecting, Replanning, Complete, Failed,
        ],
        AgentPhase::as_str,
        word,
    )
}

fn prepare(input: &Value) -> Value {
    let calls: Calls = Rc::default();
    let tracker = Rc::new(IterationHealthTracker::new());
    for ok in items(input, "health") {
        if ok.as_bool().unwrap() {
            tracker.record_success();
        } else {
            tracker.record_failure("p");
        }
    }
    let task = js_text(input, "task").unwrap();
    let mut state = create_initial_state(task.clone());
    state.phase = phase(&text(input, "phase").unwrap());
    state.iteration = number(input, "iteration").unwrap();
    state.plan = js_text(input, "plan");
    state.last_reflection = js_text(input, "reflection");
    let list = |key: &str| {
        items(input, key)
            .iter()
            .map(|s| match s {
                Value::String(s) => s.clone(),
                _ => unreachable!(),
            })
            .collect::<Vec<_>>()
    };
    state.failed_approaches = list("failed");
    state.learned_insights = list("insights");
    state.step_results = items(input, "steps")
        .iter()
        .map(|s| StepResult {
            tool_name: text(s, "toolName").unwrap(),
            success: flag(s, "success"),
            summary: js_text(s, "summary").unwrap(),
            timestamp: number(s, "timestamp").unwrap(),
            error_category: None,
            input_signature: None,
            target_path: None,
            command: None,
        })
        .collect();
    let strategy = get(input, "strategy").unwrap();
    let part = |key: &str| assignment(get(strategy, key).unwrap());
    let strategy = SupervisorExecutionStrategy {
        task: classification(get(strategy, "task").unwrap()),
        planner: part("planner"),
        executor: part("executor"),
        reviewer: part("reviewer"),
        synthesizer: part("synthesizer"),
        uses_multiple_providers: flag(strategy, "usesMultipleProviders"),
        provider_pinned: false,
    };
    let affinity = get(input, "affinity").map(|a| {
        let mut pinned = assignment(a);
        pinned.provider = provider("pinned-provider");
        pinned
    });
    let deps = Prep {
        calls: calls.clone(),
        tools: strings(input, "tools"),
    };
    let journal = sb_verify::agents::autonomy::execution_journal::ExecutionJournal::new(&task);
    let params = PrepareIterationParams {
        prompt: task.clone(),
        identity_key: "user-1".to_owned(),
        agent_state: state,
        system_prompt: js_text(input, "systemPrompt").unwrap(),
        fallback_provider: provider("fallback"),
        tool_turn_affinity: affinity,
        project_world_fingerprint: None,
        enable_goal_detection: flag(input, "goal"),
        fixed_execution_strategy: Some(strategy),
        iteration_health: get(input, "health").map(|_| tracker.clone()),
    };
    let prepared = prepare_iteration(&deps, &params, &journal).unwrap();
    let a = &prepared.current_assignment;
    let awareness = build_provider_health_awareness(&tracker).unwrap();
    let calls = std::mem::take(&mut *calls.borrow_mut());
    object(vec![
        ("calls", Some(array(calls))),
        (
            "activePrompt",
            Some(Value::String(prepared.active_prompt.clone())),
        ),
        (
            "turnContext",
            Some(Value::String(prepared.turn_context.clone())),
        ),
        (
            "assignment",
            Some(object(vec![
                ("providerName", Some(a.provider_name.as_str().into())),
                ("modelId", a.model_id.as_deref().map(Value::from)),
                ("reason", Some(a.reason.as_str().into())),
                ("role", Some(a.role.as_str().into())),
                ("traceSource", a.trace_source.map(|s| s.as_str().into())),
            ])),
        ),
        ("provider", Some(prepared.current_provider.name().into())),
        (
            "tools",
            Some(array(
                prepared
                    .current_tool_names
                    .iter()
                    .map(|n| n.as_str().into())
                    .collect(),
            )),
        ),
        ("awareness", Some(opt(awareness))),
    ])
}

struct Render {
    calls: Calls,
    manager: Rc<sb_session::agents::orchestrator_session_manager::SessionManager>,
    language: String,
    store: Option<Rc<dyn ProfileStore>>,
    response: Option<Option<RunResponse>>,
    budget: BudgetDeps,
}

impl RenderDeps for Render {
    fn budget_deps(&self) -> BudgetDeps {
        self.budget.clone()
    }
    fn session_manager(
        &self,
    ) -> Rc<sb_session::agents::orchestrator_session_manager::SessionManager> {
        self.manager.clone()
    }
    fn user_profile_store(&self) -> Option<Rc<dyn ProfileStore>> {
        self.store.clone()
    }
    fn default_language(&self) -> String {
        self.language.clone()
    }
    fn run_response(&self, chat_id: &str) -> Result<Option<RunResponse>, AppError> {
        Ok(match &self.response {
            Some(response) => {
                note(&self.calls, vec!["response".into(), chat_id.into()]);
                response.clone()
            }
            None => None,
        })
    }
}

struct Config(Option<f64>);
impl BudgetManagerView for Config {
    fn interactive_token_budget(&self) -> Result<Option<f64>, AppError> {
        Ok(self.0)
    }
}

fn budget_deps(manager: Option<&Value>, fixed: f64) -> BudgetDeps {
    let manager: Option<Rc<dyn BudgetManagerView>> = manager
        .filter(|m| !matches!(m, Value::Null))
        .map(|m| Rc::new(Config(number(m, "interactiveTokenBudget"))) as _);
    BudgetDeps {
        unified_budget_manager: Rc::new(move || manager.clone()),
        task_config: TaskConfig {
            concurrency_limit: 1.0,
            message_burst_window_ms: 0.0,
            message_burst_max_messages: 1.0,
            interactive_max_iterations: 1.0,
            interactive_token_budget: fixed,
            background_epoch_max_iterations: 1.0,
            background_auto_continue: false,
            interactive_auto_continue: false,
            background_max_epochs: 1.0,
        },
        max_iterations: None,
        stream_initial_timeout_ms: 1.0,
        stream_stall_timeout_ms: 1.0,
    }
}

fn visible(session: &sb_session::agents::orchestrator_session_manager::SessionRef) -> Value {
    array(
        session
            .borrow()
            .visible_messages
            .clone()
            .unwrap_or_default()
            .iter()
            .map(|m| Value::Object((**m).clone()))
            .collect(),
    )
}

fn sent(channel: &Channel) -> Value {
    array(channel.sent.borrow().clone())
}

fn pair(v: (JsString, bool)) -> Value {
    object(vec![
        ("text", Some(Value::String(v.0))),
        ("marked", Some(Value::Bool(v.1))),
    ])
}

fn emit(input: &Value, case: &str) -> Value {
    let (input, case) = (input.clone(), case.to_owned());
    sb_rt::run(async move { emit_in(&input, &case).await }).unwrap()
}

async fn emit_in(input: &Value, case: &str) -> Value {
    let calls: Calls = Rc::default();
    let channel: Rc<Channel> = Rc::default();
    let response = get(input, "response").map(|r| {
        let a = get(r, "attribution").unwrap();
        RunResponse {
            footer: text(r, "footer").unwrap(),
            attribution: ResponseAttribution {
                instinct_ids: strings(a, "instinctIds"),
                warned_rules: Vec::new(),
                run_id: text(a, "runId"),
                requester_user_id: None,
            },
        }
    });
    let lang = text(input, "lang").unwrap();
    let deps: Rc<Render> = Rc::new(Render {
        calls: calls.clone(),
        manager: session_manager(channel.clone()),
        response: (!(response.is_none() && lang == "de")).then_some(response),
        language: lang,
        store: None,
        budget: budget_deps(None, 0.0),
    });
    let session = session();
    let raw = js_text(input, "raw").unwrap();
    mark(case);
    let visible_text = flag(input, "visible").then(|| raw.clone());
    let sanitized = sanitize_blocked_visible_text(deps.as_ref(), &raw).unwrap();
    let out = emit_visible_boundary(deps, "chat-1".to_owned(), session.clone(), visible_text)
        .await
        .unwrap();
    let calls = std::mem::take(&mut *calls.borrow_mut());
    object(vec![
        ("sanitized", Some(pair(sanitized))),
        ("out", Some(pair(out))),
        ("calls", Some(array(calls))),
        ("sent", Some(self::sent(&channel))),
        ("visible", Some(visible(&session))),
        ("logs", Some(logs(case))),
    ])
}

struct Profiles {
    calls: Calls,
    language: Option<Option<String>>,
}

impl ProfileStore for Profiles {
    fn get_profile(&self, key: &str) -> Result<Option<UserProfile>, AppError> {
        note(&self.calls, vec!["profile".into(), key.into()]);
        // The original reads only `language`; a profile without one falls back like none.
        Ok(match &self.language {
            Some(Some(language)) => Some(UserProfile {
                chat_id: key.to_owned(),
                display_name: None,
                language: language.clone(),
                timezone: None,
                active_persona: String::new(),
                preferences: Value::Null,
                context_summary: None,
                last_topics: Value::Null,
                first_seen_at: 0.0,
                last_seen_at: 0.0,
            }),
            _ => None,
        })
    }
}

fn budget_notice(input: &Value, case: &str) -> Value {
    let (input, case) = (input.clone(), case.to_owned());
    sb_rt::run(async move { budget_notice_in(&input, &case).await }).unwrap()
}

async fn budget_notice_in(input: &Value, case: &str) -> Value {
    let calls: Calls = Rc::default();
    let channel: Rc<Channel> = Rc::default();
    let deps: Rc<Render> = Rc::new(Render {
        calls: calls.clone(),
        manager: session_manager(channel.clone()),
        language: text(input, "lang").unwrap(),
        store: flag(input, "store").then(|| {
            Rc::new(Profiles {
                calls: calls.clone(),
                language: get(input, "profile").map(|p| text(p, "language")),
            }) as _
        }),
        response: None,
        budget: budget_deps(get(input, "manager"), number(input, "static").unwrap()),
    });
    let ctx = run_context();
    ctx.cumulative_output_tokens
        .set(number(input, "used").unwrap());
    let ctx = Rc::new(ctx);
    let session = ctx.session.clone();
    mark(case);
    port_render_interactive_budget_exceeded(deps, ctx)
        .await
        .unwrap();
    let calls = std::mem::take(&mut *calls.borrow_mut());
    object(vec![
        ("calls", Some(array(calls))),
        ("sent", Some(sent(&channel))),
        ("visible", Some(visible(&session))),
        ("logs", Some(logs(case))),
    ])
}

fn event(input: &Value) -> Value {
    let visible_text = js_text(input, "visibleText").unwrap();
    let reason = text(input, "reason").unwrap();
    let body = match text(input, "type").unwrap().as_str() {
        "backoff" => EmittableEvent::Backoff { ms: 1.0, reason },
        "ask_user" => EmittableEvent::AskUser {
            question: "q".into(),
            visible_text,
        },
        "show_plan" => EmittableEvent::ShowPlan { visible_text },
        "run.ending" => EmittableEvent::RunEnding { reason },
        _ => EmittableEvent::IntentAck {
            summary: "s".into(),
        },
    };
    let event = AgentEvent {
        base: AgentEventBase::default(),
        body,
    };
    let mut out = Vec::new();
    render_interactive_resilience_event(
        &event,
        &text(input, "lang").unwrap(),
        &mut |text, transient| {
            out.push(array(vec![Value::String(text), Value::Bool(transient)]));
        },
    )
    .unwrap();
    array(out)
}

#[test]
fn replays_the_recorded_cases() {
    let _ = sb_log::create_logger(
        "debug",
        std::env::temp_dir().join("eng2-pure.log").to_str().unwrap(),
    );
    let mut folders =
        vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sb-engine/W7-ENG2")];
    if let Ok(held_out) = std::env::var("SB_HELD_OUT_ENG2") {
        folders.push(held_out.into());
    }
    for folder in folders {
        assert_replay(&folder.join("pure.json"), |case| {
            let out = match case.op.as_str() {
                "accounting" => accounting(&case.input, &case.name),
                "projection" => projection(&case.input),
                "prepare" => prepare(&case.input),
                "emit" => emit(&case.input, &case.name),
                "budget" => budget_notice(&case.input, &case.name),
                "event" => event(&case.input),
                other => panic!("{other}"),
            };
            Outcome::ok(out)
        });
    }
}
