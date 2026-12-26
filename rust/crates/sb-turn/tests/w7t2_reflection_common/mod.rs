//! Stand-ins for the `w7t2_reflection*` tests: each one records what the original's `vi.fn`s see.
#![allow(dead_code, clippy::unwrap_used, clippy::type_complexity)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, create_initial_state, transition_phase,
};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::agents::providers::provider_interface::{IAIProvider, ProviderCallOptions};
use sb_contracts::tasks::types::{TaskProgressSignal, TaskProgressUpdate};
use sb_contracts::traits::ParentRun;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::LogEntry;
use sb_session::agents::message::{Message, object};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_clarification::{
    ClarificationContext, ClarificationIntervention, ClarificationKind,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::*;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    LoopRecoveryAction, LoopRecoveryIntervention, VerifierIntervention, VerifierInterventionKind,
};
use sb_turn::agents::orchestrator_loop_shared::RecordPhaseOutcomeParams;
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_turn::agents::test_hooks::{self, Hooks};
use sb_verify::agents::autonomy::completion_review::CompletionReviewEvidence;
use sb_verify::agents::autonomy::control_loop_tracker::{ControlLoopConfig, ControlLoopTracker};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::verifier_pipeline::{
    ReviewTask, VerifierPipelineDecision, VerifierPipelineEvidence, VerifierPipelineResult,
};
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};
use sb_verify::agents::autonomy::visibility_review::{
    VisibilityReviewDecision, VisibilityReviewDecisionKind,
};

pub fn js(text: &str) -> JsString {
    JsString::from(text)
}

/// Runs one case on a fresh runtime, with a logger and no hooks left over.
pub fn run<F: Future<Output = ()> + 'static>(case: F) {
    let path = std::env::temp_dir().join("sb-turn-w7t2-reflection.log");
    let _ = sb_log::create_logger("error", &path.to_string_lossy());
    test_hooks::set(Hooks::default());
    sb_rt::run(case).unwrap();
    test_hooks::set(Hooks::default());
}

struct Silent;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Silent {
    fn name(&self) -> String {
        "p".to_owned()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities::default()
    }

    async fn chat(
        &self,
        _: &JsString,
        _: Vec<ConversationMessage>,
        _: Vec<ToolDefinition>,
        _: Option<ProviderCallOptions>,
    ) -> Result<ProviderResponse, AppError> {
        Err(AppError::new("the original scripts no provider"))
    }
}

pub fn assignment(role: SupervisorRole, provider: &str, model: &str) -> SupervisorAssignment {
    SupervisorAssignment {
        role,
        provider_name: provider.to_owned(),
        model_id: Some(model.to_owned()),
        provider: Rc::new(Silent),
        reason: "r".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    }
}

pub fn strategy(
    r#type: TaskType,
    complexity: TaskComplexity,
    provider: &str,
    model: &str,
) -> SupervisorExecutionStrategy {
    let of = |role| assignment(role, provider, model);
    SupervisorExecutionStrategy {
        task: TaskClassification {
            r#type,
            complexity,
            criticality: TaskCriticality::Medium,
        },
        planner: of(SupervisorRole::Planner),
        executor: of(SupervisorRole::Executor),
        reviewer: of(SupervisorRole::Reviewer),
        synthesizer: of(SupervisorRole::Synthesizer),
        uses_multiple_providers: false,
        provider_pinned: false,
    }
}

pub fn clarification_context() -> ClarificationContext {
    ClarificationContext {
        interaction_config: InteractionConfig {
            mode: InteractionMode::SilentFirst,
            heartbeat_after_ms: 1000.0,
            heartbeat_interval_ms: 1000.0,
            escalation_policy: EscalationPolicy::HardBlockersOnly,
        },
        tool_metadata_by_name: Rc::new(HashMap::new()),
    }
}

/// `interventionDeps`.
#[derive(Default)]
pub struct Deps {
    /// `stripInternalDecisionMarkers` answers "" whatever it is handed.
    pub strip_to_empty: bool,
    /// What `synthesizeUserFacingResponse` answers; the draft when unset.
    pub synth: Option<&'static str>,
    /// Put before the draft where `synth` is unset.
    pub synth_prefix: &'static str,
    /// The drafts `synthesizeUserFacingResponse` was handed.
    pub synthesized: RefCell<Vec<JsString>>,
}

impl InterventionDeps for Deps {
    fn tools_root(
        &self,
    ) -> Option<sb_verify::agents::autonomy::verifier_pipeline_unverifiable::ToolsRoot> {
        None
    }
    fn get_reviewer_assignment(
        &self,
        _: &str,
        _: Option<&SupervisorExecutionStrategy>,
    ) -> Result<SupervisorAssignment, AppError> {
        Err(AppError::new("getReviewerAssignment is not a function"))
    }
    fn classify_task(&self, _: &JsString) -> Result<TaskClassification, AppError> {
        Err(AppError::new("classifyTask is not a function"))
    }
    fn build_supervisor_role_prompt(
        &self,
        _: &SupervisorExecutionStrategy,
        _: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        Ok(JsString::default())
    }
    fn system_prompt(&self) -> JsString {
        js("s")
    }
    fn project_path(&self) -> Option<String> {
        None
    }
    fn clarification_context(&self) -> ClarificationContext {
        clarification_context()
    }
    fn strip_internal_decision_markers(&self, text: &JsString) -> JsString {
        if self.strip_to_empty {
            JsString::default()
        } else {
            text.clone()
        }
    }
    fn require_plan_review(&self, _: &str, _: &str, _: &JsString, _: &str) -> Result<(), AppError> {
        Ok(())
    }
    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        draft.clone()
    }
    fn record_execution_trace(&self, _: &ExecutionTraceRecord<'_>) -> Result<(), AppError> {
        Ok(())
    }
    fn record_auxiliary_usage(
        &self,
        _: &str,
        _: Option<&TokenUsage>,
        _: Option<&UsageHandler>,
        _: Option<&str>,
    ) -> Result<(), AppError> {
        Ok(())
    }
    fn record_phase_outcome(&self, _: &PhaseOutcomeCallParams<'_>) -> Result<(), AppError> {
        Ok(())
    }
    fn build_phase_outcome_telemetry(
        &self,
        _: &PhaseTelemetryRequest<'_>,
    ) -> Result<Option<PhaseOutcomeTelemetry>, AppError> {
        Ok(None)
    }
    fn record_runtime_artifact_evaluation(
        &self,
        _: &RuntimeArtifactEvaluation<'_>,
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
        self.synthesized.borrow_mut().push(params.draft.clone());
        let out = self.synth.map_or_else(
            || {
                let mut out = js(self.synth_prefix);
                out.push_str(&params.draft.to_string_lossy());
                out
            },
            js,
        );
        Box::pin(async move { Ok(out) })
    }
    fn run_visibility_review(
        &self,
        _: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        Box::pin(async {
            Ok(VisibilityReviewResult {
                decision: Some(VisibilityReviewDecision {
                    decision: Some(VisibilityReviewDecisionKind::Allow),
                    reason: Some(js("ok")),
                    recommended_next_action: None,
                }),
                usage: None,
            })
        })
    }
    fn execute_tool_calls(
        &self,
        _: String,
        _: Vec<ToolCall>,
        _: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn phase_refuses(&self, _: &str, _: AgentPhase) -> bool {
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
        _: &JsString,
        _: &JsString,
        signal: TaskProgressSignal,
        _: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        Ok(signal)
    }
}

/// What the context's `vi.fn`s saw.
#[derive(Default)]
pub struct Seen {
    pub outcomes: RefCell<Vec<RecordPhaseOutcomeParams>>,
    pub emitted: RefCell<Vec<TaskProgressUpdate>>,
    /// `buildStructuredProgressSignal`: prompt, title, kind, language.
    pub signals: RefCell<Vec<(JsString, JsString, &'static str, Option<ProgressLanguage>)>>,
    pub persisted: Cell<u32>,
    /// The drafts `ctx.synthesizeUserFacingResponse` was handed.
    pub synthesized: RefCell<Vec<JsString>>,
}

impl Seen {
    pub fn statuses(&self) -> Vec<&'static str> {
        self.outcomes
            .borrow()
            .iter()
            .map(|o| o.status.as_str())
            .collect()
    }
}

pub fn conformance_off() -> Rc<StradaConformanceGuard> {
    Rc::new(StradaConformanceGuard::new(
        None,
        ConformanceGuardOptions {
            enabled: Some(false),
            ..ConformanceGuardOptions::default()
        },
    ))
}

pub fn core(
    prompt: &str,
    response: Option<&str>,
    strategy: SupervisorExecutionStrategy,
    current: SupervisorAssignment,
    deps: Rc<Deps>,
    seen: &Rc<Seen>,
) -> HandlerCore {
    let sink = Rc::clone(seen);
    HandlerCore {
        chat_id: "chat-1".to_owned(),
        identity_key: "key-1".to_owned(),
        prompt: js(prompt),
        response_text: response.map(js),
        response_usage: None,
        execution_strategy: Rc::new(strategy),
        execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&js(prompt)))),
        self_verification: Rc::new(RefCell::new(SelfVerification::new())),
        strada_conformance: conformance_off(),
        task_started_at_ms: sb_rt::date_now(),
        current_tool_names: Vec::new(),
        current_assignment: current,
        intervention_deps: deps,
        session: Rc::new(RefCell::new(Session::default())),
        record_phase_outcome: Rc::new(move |p| {
            sink.outcomes.borrow_mut().push(p);
            Ok(())
        }),
        build_phase_outcome_telemetry: Rc::new(|_| Ok(None)),
        usage_handler: None,
        parent_run: None,
    }
}

pub fn tracker() -> Rc<RefCell<ControlLoopTracker>> {
    Rc::new(RefCell::new(ControlLoopTracker::new(ControlLoopConfig {
        hard_cap_replan: Some(5.0),
        hard_cap_block: Some(8.0),
        ..ControlLoopConfig::default()
    })))
}

/// The background half; `ctx.synthesizeUserFacingResponse` answers `synth`, or the draft.
pub fn bg(
    title: &str,
    iteration: f64,
    synth: Option<&'static str>,
    seen: &Rc<Seen>,
) -> BgHandlerContext {
    let emitted = Rc::clone(seen);
    let signals = Rc::clone(seen);
    let synthesized = Rc::clone(seen);
    let persisted = Rc::clone(seen);
    BgHandlerContext {
        progress_assessment_enabled: Some(false),
        control_loop_tracker: tracker(),
        worker_collector: None,
        progress_title: js(title),
        progress_language: ProgressLanguage::En,
        iteration,
        workspace_lease: None,
        system_prompt: js("You are a helpful assistant."),
        emit_progress: Rc::new(move |update| {
            emitted.emitted.borrow_mut().push(update);
            Ok(())
        }),
        build_structured_progress_signal: Rc::new(move |prompt, title, signal, language| {
            signals.signals.borrow_mut().push((
                prompt.clone(),
                title.clone(),
                signal.kind.as_str(),
                language,
            ));
            Ok(signal)
        }),
        get_clarification_context: Rc::new(|| Ok(clarification_context())),
        format_boundary_visible_text: Rc::new(|decision| Ok(decision.visible_text.clone())),
        append_visible_assistant_message: Rc::new(|_, _| Ok(())),
        synthesize_user_facing_response: Rc::new(move |params| {
            synthesized
                .synthesized
                .borrow_mut()
                .push(params.draft.clone());
            let out = synth.map_or(params.draft, js);
            Box::pin(async move { Ok(out) })
        }),
        persist_session_to_memory: Rc::new(move |_, _, _| {
            persisted.persisted.set(persisted.persisted.get() + 1);
            Box::pin(async { Ok(()) })
        }),
        get_visible_transcript: Rc::new(|_| Ok(Vec::new())),
    }
}

pub fn interactive(tracker: Option<Rc<RefCell<ControlLoopTracker>>>) -> InteractiveHandlerContext {
    InteractiveHandlerContext {
        system_prompt: js("You are a helpful assistant."),
        progress_assessment_enabled: Some(false),
        control_loop_tracker: tracker,
    }
}

/// `createInitialState` moved to EXECUTING and then REFLECTING.
pub fn reflecting(prompt: &str) -> AgentState {
    let state = create_initial_state(js(prompt));
    let executing = transition_phase(&state, AgentPhase::Executing).unwrap();
    transition_phase(&executing, AgentPhase::Reflecting).unwrap()
}

fn message(role: &str, content: &str, system_turn: bool) -> Message {
    let mut members: Vec<(&'static str, Value)> =
        vec![("role", role.into()), ("content", content.into())];
    if system_turn {
        members.push(("systemTurn", Value::Bool(true)));
    }
    Rc::new(match <[(&str, Value); 3]>::try_from(members) {
        Ok(three) => object(three),
        Err(two) => object(<[(&str, Value); 2]>::try_from(two).unwrap()),
    })
}

pub fn messages(session: &SessionRef) -> Vec<Object> {
    session
        .borrow()
        .messages
        .iter()
        .map(|m| (**m).clone())
        .collect()
}

/// `toContainEqual({ role: "assistant", content })`.
pub fn has_assistant(session: &SessionRef, content: &str) -> bool {
    messages(session).contains(&message("assistant", content, false))
}

/// `toContainEqual({ role: "user", content, systemTurn: true })`.
pub fn has_system_turn(session: &SessionRef, content: &str) -> bool {
    messages(session).contains(&message("user", content, true))
}

pub fn assistant_count(session: &SessionRef) -> usize {
    messages(session)
        .iter()
        .filter(|m| m.get("role") == Some(&Value::from("assistant")))
        .count()
}

/// `mockResolvedValueOnce`: the first call answers, the rest run the function.
fn once<P, T: Clone + 'static, E>(value: T) -> Option<Rc<dyn Fn(&P) -> Option<Result<T, E>>>>
where
    P: 'static,
    E: 'static,
{
    let left = RefCell::new(Some(value));
    Some(Rc::new(move |_| left.borrow_mut().take().map(Ok)))
}

pub fn clarification(kind: ClarificationKind, gate: Option<&str>) -> ClarificationIntervention {
    let mut out = ClarificationIntervention::of(kind);
    out.gate = gate.map(js);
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
    VerifierIntervention {
        kind,
        gate: gate.map(js),
        result: VerifierPipelineResult {
            decision,
            gate: gate.map(js),
            summary: summary.into(),
            checks: Vec::new(),
            evidence: empty_evidence(),
            review_decision: None,
            stage_results: None,
        },
        summary: summary.into(),
    }
}

/// The evidence of a run that did nothing: every field falsy.
fn empty_evidence() -> VerifierPipelineEvidence {
    VerifierPipelineEvidence {
        review: CompletionReviewEvidence {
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
        task: ReviewTask {
            r#type: String::new(),
            complexity: TaskComplexity::Simple,
            criticality: TaskCriticality::Medium,
        },
        has_terminal_failure_report: false,
        conformance_required: false,
        consecutive_same_errors: 0,
        repeated_error_signature: None,
        verification_tooling: None,
        unverifiable_decision: None,
    }
}

pub fn visible_draft(
    kind: InteractionBoundaryDecisionKind,
    visible: &str,
    reason: &str,
) -> InteractionBoundaryDecision {
    InteractionBoundaryDecision {
        kind,
        reason: reason.to_owned(),
        visible_text: Some(js(visible)),
        gate: None,
    }
}

pub fn recovery(action: LoopRecoveryAction) -> LoopRecoveryIntervention {
    LoopRecoveryIntervention::of(action)
}

pub fn hook_draft_clarification(hooks: &mut Hooks, value: ClarificationIntervention) {
    hooks.draft_clarification = once(value);
}

pub fn hook_verifier(hooks: &mut Hooks, value: VerifierIntervention) {
    hooks.verifier = once(value);
}

pub fn hook_visible_draft(hooks: &mut Hooks, value: InteractionBoundaryDecision) {
    hooks.visible_draft = once(value);
}

/// `spyOn(handleBackgroundLoopRecovery)`: keeps `daemonMode` and `parentRun` of each call.
pub type Calls = Rc<RefCell<Vec<(bool, Option<Rc<dyn ParentRun>>)>>>;

pub fn hook_recovery(hooks: &mut Hooks, value: LoopRecoveryIntervention) -> Calls {
    let calls = Calls::default();
    let sink = Rc::clone(&calls);
    let left = RefCell::new(Some(value));
    hooks.loop_recovery = Some(Rc::new(move |params| {
        sink.borrow_mut()
            .push((params.daemon_mode, params.parent_run.clone()));
        left.borrow_mut().take().map(Ok)
    }));
    calls
}

/// A run's scope that is only ever told apart from others.
pub struct Scope;

#[allow(clippy::unimplemented)]
impl ParentRun for Scope {
    fn signal(&self) -> sb_rt::AbortSignal {
        unimplemented!("only its identity is read")
    }
    fn budget(&self) -> Rc<dyn Budget> {
        unimplemented!("only its identity is read")
    }
    fn clock_view(&self) -> Rc<dyn RunClockView> {
        unimplemented!("only its identity is read")
    }
    fn metric_id(&self) -> Option<String> {
        None
    }
    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}
