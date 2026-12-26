//! The stubs of the end-turn test files: each collaborator does what its `vi.fn` did.
//!
//! What the Rust types cannot hold is mapped once, here. The task type `code_generation`
//! (underscore) is in neither `WORK_TASK_TYPES` nor `EXECUTABLE_TASK_TYPES`, so it is
//! [`UNLISTED`]; criticality `normal` and an absent complexity are `Medium`/`Moderate`,
//! `interactionConfig: {}` has no `hard-blockers-only` policy (`Standard`), clarification
//! `passthrough` is `None`, and `{ summary }` is a verifier result with empty evidence.
#![allow(dead_code, clippy::unwrap_used, clippy::type_complexity)]

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Once;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, StepResult, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::tasks::types::{TaskProgressSignal, TaskProgressUpdate};
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::Object;
use sb_log::LogEntry;
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_clarification::{
    ClarificationContext, ClarificationIntervention, ClarificationKind,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::*;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    LoopRecoveryAction, LoopRecoveryIntervention, VerifierIntervention, VerifierInterventionKind,
};
use sb_turn::agents::orchestrator_loop_shared::RecordPhaseOutcomeParams;
use sb_turn::agents::orchestrator_reflection_handler::types::{
    ActionStatus, BgHandlerContext, HandlerCore, InteractiveHandlerContext, LoopAction,
};
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_turn::agents::test_hooks::{self, Hooks};
use sb_verify::agents::autonomy::control_loop_tracker::{
    ControlLoopConfig, ControlLoopGateKind, ControlLoopTracker,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::verifier_pipeline::{
    VerifierPipelineDecision, VerifierPipelineEvidence, VerifierPipelineResult,
};
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};
use sb_verify::agents::autonomy::visibility_review::{
    VisibilityReviewDecision, VisibilityReviewDecisionKind,
};

/// A type no rule of the original lists, as its `code_generation` is.
pub const UNLISTED: TaskType = TaskType::CodeReview;

pub fn js(text: &str) -> JsString {
    text.into()
}

/// Runs a test on a runtime, with the logger set up.
pub fn world<F: Future<Output = ()> + 'static>(body: F) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let path = std::env::temp_dir().join("sb-turn-w7t2-end-turn.log");
        let _ = sb_log::create_logger("error", &path.to_string_lossy());
    });
    test_hooks::set(Hooks::default());
    sb_rt::run(body).unwrap();
    test_hooks::set(Hooks::default());
}

/// The assignments of the originals carry no provider: any call of one throws.
struct NoProvider;

#[async_trait::async_trait(?Send)]
impl IAIProvider for NoProvider {
    fn name(&self) -> String {
        "test-provider".to_owned()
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
        Err(AppError::new("no provider"))
    }
}

pub fn assignment() -> SupervisorAssignment {
    SupervisorAssignment {
        role: SupervisorRole::Executor,
        provider_name: "test-provider".to_owned(),
        model_id: Some("test-model".to_owned()),
        provider: Rc::new(NoProvider),
        reason: String::new(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

pub fn task(r#type: TaskType) -> TaskClassification {
    TaskClassification {
        r#type,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

pub fn strategy(task: TaskClassification) -> Rc<SupervisorExecutionStrategy> {
    Rc::new(SupervisorExecutionStrategy {
        task,
        planner: assignment(),
        executor: assignment(),
        reviewer: assignment(),
        synthesizer: assignment(),
        uses_multiple_providers: false,
        provider_pinned: false,
    })
}

pub fn clarification_context() -> ClarificationContext {
    ClarificationContext {
        interaction_config: InteractionConfig {
            mode: InteractionMode::SilentFirst,
            heartbeat_after_ms: 1000.0,
            heartbeat_interval_ms: 1000.0,
            escalation_policy: EscalationPolicy::Standard,
        },
        tool_metadata_by_name: Rc::new(HashMap::new()),
    }
}

/// `makeMinimalInterventionDeps`. `strict` is the stub of the files whose object has no
/// `getReviewerAssignment` and no `classifyTask`: a call of either throws.
pub struct Deps {
    pub strict: bool,
}

impl InterventionDeps for Deps {
    fn tools_root(
        &self,
    ) -> Option<sb_verify::agents::autonomy::verifier_pipeline_unverifiable::ToolsRoot> {
        None
    }
    fn get_reviewer_assignment(
        &self,
        _identity_key: &str,
        _strategy: Option<&SupervisorExecutionStrategy>,
    ) -> Result<SupervisorAssignment, AppError> {
        if self.strict {
            return Err(AppError::new("getReviewerAssignment is not a function"));
        }
        Ok(assignment())
    }
    fn classify_task(&self, _prompt: &JsString) -> Result<TaskClassification, AppError> {
        if self.strict {
            return Err(AppError::new("classifyTask is not a function"));
        }
        Ok(task(UNLISTED))
    }
    fn build_supervisor_role_prompt(
        &self,
        _strategy: &SupervisorExecutionStrategy,
        _assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        Ok(JsString::default())
    }
    fn system_prompt(&self) -> JsString {
        js("test system prompt")
    }
    fn project_path(&self) -> Option<String> {
        None
    }
    fn clarification_context(&self) -> ClarificationContext {
        clarification_context()
    }
    fn strip_internal_decision_markers(&self, text: &JsString) -> JsString {
        text.clone()
    }
    fn require_plan_review(
        &self,
        _chat_id: &str,
        _reason: &str,
        _plan_text: &JsString,
        _requested_by: &str,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        js(&format!("Plan: {}", draft.to_string_lossy()))
    }
    fn record_execution_trace(&self, _record: &ExecutionTraceRecord<'_>) -> Result<(), AppError> {
        Ok(())
    }
    fn record_auxiliary_usage(
        &self,
        _provider_name: &str,
        _usage: Option<&TokenUsage>,
        _handler: Option<&UsageHandler>,
        _model_id: Option<&str>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn record_phase_outcome(&self, _params: &PhaseOutcomeCallParams<'_>) -> Result<(), AppError> {
        Ok(())
    }
    fn build_phase_outcome_telemetry(
        &self,
        _params: &PhaseTelemetryRequest<'_>,
    ) -> Result<Option<PhaseOutcomeTelemetry>, AppError> {
        Ok(None)
    }
    fn record_runtime_artifact_evaluation(
        &self,
        _params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn get_task_run_id(&self) -> Option<String> {
        None
    }
    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        Box::pin(async move { Ok(params.draft) })
    }
    fn run_visibility_review(
        &self,
        _params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        Box::pin(async {
            Ok(VisibilityReviewResult {
                decision: Some(VisibilityReviewDecision {
                    decision: Some(VisibilityReviewDecisionKind::Allow),
                    reason: Some(js("safe to surface")),
                    recommended_next_action: None,
                }),
                usage: None,
            })
        })
    }
    fn execute_tool_calls(
        &self,
        _chat_id: String,
        _tool_calls: Vec<ToolCall>,
        _options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn phase_refuses(&self, _tool_name: &str, _phase: AgentPhase) -> bool {
        false
    }
    fn get_log_ring_buffer(&self) -> Vec<LogEntry> {
        Vec::new()
    }
    fn random_uuid(&self) -> String {
        "uuid".to_owned()
    }
    fn build_structured_progress_signal(
        &self,
        _prompt: &JsString,
        _title: &JsString,
        signal: TaskProgressSignal,
        _language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        Ok(signal)
    }
}

/// The calls of `ctx.recordPhaseOutcome`.
pub type Records = Rc<RefCell<Vec<RecordPhaseOutcomeParams>>>;

pub fn statuses(records: &Records) -> Vec<PhaseOutcomeStatus> {
    records.borrow().iter().map(|r| r.status).collect()
}

/// A guard that raises nothing and has nothing unmet.
pub fn silent_guard() -> Rc<StradaConformanceGuard> {
    Rc::new(StradaConformanceGuard::new(
        None,
        ConformanceGuardOptions {
            enabled: Some(false),
            ..ConformanceGuardOptions::default()
        },
    ))
}

pub struct Fixture {
    pub core: HandlerCore,
    pub bg: BgHandlerContext,
    pub interactive: InteractiveHandlerContext,
    pub records: Records,
}

/// The context of the originals: empty session, no tools, nothing verified.
pub fn fixture(
    prompt: &str,
    response: Option<&str>,
    classification: TaskClassification,
) -> Fixture {
    let records = Records::default();
    let held = Rc::clone(&records);
    let prompt = js(prompt);
    let core = HandlerCore {
        chat_id: "test-chat".to_owned(),
        identity_key: "test-user".to_owned(),
        prompt: prompt.clone(),
        response_text: response.map(js),
        response_usage: None,
        execution_strategy: strategy(classification),
        execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&prompt))),
        self_verification: Rc::new(RefCell::new(SelfVerification::new())),
        strada_conformance: silent_guard(),
        task_started_at_ms: sb_rt::date_now(),
        current_tool_names: Vec::new(),
        current_assignment: assignment(),
        intervention_deps: Rc::new(Deps { strict: false }),
        session: Rc::new(RefCell::new(Session::default())),
        record_phase_outcome: Rc::new(move |p| {
            held.borrow_mut().push(p);
            Ok(())
        }),
        build_phase_outcome_telemetry: Rc::new(|_| Ok(None)),
        usage_handler: None,
        parent_run: None,
    };
    let bg = BgHandlerContext {
        progress_assessment_enabled: Some(false),
        control_loop_tracker: tracker(),
        worker_collector: None,
        progress_title: js("Test"),
        progress_language: ProgressLanguage::En,
        iteration: 0.0,
        workspace_lease: None,
        system_prompt: js("test"),
        emit_progress: Rc::new(|_: TaskProgressUpdate| Ok(())),
        build_structured_progress_signal: Rc::new(|_, _, signal, _| Ok(signal)),
        get_clarification_context: Rc::new(|| Ok(clarification_context())),
        format_boundary_visible_text: Rc::new(|d| Ok(d.visible_text.clone())),
        append_visible_assistant_message: Rc::new(|_, _| Ok(())),
        synthesize_user_facing_response: Rc::new(|p| Box::pin(async move { Ok(p.draft) })),
        persist_session_to_memory: Rc::new(|_, _, _| Box::pin(async { Ok(()) })),
        get_visible_transcript: Rc::new(|_| Ok(Vec::new())),
    };
    let interactive = InteractiveHandlerContext {
        system_prompt: js("test"),
        progress_assessment_enabled: None,
        control_loop_tracker: None,
    };
    Fixture {
        core,
        bg,
        interactive,
        records,
    }
}

pub fn tracker() -> Rc<RefCell<ControlLoopTracker>> {
    Rc::new(RefCell::new(ControlLoopTracker::new(
        ControlLoopConfig::default(),
    )))
}

/// `createInitialState(prompt)` with a write that succeeded behind it.
pub fn state_after_a_write(prompt: &str) -> AgentState {
    let mut state = create_initial_state(js(prompt));
    state
        .step_results
        .push(step("file_write", "wrote KilnSchedule.cs"));
    state
}

pub fn step(tool: &str, summary: &str) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success: true,
        summary: js(summary),
        timestamp: sb_rt::date_now(),
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

/// The session's messages, each as `(role, content, systemTurn)`.
pub fn messages(session: &SessionRef) -> Vec<Message> {
    session.borrow().messages.clone()
}

pub fn content(message: &Object) -> String {
    message
        .get("content")
        .and_then(|v| v.as_str())
        .map(JsString::to_string_lossy)
        .unwrap_or_default()
}

/// `result.flow === "done"`: the visible text, status and `awaitsAnswer`.
pub fn done(action: &LoopAction) -> Option<(String, Option<ActionStatus>, Option<bool>)> {
    match action {
        LoopAction::Done {
            visible_text,
            status,
            awaits_answer,
            ..
        } => Some((visible_text.to_string_lossy(), *status, *awaits_answer)),
        _ => None,
    }
}

// ── The spies on the pipeline ──

fn once<P: 'static, T: 'static, E: 'static>(
    value: T,
) -> Option<Rc<dyn Fn(&P) -> Option<Result<T, E>>>> {
    let left = RefCell::new(Some(value));
    Some(Rc::new(move |_| left.borrow_mut().take().map(Ok)))
}

pub fn clarification(kind: ClarificationKind, text: Option<&str>) -> ClarificationIntervention {
    let mut out = ClarificationIntervention::of(kind);
    match kind {
        ClarificationKind::Continue => out.gate = text.map(js),
        _ => out.message = text.map(js),
    }
    out
}

pub fn verifier(
    kind: VerifierInterventionKind,
    gate: Option<&str>,
    summary: &str,
) -> VerifierIntervention {
    let decision = match kind {
        VerifierInterventionKind::Approve => VerifierPipelineDecision::Approve,
        VerifierInterventionKind::Continue => VerifierPipelineDecision::Continue,
        VerifierInterventionKind::Replan => VerifierPipelineDecision::Replan,
    };
    let evidence = VerifierPipelineEvidence {
        review: sb_verify::agents::autonomy::completion_review::CompletionReviewEvidence {
            touched_files: Vec::new(),
            recent_failures: Vec::new(),
            recent_failures_retried_ok: false,
            recent_failure_answers: None,
            recent_log_issues: Vec::new(),
            recent_steps: Vec::new(),
            total_step_count: 0,
            inspection_step_count: 0,
            verification_step_count: 0,
            mutation_step_count: 0,
            verification_state: SelfVerification::new().get_state(),
        },
        task: task(UNLISTED).into(),
        has_terminal_failure_report: false,
        conformance_required: false,
        consecutive_same_errors: 0,
        repeated_error_signature: None,
        verification_tooling: None,
        unverifiable_decision: None,
    };
    VerifierIntervention {
        kind,
        gate: gate.map(js),
        result: VerifierPipelineResult {
            decision,
            gate: gate.map(js),
            summary: summary.into(),
            checks: Vec::new(),
            evidence,
            review_decision: None,
            stage_results: None,
        },
        summary: summary.into(),
    }
}

pub fn approve() -> VerifierIntervention {
    verifier(VerifierInterventionKind::Approve, None, "ok")
}

pub fn boundary(
    kind: InteractionBoundaryDecisionKind,
    visible: Option<&str>,
    reason: &str,
    gate: Option<&str>,
) -> InteractionBoundaryDecision {
    InteractionBoundaryDecision {
        kind,
        reason: reason.to_owned(),
        visible_text: visible.map(js),
        gate: gate.map(str::to_owned),
    }
}

pub fn recovery(
    action: LoopRecoveryAction,
    gate: Option<&str>,
    message: Option<&str>,
    summary: Option<&str>,
) -> LoopRecoveryIntervention {
    let mut out = LoopRecoveryIntervention::of(action);
    out.gate = gate.map(js);
    out.message = message.map(js);
    out.summary = summary.map(js);
    out
}

pub fn draft_clarification_once(hooks: &mut Hooks, value: ClarificationIntervention) {
    hooks.draft_clarification = once(value);
}

pub fn verifier_once(hooks: &mut Hooks, value: VerifierIntervention) {
    hooks.verifier = once(value);
}

pub fn visible_draft_once(hooks: &mut Hooks, value: InteractionBoundaryDecision) {
    hooks.visible_draft = once(value);
}

/// What `handleBackgroundLoopRecovery` was handed.
pub struct Recovered {
    pub daemon_mode: bool,
    pub kind: ControlLoopGateKind,
    pub parent_run: Option<Rc<dyn sb_contracts::traits::ParentRun>>,
}

/// `spyOn(handleBackgroundLoopRecovery).mockResolvedValueOnce(value)`.
pub fn recovery_once(
    hooks: &mut Hooks,
    value: LoopRecoveryIntervention,
) -> Rc<RefCell<Vec<Recovered>>> {
    let calls: Rc<RefCell<Vec<Recovered>>> = Rc::default();
    let held = Rc::clone(&calls);
    let left = RefCell::new(Some(value));
    hooks.loop_recovery = Some(Rc::new(move |p| {
        held.borrow_mut().push(Recovered {
            daemon_mode: p.daemon_mode,
            kind: p.kind,
            parent_run: p.parent_run.clone(),
        });
        left.borrow_mut().take().map(Ok)
    }));
    calls
}

/// `spyOn(decideUserVisibleBoundary)`: the queued answers in turn, then `then`, else the real
/// function. Returns the `visibleDraft` of each call.
pub fn boundary_hook(
    hooks: &mut Hooks,
    queued: Vec<InteractionBoundaryDecision>,
    then: Option<InteractionBoundaryDecision>,
) -> Rc<RefCell<Vec<Option<String>>>> {
    let calls: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let held = Rc::clone(&calls);
    let queued = RefCell::new(VecDeque::from(queued));
    hooks.boundary = Some(Rc::new(move |p| {
        held.borrow_mut()
            .push(p.visible_draft.map(JsString::to_string_lossy));
        queued
            .borrow_mut()
            .pop_front()
            .or_else(|| then.clone())
            .map(Ok)
    }));
    calls
}

pub fn kind_of(name: &str) -> InteractionBoundaryDecisionKind {
    use InteractionBoundaryDecisionKind as Kind;
    match name {
        "final_answer" => Kind::FinalAnswer,
        "plan_review" => Kind::PlanReview,
        "terminal_failure" => Kind::TerminalFailure,
        "ask_user" => Kind::AskUser,
        "blocked" => Kind::Blocked,
        other => panic!("unknown kind {other}"),
    }
}

pub const LOOP_REPLAN: LoopRecoveryAction = LoopRecoveryAction::Replan;
