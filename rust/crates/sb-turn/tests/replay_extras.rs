//! Replays `extras.ts`: the reflection and provider-health helpers, the decision markers, phase
//! telemetry, the supervisor fallback notice and the reviewer choices. Some of these live in
//! sb-values and sb-providers.
#![allow(clippy::unwrap_used)]

mod common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use common::*;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::*;
use sb_contracts::agents::orchestrator_runtime_utils::StepErrorCategory;
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::channels::channel_core_interface::{IChannelSender, SendMarkdownOptions};
use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_providers::agents::orchestrator_runtime_utils::{
    is_empty_provider_response, record_bare_provider_outcome,
};
use sb_providers::agents::providers::provider_behavioral_profiles::WorkloadType;
use sb_providers::agents::providers::provider_health::ProviderHealthRegistry;
use sb_providers::agents::providers::selection::model_chooser::*;
use sb_providers::agents::providers::selection::model_selector::*;
use sb_replay::{Case, Outcome, to_number};
use sb_rt::{AbortController, AbortReason};
use sb_turn::agents::orchestrator_phase_telemetry::*;
use sb_turn::agents::orchestrator_runtime_utils::*;
use sb_turn::agents::orchestrator_supervisor_fallback::*;
use sb_turn::agents::orchestrator_supervisor_routing::*;
use sb_turn::agents::providers::selection::chosen_provider::with_assignment;
use sb_turn::agents::providers::selection::clarification_review_assignment::*;
use sb_turn::agents::providers::selection::reviewer_choice::*;
use sb_values::agents::orchestrator_runtime_utils::holds_no_answer;
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;

type Provider = Rc<dyn IAIProvider>;

fn json(v: &Value) -> String {
    stringify(v).unwrap()
}

fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}

fn null_or(v: Option<Value>) -> Value {
    v.unwrap_or(Value::Null)
}

fn js_value(v: &JsString) -> Value {
    Value::String(v.clone())
}

fn str_or_null(v: Option<&str>) -> Value {
    null_or(v.map(s))
}

fn number_or_null(v: Option<f64>) -> Value {
    null_or(v.map(Value::Number))
}

fn yes(v: bool) -> Value {
    Value::Bool(v)
}

fn js_or_null(v: &Value, key: &str) -> Option<JsString> {
    js(v, key)
}

// ─── inputs ──────────────────────────────────────────────────────────────────

fn state_of(v: &Value) -> AgentState {
    AgentState {
        phase: AgentPhase::parse(&string(v, "phase")).unwrap(),
        plan: js_or_null(v, "plan"),
        step_results: list(v, "stepResults")
            .iter()
            .map(|r| StepResult {
                tool_name: string(r, "toolName"),
                success: flag(r, "success").unwrap(),
                summary: js(r, "summary").unwrap(),
                timestamp: 1.0,
                error_category: text(r, "errorCategory")
                    .map(|c| StepErrorCategory::parse(&c).unwrap()),
                input_signature: None,
                target_path: None,
                command: None,
            })
            .collect(),
        failed_approaches: texts(v, "failedApproaches"),
        reflection_count: num(v, "reflectionCount").unwrap(),
        last_reflection: js_or_null(v, "lastReflection"),
        consecutive_errors: 2.0,
        reflection_override_count: num(v, "reflectionOverrideCount").unwrap(),
        loop_detection_blocked: flag(v, "loopDetectionBlocked").unwrap(),
        ..create_initial_state("t".into())
    }
}

fn response_of(v: &Value) -> ProviderResponse {
    ProviderResponse {
        text: js(v, "text").unwrap(),
        tool_calls: list(v, "toolCalls").iter().map(tool_call).collect(),
        stop_reason: match string(v, "stopReason").as_str() {
            "end_turn" => StopReason::EndTurn,
            "tool_use" => StopReason::ToolUse,
            "max_tokens" => StopReason::MaxTokens,
            other => panic!("unknown stop reason {other}"),
        },
        usage: None,
        served_by: None,
        meta: flag(v, "empty").map(|empty| ResponseMeta {
            empty: Some(empty),
            ..Default::default()
        }),
        auxiliary_usage: None,
    }
}

// ─── provider health ─────────────────────────────────────────────────────────

struct Registry {
    has: Vec<String>,
    out: RefCell<Vec<String>>,
}

impl Registry {
    fn has(&self, name: &str) -> bool {
        self.has.iter().any(|h| h == name)
    }
    fn record(&self, line: String) -> Result<(), AppError> {
        self.out.borrow_mut().push(line);
        Ok(())
    }
}

impl HealthFailureRegistry for Registry {
    fn record_failure(&self, n: &str, e: &str) -> Result<(), AppError> {
        self.record(format!("recordFailure {n} | {e}"))
    }
    fn record_quota_exhausted(&self, n: &str, e: &str) -> Result<(), AppError> {
        self.record(format!("recordQuotaExhausted {n} | {e}"))
    }
    fn record_overloaded(&self, n: &str, e: &str) -> Result<(), AppError> {
        self.record(format!("recordOverloaded {n} | {e}"))
    }
    fn has_quota_exhausted_short(&self) -> bool {
        self.has("recordQuotaExhaustedShort")
    }
    fn record_quota_exhausted_short(&self, n: &str, e: &str) -> Result<(), AppError> {
        self.record(format!("recordQuotaExhaustedShort {n} | {e}"))
    }
    fn has_overloaded_short(&self) -> bool {
        self.has("recordOverloadedShort")
    }
    fn record_overloaded_short(&self, n: &str, e: &str) -> Result<(), AppError> {
        self.record(format!("recordOverloadedShort {n} | {e}"))
    }
    fn has_quota_hard_stop(&self) -> bool {
        self.has("recordQuotaHardStop")
    }
    fn record_quota_hard_stop(&self, n: &str, after: f64, e: &str) -> Result<(), AppError> {
        let after = sb_js::number::number_to_string(after);
        self.record(format!("recordQuotaHardStop {n} | {after} | {e}"))
    }
    fn has_credential_rejected(&self) -> bool {
        self.has("recordCredentialRejected")
    }
    fn record_credential_rejected(&self, n: &str, e: &str) -> Result<(), AppError> {
        self.record(format!("recordCredentialRejected {n} | {e}"))
    }
}

fn health_failure(v: &Value) -> Value {
    let registry = Registry {
        has: texts(v, "has")
            .iter()
            .map(JsString::to_string_lossy)
            .collect(),
        out: RefCell::default(),
    };
    record_provider_health_failure(
        &registry,
        &string(v, "name"),
        &js(v, "message").unwrap(),
        HealthFailureOptions {
            is_single_provider: flag(v, "single"),
            retry_after_ms: num(v, "retry"),
            error: None,
        },
    )
    .unwrap();
    strings(&registry.out.into_inner())
}

struct Counted(Option<usize>);

#[async_trait::async_trait(?Send)]
impl IAIProvider for Counted {
    fn name(&self) -> String {
        "kimi".to_owned()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        _system_prompt: &JsString,
        _messages: Vec<ConversationMessage>,
        _tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("no call was expected"))
    }
    fn provider_count(&self) -> Option<usize> {
        self.0
    }
}

fn bare_outcome(v: &Value) -> Value {
    let health = ProviderHealthRegistry::new(Default::default(), Default::default());
    let provider = Counted((flag(v, "chain") == Some(true)).then_some(2));
    let response = response_of(v.get("response").unwrap());
    let error = text(v, "error").map(AppError::new);
    for _ in 0..num(v, "times").unwrap() as usize {
        record_bare_provider_outcome(
            &health,
            &provider,
            match &error {
                Some(error) => Err(error),
                None => Ok(&response),
            },
            flag(v, "single") == Some(true),
        );
    }
    let Some(entry) = health.get_entry("kimi") else {
        return Value::Null;
    };
    let cooldown = match entry.cooldown_until() {
        0.0 => 0.0,
        until => until - entry.last_failure_at(),
    };
    array([
        s(entry.status().as_str()),
        Value::Number(entry.consecutive_failures()),
        null_or(entry.last_error().map(Value::String)),
        Value::Number(cooldown),
    ])
}

// ─── phase telemetry ─────────────────────────────────────────────────────────

struct Assigned {
    spec: Value,
    served: Option<ProviderServedBy>,
    provider: Option<Provider>,
}

impl Assigned {
    fn new(spec: &Value) -> Self {
        Assigned {
            spec: spec.clone(),
            served: spec.get("servedBy").map(|b| ProviderServedBy {
                provider: string(b, "provider"),
                model: text(b, "model"),
            }),
            provider: text(spec, "name").map(|n| named(&n)),
        }
    }

    fn with<T>(&self, use_it: impl FnOnce(TelemetryAssignment<'_>) -> T) -> T {
        let provider_name = string(&self.spec, "providerName");
        let model = text(&self.spec, "modelId");
        let reason = string(&self.spec, "reason");
        use_it(TelemetryAssignment {
            provider_name: &provider_name,
            model_id: model.as_deref(),
            role: ExecutionRole::parse(&string(&self.spec, "role")).unwrap(),
            reason: &reason,
            trace_source: text(&self.spec, "traceSource")
                .map(|t| ExecutionTraceSource::parse(&t).unwrap()),
            served_by: self.served.as_ref(),
            provider: self.provider.as_deref(),
        })
    }
}

fn source_of(v: &Value, key: &str) -> Option<ExecutionTraceSource> {
    text(v, key).map(|t| ExecutionTraceSource::parse(&t).unwrap())
}

const TASK: TaskClassification = TaskClassification {
    r#type: TaskType::Debugging,
    complexity: TaskComplexity::Moderate,
    criticality: TaskCriticality::Low,
};

fn task_value(t: &TaskClassification) -> Value {
    of(vec![
        ("type", Some(s(t.r#type.as_str()))),
        ("complexity", Some(s(t.complexity.as_str()))),
        ("criticality", Some(s(t.criticality.as_str()))),
    ])
}

fn telemetry_of(v: &Value) -> PhaseOutcomeTelemetry {
    PhaseOutcomeTelemetry {
        verifier_decision: text(v, "verifierDecision")
            .map(|d| VerifierDecision::parse(&d).unwrap()),
        phase_verdict: text(v, "phaseVerdict").map(|d| PhaseVerdict::parse(&d).unwrap()),
        phase_verdict_score: num(v, "phaseVerdictScore"),
        retry_count: num(v, "retryCount"),
        input_tokens: num(v, "inputTokens"),
        failure_fingerprint: text(v, "failureFingerprint"),
        ..Default::default()
    }
}

fn telemetry_value(t: Option<PhaseOutcomeTelemetry>) -> Value {
    let Some(t) = t else { return Value::Null };
    let text = |v: Option<String>| v.map(|v| s(v.as_str()));
    let number = |v: Option<f64>| v.map(Value::Number);
    of(vec![
        (
            "verifierDecision",
            t.verifier_decision.map(|d| s(d.as_str())),
        ),
        ("phaseVerdict", t.phase_verdict.map(|d| s(d.as_str()))),
        ("phaseVerdictScore", number(t.phase_verdict_score)),
        ("retryCount", number(t.retry_count)),
        ("rollbackDepth", number(t.rollback_depth)),
        ("failureFingerprint", text(t.failure_fingerprint)),
        ("projectWorldFingerprint", text(t.project_world_fingerprint)),
        ("inputTokens", number(t.input_tokens)),
        ("outputTokens", number(t.output_tokens)),
    ])
}

fn text_value(v: Option<&String>) -> Option<Value> {
    v.map(|v| s(v.as_str()))
}

fn trace_record(v: &Value) -> Value {
    let a = Assigned::new(v.get("assignment").unwrap());
    let reason = text(v, "reason");
    let (chat, run) = (text(v, "chatId"), text(v, "taskRunId"));
    let r = a.with(|assignment| {
        build_execution_trace_record(ExecutionTraceParams {
            identity_key: "id",
            assignment,
            phase: ExecutionPhase::parse(&string(v, "phase")).unwrap(),
            task: TASK,
            source: source_of(v, "source"),
            reason: reason.as_deref(),
            timestamp_ms: 5.0,
            chat_id: chat.as_deref(),
            task_run_id: run.as_deref(),
        })
    });
    of(vec![
        ("provider", Some(s(r.provider.as_str()))),
        ("model", text_value(r.model.as_ref())),
        ("modelUnconfirmed", r.model_unconfirmed.map(yes)),
        ("role", Some(s(r.role.as_str()))),
        ("phase", Some(s(r.phase.as_str()))),
        ("source", Some(s(r.source.as_str()))),
        ("reason", Some(s(r.reason.as_str()))),
        ("task", Some(task_value(&r.task))),
        ("timestamp", Some(Value::Number(r.timestamp))),
        ("identityKey", text_value(r.identity_key.as_ref())),
        ("chatId", text_value(r.chat_id.as_ref())),
        ("taskRunId", text_value(r.task_run_id.as_ref())),
    ])
}

fn outcome_record(v: &Value) -> Value {
    let a = Assigned::new(v.get("assignment").unwrap());
    let reason = js(v, "reason");
    let (chat, run) = (text(v, "chatId"), text(v, "taskRunId"));
    let r = a.with(|assignment| {
        build_phase_outcome_record(PhaseOutcomeParams {
            identity_key: "id",
            assignment,
            phase: ExecutionPhase::parse(&string(v, "phase")).unwrap(),
            status: PhaseOutcomeStatus::parse(&string(v, "status")).unwrap(),
            task: TASK,
            timestamp_ms: 5.0,
            source: source_of(v, "source"),
            reason: reason.as_ref(),
            telemetry: v.get("telemetry").map(telemetry_of),
            chat_id: chat.as_deref(),
            task_run_id: run.as_deref(),
            awaits_owner: flag(v, "awaitsOwner"),
        })
    });
    of(vec![
        ("provider", Some(s(r.provider.as_str()))),
        ("model", text_value(r.model.as_ref())),
        ("modelUnconfirmed", r.model_unconfirmed.map(yes)),
        ("role", Some(s(r.role.as_str()))),
        ("phase", Some(s(r.phase.as_str()))),
        ("source", Some(s(r.source.as_str()))),
        ("status", Some(s(r.status.as_str()))),
        ("awaitsOwner", r.awaits_owner.map(yes)),
        ("reason", Some(js_value(&r.reason))),
        ("task", Some(task_value(&r.task))),
        ("timestamp", Some(Value::Number(r.timestamp))),
        ("identityKey", text_value(r.identity_key.as_ref())),
        ("chatId", text_value(r.chat_id.as_ref())),
        ("taskRunId", text_value(r.task_run_id.as_ref())),
        ("telemetry", r.telemetry.map(|t| telemetry_value(Some(t)))),
    ])
}

fn outcome_telemetry(v: &Value) -> Value {
    let state = v.get("state").map(state_of);
    let usage = v.get("usage").map(|u| TokenUsage {
        input_tokens: num(u, "inputTokens").unwrap(),
        output_tokens: num(u, "outputTokens").unwrap(),
        total_tokens: 0.0,
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
        cache_read_field: None,
    });
    let failure = js(v, "failureReason");
    let fingerprint = text(v, "fingerprint");
    telemetry_value(build_phase_outcome_telemetry(PhaseTelemetryParams {
        state: state.as_ref(),
        usage: usage.as_ref(),
        verifier_decision: text(v, "verifierDecision")
            .map(|d| VerifierDecision::parse(&d).unwrap()),
        failure_reason: failure.as_ref(),
        project_world_fingerprint: fingerprint.as_deref(),
    }))
}

// ─── flows ───────────────────────────────────────────────────────────────────

struct Trace {
    lines: RefCell<Vec<String>>,
    logs: Logs,
}

impl Trace {
    fn new() -> Rc<Self> {
        Rc::new(Trace {
            lines: RefCell::default(),
            logs: Logs::new(),
        })
    }

    fn push(&self, line: impl Into<String>) {
        for log in self.logs.take() {
            self.lines.borrow_mut().push(format!("log {log}"));
        }
        self.lines.borrow_mut().push(line.into());
    }

    fn value(&self) -> Value {
        array(self.lines.borrow().iter().map(|l| s(l.as_str())))
    }
}

/// The error a send or a report throws, without its name or its message where the case says so.
fn failing(spec: &Value, name: &str, message: &str) -> AppError {
    let mut error = AppError::new(message);
    error.name = name.to_owned();
    match text(spec, "failure").as_deref() {
        Some("nameless") => error.name.clear(),
        Some("silent") => error.message.clear(),
        _ => {}
    }
    error
}

struct Chan {
    spec: Value,
    trace: Rc<Trace>,
}

impl Chan {
    fn send(&self, kind: &str, chat: &str, text: &JsString) -> Result<(), AppError> {
        self.trace
            .push(format!("{kind} {chat} {}", json(&js_value(text))));
        if string(&self.spec, "send") == "throws" {
            return Err(failing(&self.spec, "Error", "channel down"));
        }
        Ok(())
    }
}

#[async_trait::async_trait(?Send)]
impl IChannelSender for Chan {
    async fn send_text(&self, chat: &str, text: &JsString) -> Result<(), AppError> {
        self.send("sendText", chat, text)
    }
    async fn send_markdown(
        &self,
        chat: &str,
        markdown: &JsString,
        _options: Option<SendMarkdownOptions>,
    ) -> Result<(), AppError> {
        self.send("sendMarkdown", chat, markdown)
    }
    fn send_system_message<'a>(
        &'a self,
        chat: &'a str,
        text: &'a JsString,
    ) -> Option<sb_contracts::LocalFuture<'a, Result<(), AppError>>> {
        (flag(&self.spec, "system") == Some(true)).then(|| {
            Box::pin(async move { self.send("sendSystem", chat, text) })
                as sb_contracts::LocalFuture<'a, _>
        })
    }
}

async fn fallback(v: Value) -> Value {
    let trace = Trace::new();
    let controller = AbortController::new();
    if flag(&v, "aborted") == Some(true) {
        controller.abort(AbortReason::Aborted);
    }
    let report: Option<ReportUpdate> = match string(&v, "report").as_str() {
        "none" => None,
        how => {
            let trace = Rc::clone(&trace);
            let thrown = (how == "throws").then(|| failing(&v, "TypeError", "no store"));
            Some(Rc::new(move |markdown: JsString| {
                trace.push(format!("report {}", json(&js_value(&markdown))));
                let done = thrown.clone().map_or(Ok(()), Err);
                Box::pin(async move { done })
            }))
        }
    };
    announce_supervisor_fallback(
        Rc::new(Chan {
            spec: v.clone(),
            trace: Rc::clone(&trace),
        }),
        SupervisorFallbackTarget {
            chat_id: "chat-1".to_owned(),
            prompt: js(&v, "prompt").unwrap(),
            signal: Some(controller.signal().clone()),
            report_update: report,
        },
        AppError::new(string(&v, "error")),
    )
    .await
    .unwrap();
    trace.push("end");
    trace.value()
}

struct Manager {
    spec: Value,
    trace: Rc<Trace>,
}

impl PickedProviders for Manager {
    fn get_active_info(&self, _key: &str) -> Result<Option<ActiveInfo>, AppError> {
        self.trace.push("getActiveInfo");
        Ok(self.spec.get("info").map(|i| ActiveInfo {
            provider_name: text(i, "providerName"),
            model: text(i, "model"),
            selection_mode: None,
        }))
    }
    fn list_available(&self) -> Result<Vec<AvailableProvider>, AppError> {
        self.trace.push("listAvailable");
        Ok(list(&self.spec, "available")
            .iter()
            .map(|a| AvailableProvider {
                name: string(a, "name"),
                default_model: text(a, "defaultModel"),
            })
            .collect())
    }
    fn can_build_picked(&self) -> bool {
        flag(&self.spec, "canBuild") == Some(true)
    }
    fn build_picked_provider(
        &self,
        pick: &ModelPick,
        baseline: &SeatModel,
        order: Option<&[String]>,
    ) -> Result<Option<Provider>, AppError> {
        if !self.can_build_picked() {
            return Ok(None);
        }
        self.trace.push(format!(
            "build {} {} from {} {} {}",
            pick.seat,
            pick.model,
            baseline.seat,
            baseline.model,
            json(&strings(order.unwrap()))
        ));
        Ok(Some(named(&format!("built:{}:{}", pick.seat, pick.model))))
    }
}

impl RoutingProviders for Manager {
    fn get_provider(&self, _key: &str) -> Result<Provider, AppError> {
        self.trace.push("getProvider");
        Ok(named("current"))
    }
}

struct Classifier;

impl TaskClassifying for Classifier {
    fn classify(&self, _prompt: &str) -> TaskClassification {
        TASK
    }
}

struct Chooser {
    picks: Vec<Value>,
    asked: Cell<usize>,
    trace: Rc<Trace>,
}

impl ModelChooser for Chooser {
    fn choose(&self, r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        let p = &self.picks[self.asked.get() % self.picks.len()];
        self.asked.set(self.asked.get() + 1);
        let model = SeatModel {
            seat: string(p, "seat"),
            model: string(p, "model"),
        };
        let allowed = r.allows.as_ref().is_none_or(|allows| allows(&model));
        self.trace.push(format!(
            "choose {} {} {} {} {allowed}",
            r.kind.as_str(),
            match r.role {
                ChoiceRole::Worker => "worker",
                _ => "unmeasured",
            },
            r.baseline.seat,
            r.baseline.model
        ));
        Ok(allowed.then(|| ModelPick {
            seat: model.seat,
            model: model.model,
            why: string(p, "why"),
            ..ModelPick::default()
        }))
    }
    fn trial(&self, _r: &ChoiceRequest) -> Result<Option<ModelPick>, AppError> {
        Ok(None)
    }
    fn standing(
        &self,
        _kind: WorkloadType,
        _role: ChoiceRole,
        _model: &SeatModel,
    ) -> Result<Standing, AppError> {
        Ok(Standing {
            label: "good".to_owned(),
            n: 3.0,
            price: None,
        })
    }
    fn stands(&self, _pick: Option<&ModelPick>, _baseline: &SeatModel) -> Result<bool, AppError> {
        Ok(true)
    }
}

fn assignment(role: ExecutionRole, v: &Value) -> SupervisorAssignment {
    SupervisorAssignment {
        role,
        provider_name: string(v, "providerName"),
        model_id: text(v, "modelId"),
        provider: named(&format!("{}-provider", role.as_str())),
        reason: string(v, "reason"),
        trace_source: source_of(v, "traceSource"),
        assignment_version: num(v, "assignmentVersion"),
        catalog_version: text(v, "catalogVersion"),
        served_by: None,
        substitution: None,
    }
}

fn assignment_value(a: &SupervisorAssignment) -> Value {
    array([
        s(a.role.as_str()),
        s(a.provider_name.as_str()),
        str_or_null(a.model_id.as_deref()),
        s(a.provider.name().as_str()),
        s(a.reason.as_str()),
        str_or_null(a.trace_source.as_ref().map(|t| t.as_str())),
        number_or_null(a.assignment_version),
        str_or_null(a.catalog_version.as_deref()),
        null_or(
            a.substitution
                .as_ref()
                .map(|sub| array([s(sub.pick.seat.as_str()), s(sub.pick.model.as_str())])),
        ),
    ])
}

fn review(v: &Value) -> Value {
    let trace = Trace::new();
    let ctx = SupervisorRoutingContext {
        provider_manager: Rc::new(Manager {
            spec: v.clone(),
            trace: Rc::clone(&trace),
        }),
        provider_router: None,
        model_intelligence: None,
        metrics: None,
        rate_limiter: None,
        task_classifier: Rc::new(Classifier),
        health: ProviderHealthRegistry::new(Default::default(), Default::default()),
    };
    let (worker, reviewer) = (v.get("worker").unwrap(), v.get("reviewer").unwrap());
    let strategy = SupervisorExecutionStrategy {
        task: TASK,
        planner: assignment(ExecutionRole::Planner, worker),
        executor: assignment(ExecutionRole::Executor, worker),
        reviewer: assignment(ExecutionRole::Reviewer, reviewer),
        synthesizer: assignment(ExecutionRole::Synthesizer, reviewer),
        uses_multiple_providers: true,
        provider_pinned: false,
    };
    let remove = v.get("picks").map(|_| {
        let decided = Rc::clone(&trace);
        install_model_selector(Rc::new(ModelSelector::new(
            Rc::new(Chooser {
                picks: list(v, "picks").to_vec(),
                asked: Cell::new(0),
                trace: Rc::clone(&trace),
            }),
            Box::new(move |d: RoutingDecision| {
                let line = array([
                    s(d.provider.as_str()),
                    str_or_null(d.model.as_deref()),
                    s(d.reason.as_str()),
                ]);
                decided.push(format!("decision {}", json(&line)));
                Ok(())
            }),
            Rc::new(|| 1_800_000_000_000.0),
        )))
    });
    let result: Result<Value, AppError> = match string(v, "fn").as_str() {
        "substituted" => substituted_reviewer(
            &ctx,
            assignment(ExecutionRole::Reviewer, reviewer),
            &assignment(ExecutionRole::Executor, worker),
            "id-1",
            match string(v, "apart").as_str() {
                "other-seat" => Apart::OtherSeat,
                _ => Apart::OtherModel,
            },
        )
        .map(|a| assignment_value(&a)),
        "clarification" => clarification_review_assignment(
            &ctx,
            "id-1",
            (flag(v, "strategy") == Some(true)).then_some(&strategy),
        )
        .map(|a| assignment_value(&a)),
        _ => {
            let stamp = v.get("stamp").map(|stamp| {
                let (pick, base) = (stamp.get("pick").unwrap(), stamp.get("baseline").unwrap());
                Substitution {
                    pick: ModelPick {
                        seat: string(pick, "seat"),
                        model: string(pick, "model"),
                        ..ModelPick::default()
                    },
                    baseline: SeatModel {
                        seat: string(base, "seat"),
                        model: string(base, "model"),
                    },
                    assigned: false,
                }
            });
            let stamped = with_assignment(strategy, stamp.as_ref());
            Ok(array([
                assignment_value(&stamped.planner),
                assignment_value(&stamped.executor),
                assignment_value(&stamped.reviewer),
                assignment_value(&stamped.synthesizer),
                yes(stamped.uses_multiple_providers),
            ]))
        }
    };
    let result = result.unwrap_or_else(|e| array([s("threw"), s(e.message.as_str())]));
    if let Some(remove) = remove {
        remove();
    }
    trace.push("end");
    of(vec![
        ("trace", Some(trace.value())),
        ("result", Some(result)),
    ])
}

fn sorted(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
        Value::Object(o) => {
            let mut fields: Vec<_> = o.iter().map(|(k, v)| (k.clone(), sorted(v))).collect();
            fields.sort_by(|a, b| a.0.units().cmp(b.0.units()));
            Value::Object(fields.into_iter().collect())
        }
        other => other.clone(),
    }
}

fn run(case: &Case) -> Value {
    let v = decode(&case.input);
    let state = || state_of(v.get("state").unwrap());
    let phase_of = || AgentPhase::parse(&string(&v, "phase")).unwrap();
    match case.op.as_str() {
        "markers" => js_value(&strip_internal_decision_markers(js(&v, "text").as_ref())),
        "validate" => {
            let out = validate_reflection_decision(
                ReflectionDecision::parse(&string(&v, "decision")).unwrap(),
                &state(),
            )
            .unwrap();
            of(vec![
                ("decision", Some(s(out.decision.as_str()))),
                (
                    "overrideReason",
                    Some(str_or_null(out.override_reason.as_deref())),
                ),
            ])
        }
        "approach" => js_value(&extract_approach_summary(&state())),
        "terminal" => {
            yes(should_surface_terminal_failure_from_reflection(&response_of(&v)).unwrap())
        }
        "answer" => {
            let r = response_of(&v);
            array([
                yes(is_empty_provider_response(&r)),
                yes(holds_no_answer(Some(&r.text), r.tool_calls.len())),
            ])
        }
        "insights" => {
            let side = |key: &str| v.get(key).map(|_| texts(&v, key));
            let (base, extra) = (side("base"), side("extra"));
            array(
                merge_learned_insights(base.as_deref(), extra.as_deref())
                    .iter()
                    .map(js_value),
            )
        }
        "fingerprint" => s(normalize_failure_fingerprint(js(&v, "text").as_ref()).as_str()),
        "quotaStop" => yes(
            is_quota_stop(list(&v, "entries").iter().map(|e| QuotaHealthView {
                status: string(e, "status"),
                last_error: js(e, "lastError"),
            }))
            .unwrap(),
        ),
        "failureRes" => {
            let text = js(&v, "text").unwrap();
            array([
                yes(build_failure(&text).unwrap()),
                yes(
                    sb_values::agents::orchestrator_runtime_utils::test_failure_re()
                        .test_js(&text)
                        .unwrap(),
                ),
                yes(
                    sb_values::agents::orchestrator_runtime_utils::quota_limit_re()
                        .test_js(&text)
                        .unwrap(),
                ),
            ])
        }
        "singleChain" => yes(is_single_provider_chain(&Counted(
            v.get("count").map(|n| to_number(n) as usize),
        ))),
        "healthFailure" => health_failure(&v),
        "bareOutcome" => bare_outcome(&v),
        "served" => {
            let a = Assigned::new(v.get("assignment").unwrap());
            let model = text(&a.spec, "modelId");
            let (provider, model) = resolve_served_identity(
                &string(&a.spec, "providerName"),
                model.as_deref(),
                a.served.as_ref(),
            );
            of(vec![
                ("provider", Some(s(provider.as_str()))),
                ("model", text_value(model.as_ref())),
            ])
        }
        "phaseNames" => array([
            s(to_execution_phase(phase_of()).as_str()),
            s(
                resolve_execution_trace_source(source_of(&v, "source"), source_of(&v, "fallback"))
                    .as_str(),
            ),
        ]),
        "verifierReplan" => {
            match transition_to_verifier_replan(&state(), js(&v, "text").as_ref()) {
                Ok(out) => array([
                    s(out.phase.as_str()),
                    array(out.failed_approaches.iter().map(js_value)),
                    null_or(out.last_reflection.as_ref().map(js_value)),
                    Value::Number(out.reflection_count),
                    Value::Number(out.consecutive_errors),
                ]),
                Err(e) => array([s("threw"), s(e.to_string().as_str())]),
            }
        }
        "traceRecord" => trace_record(&v),
        "outcomeRecord" => outcome_record(&v),
        "outcomeTelemetry" => outcome_telemetry(&v),
        "verdictTelemetry" => telemetry_value(build_phase_outcome_verdict_telemetry(
            PhaseOutcomeStatus::parse(&string(&v, "status")).unwrap(),
            v.get("telemetry").map(telemetry_of),
        )),
        "fallback" => sb_rt::run(fallback(v.clone())).unwrap(),
        "review" => review(&v),
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn the_recorded_extras_replay_equal() {
    let logs = sb_replay::TempDir::new().unwrap();
    sb_log::create_logger("debug", &format!("{}/extras.log", logs.path())).unwrap();
    replay_named("extras", |case| {
        let got = run(case);
        Outcome::Ok(match case.op.as_str() {
            "fallback" | "review" => got,
            _ => sorted(&got),
        })
    });
}
