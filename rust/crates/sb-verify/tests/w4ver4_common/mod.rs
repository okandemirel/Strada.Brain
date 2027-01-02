//! What the W4-VER4 tests share: readers of a case's inputs, writers of the original's object
//! shapes, a kernel with virtual time, and fakes of the collaborators that write down each call.

#![allow(dead_code, clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use async_trait::async_trait;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::{
    PhaseOutcomeStatus, TaskComplexity, TaskCriticality,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, ProviderCapabilities, ProviderResponse, ProviderServedBy, StopReason,
    TokenUsage, ToolCall, ToolDefinition, ToolResult, UserContent,
};
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::learning::hooks::error_learning_hooks as hooks;
use sb_contracts::learning::types::{
    TrajectoryPhaseReplay, TrajectoryReplayContext, TrajectoryStep, TrajectoryStepResult,
};
use sb_contracts::traits::{
    ErrorLessons, ErrorLessonsOnBeforeErrorAnalysisResult, LearningSink,
    LearningSinkObserveCorrectionParams, LearningSinkRecordTrajectoryParams,
};
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::to_number;
use sb_verify::agents::autonomy::control_loop_tracker::*;
use sb_verify::agents::autonomy::error_recovery::*;
use sb_verify::agents::autonomy::execution_journal::ExecutionJournalSnapshot;
use sb_verify::agents::autonomy::loop_recovery_review::*;
use sb_verify::agents::autonomy::progress_assessment::*;
use sb_verify::agents::autonomy::self_verification::VerificationState;
use sb_verify::agents::autonomy::task_planner::TaskState;
use sb_verify::agents::autonomy::verifier_pipeline::*;

static NULL: Value = Value::Null;

pub fn s(v: impl AsRef<str>) -> Value {
    Value::from(v.as_ref())
}
pub fn js(v: &JsString) -> Value {
    Value::String(v.clone())
}
pub fn n(v: usize) -> Value {
    Value::from(v as f64)
}
pub fn b(v: bool) -> Value {
    Value::from(v)
}
pub fn texts_value(items: &[JsString]) -> Value {
    Value::Array(items.iter().map(js).collect())
}
/// An object of the members that are there.
pub fn members<const N: usize>(members: [(&str, Option<Value>); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (JsString::from(k), v)))
            .collect::<Object>(),
    )
}
/// `[tag, value]`.
pub fn entry(tag: &str, value: Value) -> Value {
    Value::Array(vec![s(tag), value])
}

pub fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&NULL)
}
pub fn items<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    field(v, key).as_array().unwrap_or_default()
}
pub fn text(v: &Value, key: &str) -> JsString {
    field(v, key).as_str().cloned().unwrap_or_default()
}
pub fn opt_text(v: &Value, key: &str) -> Option<JsString> {
    field(v, key).as_str().cloned()
}
pub fn string(v: &Value, key: &str) -> String {
    text(v, key).to_string_lossy()
}
pub fn texts(v: &Value, key: &str) -> Vec<JsString> {
    items(v, key)
        .iter()
        .filter_map(|i| i.as_str().cloned())
        .collect()
}
pub fn flag(v: &Value, key: &str) -> bool {
    field(v, key).as_bool().unwrap_or(false)
}
pub fn num(v: &Value, key: &str) -> f64 {
    to_number(field(v, key))
}

/// Run `work` on a kernel whose time moves by timers only.
pub fn in_kernel<T: Clone + 'static>(work: impl Future<Output = T> + 'static) -> T {
    sb_rt::run(async move {
        sb_rt::use_virtual_time();
        work.await
    })
    .unwrap()
}

/// Moves the virtual clock as the recorder's ticks do; a timer of 0 ms would move it by one.
pub async fn sleep(ms: f64) {
    if ms > 0.0 {
        sb_rt::sleep(ms).await;
    }
}

/// The calls of the fakes, in order.
#[derive(Clone, Default)]
pub struct Log(Rc<RefCell<Vec<Value>>>);

impl Log {
    pub fn push(&self, value: Value) {
        self.0.borrow_mut().push(value);
    }
    pub fn value(&self) -> Value {
        Value::Array(self.0.borrow().clone())
    }
    pub fn entries(&self) -> Vec<Value> {
        self.0.borrow().clone()
    }
}

pub const PHASES: [AgentPhase; 6] = [
    AgentPhase::Planning,
    AgentPhase::Executing,
    AgentPhase::Reflecting,
    AgentPhase::Replanning,
    AgentPhase::Complete,
    AgentPhase::Failed,
];

pub fn phase(v: &Value, key: &str) -> AgentPhase {
    let name = string(v, key);
    PHASES.into_iter().find(|p| p.as_str() == name).unwrap()
}

pub fn outcome_status(v: &Value, key: &str) -> PhaseOutcomeStatus {
    match string(v, key).as_str() {
        "approved" => PhaseOutcomeStatus::Approved,
        "continued" => PhaseOutcomeStatus::Continued,
        "replanned" => PhaseOutcomeStatus::Replanned,
        "blocked" => PhaseOutcomeStatus::Blocked,
        _ => PhaseOutcomeStatus::Failed,
    }
}

pub fn agent_state(v: &Value) -> AgentState {
    let mut state = create_initial_state(JsString::new());
    state.phase = v
        .get("phase")
        .map_or(AgentPhase::Executing, |_| phase(v, "phase"));
    state.plan = opt_text(v, "plan");
    state.last_reflection = opt_text(v, "lastReflection");
    state.reflection_count = v.get("reflectionCount").map_or(0.0, to_number);
    state.consecutive_errors = v.get("consecutiveErrors").map_or(0.0, to_number);
    state.failed_approaches = texts(v, "failedApproaches");
    state.step_results = items(v, "stepResults")
        .iter()
        .map(|step| step_result(&string(step, "toolName"), flag(step, "success")))
        .collect();
    state
}

pub fn step_result(tool: &str, success: bool) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success,
        summary: JsString::new(),
        timestamp: 0.0,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

pub fn tool_call(v: &Value) -> ToolCall {
    ToolCall {
        id: string(v, "id").into(),
        name: string(v, "name").into(),
        input: Object::new().into(),
        provider_metadata: None,
    }
}

pub fn result_of(content: &str, is_error: bool) -> ToolResult {
    ToolResult {
        tool_call_id: "t".into(),
        content: content.into(),
        is_error: Some(is_error),
        metadata: None,
    }
}

pub fn tool_result(v: &Value) -> ToolResult {
    ToolResult {
        tool_call_id: string(v, "toolCallId").into(),
        content: text(v, "content"),
        is_error: field(v, "isError").as_bool(),
        metadata: None,
    }
}

/// A verifier result of the given verdict; the journal reads nothing else of it.
pub fn verifier_result(v: &Value) -> VerifierPipelineResult {
    let prompt = JsString::from("add it");
    let state = create_initial_state(prompt.clone());
    let plan = plan_verifier_pipeline(&VerifierPipelineParams {
        prompt: &prompt,
        draft: &prompt,
        state: &state,
        task: &ReviewTask {
            r#type: "implementation".into(),
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Low,
        },
        verification_state: &VerificationState {
            pending_files: Vec::new(),
            touched_files: Vec::new(),
            has_compilable_changes: false,
            last_build_ok: None,
            last_verification_at: None,
            unity_console_errors: Vec::new(),
            unity_error_resolution_attempts: 0,
            build_gate_exhausted: false,
        },
        build_verification_gate: None,
        conformance_gate: None,
        log_entries: &[],
        chat_id: "journal",
        task_started_at_ms: 1.0,
        build_tools_available: None,
        available_tool_names: None,
        project_path: None,
        tools_root: None,
    })
    .unwrap();
    VerifierPipelineResult {
        decision: match string(v, "decision").as_str() {
            "approve" => VerifierPipelineDecision::Approve,
            "continue" => VerifierPipelineDecision::Continue,
            _ => VerifierPipelineDecision::Replan,
        },
        gate: opt_text(v, "gate"),
        summary: string(v, "summary"),
        checks: Vec::new(),
        evidence: plan.evidence,
        review_decision: None,
        stage_results: None,
    }
}

pub fn decision_kind(name: &str) -> LoopRecoveryDecisionKind {
    use LoopRecoveryDecisionKind as K;
    [
        K::ContinueLocal,
        K::ReplanLocal,
        K::DelegateAnalysis,
        K::DelegateCodeReview,
        K::Blocked,
    ]
    .into_iter()
    .find(|k| k.as_str() == name)
    .unwrap()
}

pub fn snapshot_in(v: &Value) -> ExecutionJournalSnapshot {
    ExecutionJournalSnapshot {
        branch_summary: opt_text(v, "branchSummary"),
        verifier_summary: opt_text(v, "verifierSummary"),
        learned_insights: texts(v, "learnedInsights"),
    }
}

pub fn snapshot_value(v: &ExecutionJournalSnapshot) -> Value {
    members([
        ("branchSummary", v.branch_summary.as_ref().map(js)),
        ("verifierSummary", v.verifier_summary.as_ref().map(js)),
        ("learnedInsights", Some(texts_value(&v.learned_insights))),
    ])
}

pub fn brief_value(v: &LoopRecoveryBrief) -> Value {
    members([
        ("fingerprint", Some(js(&v.fingerprint))),
        ("latestReason", v.latest_reason.as_ref().map(js)),
        ("verifierSummary", v.verifier_summary.as_ref().map(js)),
        ("requiredActions", Some(texts_value(&v.required_actions))),
        (
            "recentToolSummaries",
            Some(texts_value(&v.recent_tool_summaries)),
        ),
        ("touchedFiles", Some(texts_value(&v.touched_files))),
        (
            "recentUserFacingProgress",
            Some(texts_value(&v.recent_user_facing_progress)),
        ),
        ("recoveryEpisode", Some(Value::Number(v.recovery_episode))),
        (
            "availableDelegations",
            Some(texts_value(&v.available_delegations)),
        ),
    ])
}

pub fn gate_kind(name: &str) -> ControlLoopGateKind {
    use ControlLoopGateKind as K;
    [
        K::ClarificationInternalContinue,
        K::VisibilityInternalContinue,
        K::ReflectionContinue,
        K::VerifierContinue,
        K::VerifierReplan,
    ]
    .into_iter()
    .find(|k| k.as_str() == name)
    .unwrap()
}

pub fn gate_event(v: &Value) -> ControlLoopGateEvent {
    ControlLoopGateEvent {
        kind: gate_kind(&string(v, "kind")),
        reason: opt_text(v, "reason"),
        gate: opt_text(v, "gate"),
        iteration: num(v, "iteration"),
    }
}

pub fn trigger_value(t: &ControlLoopTrigger) -> Value {
    members([
        ("fingerprint", Some(s(&t.fingerprint))),
        ("sameFingerprintCount", Some(n(t.same_fingerprint_count))),
        ("recentGateCount", Some(n(t.recent_gate_count))),
        ("recoveryEpisode", Some(n(t.recovery_episode as usize))),
        ("reason", Some(s(&t.reason))),
        ("latestReason", t.latest_reason.as_ref().map(js)),
    ])
}

pub fn assessment_in(v: &Value) -> ProgressAssessment {
    ProgressAssessment {
        verdict: match string(v, "verdict").as_str() {
            "stuck" => Verdict::Stuck,
            _ => Verdict::Progressing,
        },
        confidence: match string(v, "confidence").as_str() {
            "high" => Confidence::High,
            "medium" => Confidence::Medium,
            _ => Confidence::Low,
        },
        directive: opt_text(v, "directive"),
    }
}

pub fn assessment(v: Option<&ProgressAssessment>) -> Value {
    v.map_or(Value::Null, |a| {
        members([
            ("verdict", Some(s(a.verdict.as_str()))),
            ("confidence", Some(s(a.confidence.as_str()))),
            ("directive", a.directive.as_ref().map(js)),
        ])
    })
}

pub fn snapshot_of(v: &BehavioralSnapshot) -> Value {
    members([
        ("prompt", Some(js(&v.prompt))),
        ("promptTargets", Some(texts_value(&v.prompt_targets))),
        ("currentPhase", Some(s(&v.current_phase))),
        ("totalStepCount", Some(n(v.total_step_count))),
        ("mutationStepCount", Some(n(v.mutation_step_count))),
        ("inspectionStepCount", Some(n(v.inspection_step_count))),
        ("verificationStepCount", Some(n(v.verification_step_count))),
        (
            "consecutiveTextOnlyGates",
            Some(Value::Number(v.consecutive_text_only_gates)),
        ),
        ("reflectionCount", Some(Value::Number(v.reflection_count))),
        ("failedApproachCount", Some(n(v.failed_approach_count))),
        (
            "consecutiveErrors",
            Some(Value::Number(v.consecutive_errors)),
        ),
        (
            "touchedFileCount",
            Some(Value::Number(v.touched_file_count)),
        ),
        ("hasActivePlan", Some(b(v.has_active_plan))),
        (
            "lastToolName",
            Some(v.last_tool_name.as_ref().map_or(Value::Null, s)),
        ),
        ("errorVelocity", Some(s(v.error_velocity.as_str()))),
        (
            "timeSinceLastMutationMs",
            Some(Value::Number(v.time_since_last_mutation_ms)),
        ),
        ("draftExcerpt", Some(js(&v.draft_excerpt))),
    ])
}

fn usage_value(u: &TokenUsage) -> Value {
    members([
        ("inputTokens", Some(Value::Number(u.input_tokens))),
        ("outputTokens", Some(Value::Number(u.output_tokens))),
        ("totalTokens", Some(Value::Number(u.total_tokens))),
    ])
}

/// A reviewer's provider: it writes down the call, waits a tick and answers as the case says.
pub struct FakeProvider {
    log: Log,
    text: JsString,
    usage: Option<TokenUsage>,
    served_by: Option<ProviderServedBy>,
    throws: bool,
}

impl FakeProvider {
    pub fn new(input: &Value, log: Log) -> Self {
        Self {
            log,
            text: text(input, "text"),
            usage: input.get("usage").map(|u| TokenUsage {
                input_tokens: num(u, "inputTokens"),
                output_tokens: num(u, "outputTokens"),
                total_tokens: num(u, "totalTokens"),
                ..TokenUsage::default()
            }),
            served_by: input.get("servedBy").map(|v| ProviderServedBy {
                provider: string(v, "provider"),
                model: v.get("model").map(|_| string(v, "model")),
            }),
            throws: flag(input, "chatThrows"),
        }
    }
}

#[async_trait(?Send)]
impl IAIProvider for FakeProvider {
    fn name(&self) -> String {
        "fake".into()
    }
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }
    async fn chat(
        &self,
        system_prompt: &JsString,
        messages: Vec<ConversationMessage>,
        tools: Vec<ToolDefinition>,
        _options: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        let messages = messages
            .iter()
            .map(|m| {
                let content = match m {
                    ConversationMessage::User(u) => match &u.content {
                        UserContent::Text(t) => js(t),
                        UserContent::Blocks(_) => Value::Null,
                    },
                    ConversationMessage::Assistant(a) => js(&a.content),
                };
                members([("role", Some(s(m.role()))), ("content", Some(content))])
            })
            .collect();
        self.log.push(Value::Array(vec![
            s("chat"),
            n(system_prompt.len()),
            Value::Array(messages),
            n(tools.len()),
        ]));
        sb_rt::yield_now().await;
        self.log.push(s("chat settles"));
        if self.throws {
            return Err(AppError::new("down"));
        }
        Ok(ProviderResponse {
            text: self.text.clone(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: self.usage.clone(),
            served_by: self.served_by.clone(),
            meta: None,
            auxiliary_usage: None,
        })
    }
}

pub fn recording_usage(log: Log, throws: bool) -> RecordAuxiliaryUsage {
    Box::new(move |provider, usage, model| {
        log.push(Value::Array(vec![
            s("usage"),
            s(provider),
            usage.map_or(Value::Null, usage_value),
            model.map_or(Value::Null, s),
        ]));
        if throws {
            return Err(AppError::new("no"));
        }
        Ok(())
    })
}

fn opt_string(v: Option<&String>) -> Option<Value> {
    v.map(s)
}

pub fn masked(id: Option<&str>) -> Value {
    let uuid = |id: &str| {
        let shape = "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx";
        id.strip_prefix("taskrun_").is_some_and(|u| {
            sb_js::len16(u) == sb_js::len16(shape)
                && u.chars().zip(shape.chars()).all(|(c, k)| match k {
                    'x' => c.is_ascii_digit() || ('a'..='f').contains(&c),
                    'y' => "89ab".contains(c),
                    other => c == other,
                })
        })
    };
    match id {
        Some(id) if uuid(id) => s("$ID"),
        Some(id) => s(id),
        None => Value::Null,
    }
}

pub fn step_value(step: &TrajectoryStep, start: f64) -> Value {
    let result = match &step.result {
        TrajectoryStepResult::Error { error } => members([
            ("kind", Some(s("error"))),
            (
                "error",
                Some(members([
                    ("category", Some(s(error.category.as_str()))),
                    ("message", Some(js(&error.message))),
                ])),
            ),
        ]),
        TrajectoryStepResult::Success { output, .. } => {
            members([("kind", Some(s("success"))), ("output", Some(js(output)))])
        }
        other => s(format!("{other:?}")),
    };
    members([
        ("stepNumber", Some(Value::Number(step.step_number))),
        ("toolName", Some(s(&step.tool_name))),
        ("input", Some(Value::Object(step.input.clone()))),
        ("result", Some(result)),
        ("timestamp", Some(Value::Number(step.timestamp - start))),
        ("durationMs", Some(Value::Number(step.duration_ms))),
    ])
}

fn replay_phase_value(p: &TrajectoryPhaseReplay) -> Value {
    members([
        ("phase", Some(s(&p.phase))),
        ("role", Some(s(&p.role))),
        ("provider", Some(s(&p.provider))),
        ("model", opt_string(p.model.as_ref())),
        ("source", Some(s(&p.source))),
        ("status", opt_string(p.status.as_ref())),
        ("verifierDecision", opt_string(p.verifier_decision.as_ref())),
        ("phaseVerdict", opt_string(p.phase_verdict.as_ref())),
        (
            "phaseVerdictScore",
            p.phase_verdict_score.map(Value::Number),
        ),
        ("retryCount", p.retry_count.map(Value::Number)),
        ("rollbackDepth", p.rollback_depth.map(Value::Number)),
        ("timestamp", Some(Value::Number(p.timestamp))),
    ])
}

pub fn replay_context_in(v: &Value) -> Option<TrajectoryReplayContext> {
    v.as_object()?;
    let owned = |v: &Value, key: &str| v.get(key).map(|_| string(v, key));
    Some(TrajectoryReplayContext {
        project_world_fingerprint: owned(v, "projectWorldFingerprint"),
        project_world_summary: opt_text(v, "projectWorldSummary"),
        branch_summary: opt_text(v, "branchSummary"),
        verifier_summary: opt_text(v, "verifierSummary"),
        learned_insights: v
            .get("learnedInsights")
            .map(|_| texts(v, "learnedInsights")),
        phase_telemetry: v.get("phaseTelemetry").map(|_| {
            items(v, "phaseTelemetry")
                .iter()
                .map(|p| TrajectoryPhaseReplay {
                    phase: string(p, "phase"),
                    role: string(p, "role"),
                    provider: string(p, "provider"),
                    model: owned(p, "model"),
                    source: string(p, "source"),
                    status: owned(p, "status"),
                    verifier_decision: owned(p, "verifierDecision"),
                    phase_verdict: owned(p, "phaseVerdict"),
                    phase_verdict_score: p.get("phaseVerdictScore").map(to_number),
                    retry_count: p.get("retryCount").map(to_number),
                    rollback_depth: p.get("rollbackDepth").map(to_number),
                    timestamp: num(p, "timestamp"),
                    read_from: Object::new(),
                })
                .collect()
        }),
        read_from: Object::new(),
    })
}

fn replay_context_value(c: &TrajectoryReplayContext) -> Value {
    members([
        (
            "projectWorldFingerprint",
            opt_string(c.project_world_fingerprint.as_ref()),
        ),
        (
            "projectWorldSummary",
            c.project_world_summary.as_ref().map(js),
        ),
        ("branchSummary", c.branch_summary.as_ref().map(js)),
        ("verifierSummary", c.verifier_summary.as_ref().map(js)),
        (
            "learnedInsights",
            c.learned_insights.as_deref().map(texts_value),
        ),
        (
            "phaseTelemetry",
            c.phase_telemetry
                .as_ref()
                .map(|p| Value::Array(p.iter().map(replay_phase_value).collect())),
        ),
    ])
}

/// The pipeline's `recordTrajectory`.
pub struct FakeSink {
    start: f64,
    pub throws: Cell<bool>,
    pub sunk: RefCell<Vec<Value>>,
}

impl FakeSink {
    pub fn new(start: f64) -> Self {
        Self {
            start,
            throws: Cell::new(false),
            sunk: RefCell::default(),
        }
    }
}

#[async_trait(?Send)]
impl LearningSink for FakeSink {
    async fn observe_correction(
        &self,
        _params: LearningSinkObserveCorrectionParams,
    ) -> Result<(), AppError> {
        Err(AppError::new("no correction path in this unit"))
    }
    fn record_trajectory(&self, p: LearningSinkRecordTrajectoryParams) -> Result<(), AppError> {
        let o = &p.outcome;
        let outcome = members([
            ("success", Some(b(o.success))),
            ("finalOutput", o.final_output.as_ref().map(js)),
            ("totalSteps", Some(Value::Number(o.total_steps))),
            ("hadErrors", Some(b(o.had_errors))),
            ("errorCount", Some(Value::Number(o.error_count))),
            ("durationMs", Some(Value::Number(o.duration_ms))),
            ("completionRate", Some(Value::Number(o.completion_rate))),
            (
                "replayContext",
                o.replay_context.as_ref().map(replay_context_value),
            ),
        ]);
        let steps = p.steps.iter().map(|s| step_value(s, self.start)).collect();
        self.sunk.borrow_mut().push(members([
            ("sessionId", Some(s(&p.session_id))),
            ("chatId", opt_string(p.chat_id.as_ref())),
            ("taskRunId", Some(masked(p.task_run_id.as_deref()))),
            ("userId", opt_string(p.user_id.as_ref())),
            ("projectId", opt_string(p.project_id.as_ref())),
            ("taskDescription", Some(s(&p.task_description))),
            (
                "appliedInstinctIds",
                p.applied_instinct_ids
                    .as_ref()
                    .map(|ids| Value::Array(ids.iter().map(s).collect())),
            ),
            ("steps", Some(Value::Array(steps))),
            ("outcome", Some(outcome)),
        ]));
        if self.throws.get() {
            return Err(AppError::new("sink down"));
        }
        Ok(())
    }
}

pub fn state_value(t: &TaskState) -> Value {
    members([
        (
            "mutationsSinceVerify",
            Some(n(t.mutations_since_verify as usize)),
        ),
        ("consecutiveErrors", Some(n(t.consecutive_errors as usize))),
        ("buildVerified", Some(b(t.build_verified))),
        ("iterationsUsed", Some(n(t.iterations_used as usize))),
        (
            "budgetWindowIterationsUsed",
            Some(n(t.budget_window_iterations_used as usize)),
        ),
        ("errorHistory", Some(texts_value(&t.error_history))),
        ("sessionId", Some(s(&t.session_id))),
        ("taskDescription", Some(js(&t.task_description))),
    ])
}

pub fn analysis_value(a: &ErrorAnalysis) -> Value {
    let signature = a.signature.as_ref().map(|sig| {
        members([
            ("category", Some(s(sig.category.as_str()))),
            ("code", opt_string(sig.code.as_ref())),
            ("file", opt_string(sig.file.as_ref())),
            ("line", sig.line.map(Value::Number)),
        ])
    });
    // The generic and runtime analyses name the signature before the injection.
    let structured = a
        .recovery_injection
        .to_string_lossy()
        .starts_with("\n[ERROR RECOVERY ANALYSIS]");
    let injection = Some(js(&a.recovery_injection));
    let (third, fourth) = if structured {
        (("recoveryInjection", injection), ("signature", signature))
    } else {
        (("signature", signature), ("recoveryInjection", injection))
    };
    members([
        ("hasErrors", Some(b(a.has_errors))),
        ("errorCount", Some(Value::Number(a.error_count))),
        ("summary", Some(js(&a.summary))),
        third,
        fourth,
        ("learnedSolutions", a.learned_solutions.as_ref().map(js)),
    ])
}

/// The analysis as the hooks receive it: the contract has no signature.
fn contract_analysis(a: &hooks::ErrorAnalysis) -> Value {
    members([
        ("hasErrors", Some(b(a.has_errors))),
        ("errorCount", Some(Value::Number(a.error_count))),
        ("summary", Some(js(&a.summary))),
        ("recoveryInjection", Some(js(&a.recovery_injection))),
        ("learnedSolutions", a.learned_solutions.as_ref().map(js)),
    ])
}

fn context_value(c: &hooks::ErrorContext, start: f64) -> Value {
    members([
        ("toolName", Some(s(&c.tool_name))),
        ("errorOutput", Some(js(&c.error_output))),
        ("analysis", Some(contract_analysis(&c.analysis))),
        ("sessionId", Some(s(&c.session_id))),
        ("taskRunId", opt_string(c.task_run_id.as_ref())),
        ("userId", opt_string(c.user_id.as_ref())),
        ("timestamp", Some(Value::Number(c.timestamp - start))),
        ("filePath", opt_string(c.file_path.as_ref())),
        ("metadata", c.metadata.clone().map(Value::Object)),
    ])
}

/// The learning hooks: each call written down, ids issued in order, one method made to fail.
pub struct FakeLessons {
    log: Log,
    start: f64,
    shown: String,
    empty_ids: bool,
    throws: String,
    issued: Cell<u32>,
}

impl FakeLessons {
    pub fn new(plan: &Value, log: Log, start: f64) -> Self {
        Self {
            log,
            start,
            shown: string(plan, "shown"),
            empty_ids: flag(plan, "ids"),
            throws: string(plan, "hookThrows"),
            issued: Cell::new(0),
        }
    }
}

#[async_trait(?Send)]
impl ErrorLessons for FakeLessons {
    fn enable(&self) -> Result<(), AppError> {
        self.log.push(s("enable"));
        Ok(())
    }
    fn disable(&self) -> Result<(), AppError> {
        self.log.push(s("disable"));
        Ok(())
    }
    fn on_before_error_analysis(
        &self,
        context: hooks::ErrorContext,
    ) -> Result<ErrorLessonsOnBeforeErrorAnalysisResult, AppError> {
        self.log
            .push(entry("before", context_value(&context, self.start)));
        if self.throws == "before" {
            return Err(AppError::new("before failed"));
        }
        self.issued.set(self.issued.get() + 1);
        Ok(ErrorLessonsOnBeforeErrorAnalysisResult {
            suggestions: Vec::new(),
            recovery_injection: self.shown.clone(),
            correlation_id: if self.empty_ids {
                String::new()
            } else {
                format!("id-{}", self.issued.get())
            },
        })
    }
    async fn on_after_error_resolution(&self, r: hooks::ResolutionContext) -> Result<(), AppError> {
        let rest = members([
            ("action", Some(js(&r.action))),
            ("success", Some(b(r.success))),
            ("resolutionTimeMs", r.resolution_time_ms.map(Value::Number)),
            ("attempts", r.attempts.map(Value::Number)),
            (
                "appliedInstinctIds",
                r.applied_instinct_ids
                    .as_ref()
                    .map(|ids| Value::Array(ids.iter().map(s).collect())),
            ),
            ("taskRunId", opt_string(r.task_run_id.as_ref())),
            ("correlationId", opt_string(r.correlation_id.as_ref())),
            ("derivation", r.derivation.map(|d| s(d.as_str()))),
        ]);
        self.log.push(Value::Array(vec![
            s("after"),
            context_value(&r.error_context, self.start),
            rest,
        ]));
        sb_rt::yield_now().await;
        self.log.push(s("after settles"));
        if self.throws == "after" {
            return Err(AppError::new("after failed"));
        }
        Ok(())
    }
    fn discard_exposure(&self, correlation_id: String) -> Result<(), AppError> {
        self.log.push(entry("discard", s(&correlation_id)));
        if self.throws == "discard" {
            return Err(AppError::new("discard failed"));
        }
        Ok(())
    }
}

/// The report of a recorded `recordResolution` step.
pub fn resolution_in(step: &Value) -> ResolutionReport {
    ResolutionReport {
        tool_name: string(step, "tool"),
        error_output: "e".into(),
        analysis: ErrorAnalysis {
            has_errors: true,
            error_count: 1.0,
            summary: "s".into(),
            recovery_injection: "r".into(),
            learned_solutions: None,
            signature: None,
        },
        action: text(step, "action"),
        success: flag(step, "success"),
        resolution_time_ms: step.get("time").map(to_number),
        attempts: step.get("attempts").map(to_number),
        applied_instinct_ids: step.get("ids").map(|_| {
            texts(step, "ids")
                .iter()
                .map(JsString::to_string_lossy)
                .collect()
        }),
        task_run_id: step.get("taskRunId").map(|_| string(step, "taskRunId")),
        correlation_id: step
            .get("correlationId")
            .map(|_| string(step, "correlationId")),
        derivation: match string(step, "derivation").as_str() {
            "reported" => Some(hooks::ResolutionDerivation::Reported),
            "observed-success" => Some(hooks::ResolutionDerivation::ObservedSuccess),
            _ => None,
        },
    }
}
