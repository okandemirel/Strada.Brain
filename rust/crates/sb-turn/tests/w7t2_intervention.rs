//! The counterparts of `orchestrator-intervention-pipeline.test.ts` and of the parts of
//! `orchestrator-intervention-pipeline.parent-run.test.ts` that this crate holds.
#![allow(clippy::unwrap_used, clippy::unimplemented)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Once;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::agent_core::control::budget::Budget;
use sb_contracts::agent_core::control::run_clock::RunClockView;
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, StepResult, create_initial_state, transition_phase,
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
use sb_rt::{AbortController, AbortReason, AbortSignal};
use sb_session::agents::orchestrator_session_manager::{Session, SessionRef};
use sb_turn::agents::orchestrator_clarification::ClarificationContext;
use sb_turn::agents::orchestrator_end_turn_handler::{BgEndTurnContext, handle_bg_end_turn};
use sb_turn::agents::orchestrator_intervention_pipeline::*;
use sb_turn::agents::orchestrator_reflection_handler::*;
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_verify::agents::autonomy::control_loop_tracker::{
    ControlLoopConfig, ControlLoopGateEvent, ControlLoopGateKind, ControlLoopTracker,
};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::strada_conformance::{
    ConformanceGuardOptions, StradaConformanceGuard,
};
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::ToolsRoot;
use sb_verify::agents::autonomy::visibility_review::{
    VisibilityReviewDecision, VisibilityReviewDecisionKind,
};

fn start_logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        sb_log::create_logger("error", &dir.join("test.log").to_string_lossy()).unwrap();
    });
}

fn run<F: std::future::Future<Output = ()> + 'static>(work: F) {
    start_logger();
    sb_rt::run(work).unwrap();
}

/// The reviewer's provider: one reply for every call, or a rejection.
struct Reviewer {
    reply: Result<String, String>,
    calls: Cell<u32>,
}

#[async_trait::async_trait(?Send)]
impl IAIProvider for Reviewer {
    fn name(&self) -> String {
        "reviewer".to_owned()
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
        self.calls.set(self.calls.get() + 1);
        match &self.reply {
            Ok(text) => Ok(ProviderResponse {
                text: text.as_str().into(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: None,
                served_by: None,
                meta: None,
                auxiliary_usage: None,
            }),
            Err(message) => Err(AppError::new(message.clone())),
        }
    }
}

const PROGRESSING: &str = r#"{"verdict":"progressing","confidence":"low"}"#;

fn reviewer_with(reply: Result<&str, &str>) -> Rc<Reviewer> {
    Rc::new(Reviewer {
        reply: reply.map(str::to_owned).map_err(str::to_owned),
        calls: Cell::new(0),
    })
}

fn strategy_of(reviewer: &Rc<Reviewer>) -> SupervisorExecutionStrategy {
    let assignment = |role, name: &str| SupervisorAssignment {
        role,
        provider_name: name.to_owned(),
        model_id: Some("test-model".to_owned()),
        provider: Rc::clone(reviewer) as Rc<dyn IAIProvider>,
        reason: "because".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
        served_by: None,
        substitution: None,
    };
    SupervisorExecutionStrategy {
        task: TaskClassification {
            r#type: TaskType::CodeGeneration,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        },
        planner: assignment(SupervisorRole::Planner, "planner"),
        executor: assignment(SupervisorRole::Executor, "executor"),
        reviewer: assignment(SupervisorRole::Reviewer, "reviewer"),
        synthesizer: assignment(SupervisorRole::Synthesizer, "synth"),
        uses_multiple_providers: false,
        provider_pinned: false,
    }
}

/// `vi.fn` over `executeToolCalls`.
type Execute = Rc<
    dyn Fn(
        Vec<ToolCall>,
        ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>>,
>;

/// `makeDeps`.
struct Deps {
    execute: Execute,
    execute_calls: Cell<u32>,
    visibility: Option<(VisibilityReviewDecisionKind, &'static str, &'static str)>,
    visibility_calls: Cell<u32>,
    plan_reviews: RefCell<Vec<(String, String, String, String)>>,
    /// The phases in which the gate was asked about `delegate_code_review`.
    gate_phases: RefCell<Vec<AgentPhase>>,
    /// `recordAuxiliaryUsage`: the provider and the model billed.
    billed: RefCell<Vec<(String, Option<String>)>>,
}

fn answering(content: &'static str) -> Execute {
    Rc::new(move |calls, _| {
        Box::pin(async move {
            Ok(calls
                .iter()
                .map(|c| ToolResult {
                    tool_call_id: c.id.clone(),
                    content: content.into(),
                    is_error: Some(false),
                    metadata: Some(Object::new()),
                })
                .collect())
        })
    })
}

fn deps_with(execute: Execute) -> Deps {
    Deps {
        execute,
        execute_calls: Cell::new(0),
        visibility: Some((VisibilityReviewDecisionKind::Allow, "safe to surface", "")),
        visibility_calls: Cell::new(0),
        plan_reviews: RefCell::default(),
        gate_phases: RefCell::default(),
        billed: RefCell::default(),
    }
}

fn make_deps() -> Rc<Deps> {
    Rc::new(deps_with(Rc::new(|_, _| {
        Box::pin(async { Ok(Vec::new()) })
    })))
}

fn clarification_context() -> ClarificationContext {
    let metadata = ["list_directory", "file_read", "search"]
        .into_iter()
        .map(|name| (name.to_owned(), Some(true)))
        .collect();
    ClarificationContext {
        interaction_config: InteractionConfig {
            mode: InteractionMode::SilentFirst,
            heartbeat_after_ms: 1000.0,
            heartbeat_interval_ms: 1000.0,
            escalation_policy: EscalationPolicy::HardBlockersOnly,
        },
        tool_metadata_by_name: Rc::new(metadata),
    }
}

impl InterventionDeps for Deps {
    fn tools_root(&self) -> Option<ToolsRoot> {
        None
    }

    fn get_reviewer_assignment(
        &self,
        _identity_key: &str,
        strategy: Option<&SupervisorExecutionStrategy>,
    ) -> Result<SupervisorAssignment, AppError> {
        strategy
            .map(|s| s.reviewer.clone())
            .ok_or_else(|| AppError::new("no strategy"))
    }

    fn classify_task(&self, _prompt: &JsString) -> Result<TaskClassification, AppError> {
        Err(AppError::new("classifyTask is not scripted"))
    }

    fn build_supervisor_role_prompt(
        &self,
        _strategy: &SupervisorExecutionStrategy,
        _assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        Ok(JsString::default())
    }

    fn system_prompt(&self) -> JsString {
        "test".into()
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
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        self.plan_reviews.borrow_mut().push((
            chat_id.to_owned(),
            reason.to_owned(),
            plan_text.to_string_lossy(),
            requested_by.to_owned(),
        ));
        Ok(())
    }

    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        draft.clone()
    }

    fn record_execution_trace(&self, _record: &ExecutionTraceRecord<'_>) -> Result<(), AppError> {
        Ok(())
    }

    fn record_auxiliary_usage(
        &self,
        provider_name: &str,
        _usage: Option<&TokenUsage>,
        _handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.billed
            .borrow_mut()
            .push((provider_name.to_owned(), model_id.map(str::to_owned)));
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
        self.visibility_calls.set(self.visibility_calls.get() + 1);
        let decision = self
            .visibility
            .map(|(kind, reason, next)| VisibilityReviewDecision {
                decision: Some(kind),
                reason: Some(reason.into()),
                recommended_next_action: (!next.is_empty()).then(|| next.into()),
            });
        Box::pin(async move {
            Ok(VisibilityReviewResult {
                decision,
                usage: None,
            })
        })
    }

    fn execute_tool_calls(
        &self,
        _chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        self.execute_calls.set(self.execute_calls.get() + 1);
        (self.execute)(tool_calls, options)
    }

    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        if tool_name == "delegate_code_review" {
            self.gate_phases.borrow_mut().push(phase);
        }
        false
    }

    fn get_log_ring_buffer(&self) -> Vec<LogEntry> {
        Vec::new()
    }

    fn random_uuid(&self) -> String {
        "uuid-1".to_owned()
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

fn executing(prompt: &str) -> AgentState {
    transition_phase(&create_initial_state(prompt.into()), AgentPhase::Executing).unwrap()
}

fn step(tool: &str, success: bool, timestamp: f64) -> StepResult {
    StepResult {
        tool_name: tool.to_owned(),
        success,
        summary: JsString::default(),
        timestamp,
        error_category: None,
        input_signature: None,
        target_path: None,
        command: None,
    }
}

fn tracker(config: ControlLoopConfig) -> Rc<RefCell<ControlLoopTracker>> {
    Rc::new(RefCell::new(ControlLoopTracker::new(config)))
}

fn caps(stale: f64, replan: f64, block: f64) -> ControlLoopConfig {
    ControlLoopConfig {
        stale_analysis_threshold: Some(stale),
        hard_cap_replan: Some(replan),
        hard_cap_block: Some(block),
        ..ControlLoopConfig::default()
    }
}

/// `makeBaseParams`.
fn base_params(
    tracker: Rc<RefCell<ControlLoopTracker>>,
    reviewer: &Rc<Reviewer>,
) -> LoopRecoveryParams {
    let prompt = "Fix the repeated analysis loop";
    LoopRecoveryParams {
        chat_id: "chat-1".to_owned(),
        identity_key: "identity-1".to_owned(),
        prompt: prompt.into(),
        title: "Fix repeated analysis loop".into(),
        language: None,
        state: executing(prompt),
        strategy: strategy_of(reviewer),
        tracker,
        execution_journal: Rc::new(RefCell::new(ExecutionJournal::new(&prompt.into()))),
        kind: ControlLoopGateKind::ClarificationInternalContinue,
        reason: Some("Clarification review kept the task internal.".into()),
        gate: Some("Please continue internally.".into()),
        iteration: 1.0,
        available_tool_names: Some(vec!["delegate_analysis".to_owned()]),
        self_verification: Rc::new(RefCell::new(SelfVerification::new())),
        usage_handler: None,
        on_progress: Rc::new(|_| Ok(())),
        session: Rc::new(RefCell::new(Session::default())),
        worker_collector: None,
        workspace_lease: None,
        parent_run: None,
        daemon_mode: true,
        max_recovery_episodes: Some(5.0),
        progress_assessment_enabled: Some(true),
        task_started_at_ms: Some(sb_rt::date_now() - 5_000.0),
    }
}

async fn recover(params: LoopRecoveryParams, deps: &Rc<Deps>) -> LoopRecoveryIntervention {
    sb_rt::start(handle_background_loop_recovery(
        params,
        Rc::clone(deps) as Rc<dyn InterventionDeps>,
    ))
    .await
    .unwrap()
}

fn has(text: &Option<JsString>, needle: &str) -> bool {
    text.as_ref()
        .is_some_and(|t| t.to_string_lossy().contains(needle))
}

#[test]
fn delegates_immediately_when_assessment_marks_the_loop_stuck() {
    run(async {
        let deps = Rc::new(deps_with(answering(
            "Helper found the duplicate recovery path and recommended consolidating the editor entry point.",
        )));
        let tracker = tracker(caps(99.0, 99.0, 100.0));
        tracker.borrow_mut().increment_text_only_gate();
        let reviewer = reviewer_with(Ok(
            r#"{"verdict":"stuck","confidence":"high","directive":"Inspect duplicate editor entry points before replanning"}"#,
        ));

        let result = recover(base_params(tracker, &reviewer), &deps).await;

        assert_eq!(result.action, LoopRecoveryAction::Replan);
        assert_eq!(deps.execute_calls.get(), 1);
        assert!(has(&result.gate, "Delegated diagnosis:"));
        assert!(has(
            &result.gate,
            "Helper found the duplicate recovery path"
        ));
    });
}

#[test]
fn does_not_act_on_a_stuck_verdict_the_step_log_contradicts() {
    run(async {
        let deps = Rc::new(deps_with(answering("unused")));
        let tracker = tracker(caps(99.0, 99.0, 100.0));
        tracker.borrow_mut().increment_text_only_gate();
        let reviewer = reviewer_with(Ok(
            r#"{"verdict":"stuck","confidence":"high","directive":"Stop reflecting and edit KilnTimer.cs"}"#,
        ));
        let mut base = base_params(tracker, &reviewer);
        base.state
            .step_results
            .push(step("file_edit", true, sb_rt::date_now() - 30_000.0));

        let result = recover(base, &deps).await;

        assert_eq!(result.action, LoopRecoveryAction::None);
        assert_eq!(deps.execute_calls.get(), 0);
        assert_eq!(reviewer.calls.get(), 0);
    });
}

fn safety_net_delegates(config: ControlLoopConfig, content: &'static str, needle: &'static str) {
    run(async move {
        let deps = Rc::new(deps_with(answering(content)));
        let tracker = tracker(config);
        tracker.borrow_mut().increment_text_only_gate();
        let reviewer = reviewer_with(Ok(PROGRESSING));
        let mut params = base_params(tracker, &reviewer);
        params.progress_assessment_enabled = Some(false);

        let result = recover(params, &deps).await;

        assert_eq!(result.action, LoopRecoveryAction::Replan);
        assert_eq!(deps.execute_calls.get(), 1);
        assert!(has(&result.gate, "Delegated diagnosis:"));
        assert!(has(&result.gate, needle));
    });
}

#[test]
fn delegates_on_stale_analysis_safety_net_triggers() {
    safety_net_delegates(
        caps(2.0, 99.0, 100.0),
        "Helper identified the missing tool execution path and returned a concrete next step.",
        "missing tool execution path",
    );
}

#[test]
fn uses_delegation_on_hard_cap_replans() {
    safety_net_delegates(
        caps(99.0, 2.0, 6.0),
        "Helper mapped the hard-cap stall to a concrete delegated recovery path.",
        "hard-cap stall",
    );
}

const PROGRESS_FINGERPRINT: &str = "progress_assessment_stuck:clarification_internal_continue";

#[test]
fn keeps_stuck_assessments_internal_until_recovery_episodes_are_exhausted() {
    run(async {
        let deps = make_deps();
        let tracker = tracker(ControlLoopConfig {
            max_recovery_episodes: Some(5.0),
            ..caps(99.0, 99.0, 100.0)
        });
        tracker
            .borrow_mut()
            .mark_recovery_attempt(PROGRESS_FINGERPRINT);
        tracker.borrow_mut().increment_text_only_gate();
        let reviewer = reviewer_with(Ok(
            r#"{"verdict":"stuck","confidence":"high","directive":"Use a tool to create the file, read it, then delete it immediately."}"#,
        ));
        let mut params = base_params(tracker, &reviewer);
        params.available_tool_names = Some(Vec::new());

        let result = recover(params, &deps).await;

        assert_eq!(result.action, LoopRecoveryAction::Replan);
        assert!(has(
            &result.gate,
            "Required next action: Use a tool to create the file"
        ));
    });
}

/// The arbiter cases' parameters: a previous episode half an hour ago.
fn blocked_params(directive_reply: &str, with_edit: bool) -> LoopRecoveryParams {
    let tracker = tracker(ControlLoopConfig {
        max_recovery_episodes: Some(2.0),
        ..caps(99.0, 99.0, 100.0)
    });
    tracker
        .borrow_mut()
        .note_intervention(Some(sb_rt::date_now() - 30.0 * 60_000.0));
    tracker
        .borrow_mut()
        .mark_recovery_attempt(PROGRESS_FINGERPRINT);
    tracker.borrow_mut().increment_text_only_gate();
    let reviewer = reviewer_with(Ok(directive_reply));
    let mut base = base_params(tracker, &reviewer);
    base.available_tool_names = Some(Vec::new());
    base.max_recovery_episodes = Some(2.0);
    if with_edit {
        let now = sb_rt::date_now();
        base.state
            .step_results
            .push(step("file_edit", true, now - 20.0 * 60_000.0));
        for i in 0..6 {
            base.state.step_results.push(step(
                "file_read",
                true,
                sb_rt::date_now() - 60_000.0 + f64::from(i),
            ));
        }
    }
    base
}

fn mutations(tool: &str, success: bool, since: f64) -> usize {
    measured_progress_since(&[step(tool, success, 100.0)], since).mutations
}

#[test]
fn arbiter_a_block_with_an_edit_since_the_last_intervention_becomes_a_replan() {
    run(async {
        assert_eq!(
            measured_progress_since(&[step("file_edit", true, 100.0)], 50.0),
            MeasuredProgress {
                mutations: 1,
                tools: vec!["file_edit".to_owned()]
            }
        );
        assert_eq!(mutations("file_edit", true, 150.0), 0);
        assert_eq!(mutations("file_edit", false, 50.0), 0);
        assert_eq!(mutations("file_read", true, 50.0), 0);

        let reply =
            r#"{"verdict":"stuck","confidence":"high","directive":"Edit KilnTimer.cs next"}"#;
        let with_edit = recover(blocked_params(reply, true), &make_deps()).await;
        assert_eq!(with_edit.action, LoopRecoveryAction::Replan);
        assert!(has(
            &with_edit.gate,
            "[MEASURED PROGRESS] 1 successful edit(s)"
        ));
        assert!(has(
            &with_edit.gate,
            "Required next action: Edit KilnTimer.cs next"
        ));

        let no_edit = recover(blocked_params(reply, false), &make_deps()).await;
        assert_eq!(no_edit.action, LoopRecoveryAction::Blocked);
    });
}

#[test]
fn shell_exec_is_not_progress_the_unity_writers_are_a_same_ms_edit_counts() {
    assert_eq!(mutations("shell_exec", true, 50.0), 0);
    assert_eq!(mutations("unity_bind_sprite", true, 50.0), 1);
    assert_eq!(mutations("unity_generate_sprite", true, 50.0), 1);
    assert_eq!(mutations("file_edit", true, 100.0), 1);
}

#[test]
fn an_environmental_block_is_not_withdrawn_by_progress() {
    run(async {
        let reply = r#"{"verdict":"stuck","confidence":"high","directive":"Unity license unavailable; needs external activation"}"#;
        let result = recover(blocked_params(reply, true), &make_deps()).await;
        assert_eq!(result.action, LoopRecoveryAction::Blocked);
    });
}

/// A tracker that already saw this gate once and tried to recover from it.
fn seeded_params(
    kind: ControlLoopGateKind,
    reason: &str,
    gate: &str,
    reviewer: &Rc<Reviewer>,
) -> LoopRecoveryParams {
    let tracker = tracker(ControlLoopConfig {
        same_fingerprint_threshold: Some(1.0),
        ..caps(100.0, 99.0, 100.0)
    });
    let mut params = base_params(Rc::clone(&tracker), reviewer);
    params.available_tool_names = Some(Vec::new());
    params.progress_assessment_enabled = Some(false);
    params.daemon_mode = true;
    params.kind = kind;
    params.reason = Some(reason.into());
    params.gate = Some(gate.into());
    let seeded = tracker
        .borrow_mut()
        .record_gate(ControlLoopGateEvent {
            kind,
            reason: Some(reason.into()),
            gate: Some(gate.into()),
            iteration: 0.0,
        })
        .unwrap();
    let fingerprint = seeded.expect("a seeded trigger").fingerprint;
    tracker.borrow_mut().mark_recovery_attempt(&fingerprint);
    tracker.borrow_mut().increment_text_only_gate();
    params
}

#[test]
fn preserves_blocked_decisions_for_repeated_internal_review_loops_in_daemon_mode() {
    run(async {
        let reviewer = reviewer_with(Ok(PROGRESSING));
        let params = seeded_params(
            ControlLoopGateKind::ClarificationInternalContinue,
            "Clarification review kept the task internal.",
            "Keep working internally.",
            &reviewer,
        );
        let result = recover(params, &make_deps()).await;
        assert_eq!(result.action, LoopRecoveryAction::Blocked);
        assert!(has(&result.message, "Blocked checkpoint:"));
    });
}

#[test]
fn still_allows_daemon_mode_replan_overrides_for_reflection_continue_loops() {
    run(async {
        let reviewer = reviewer_with(Ok(PROGRESSING));
        let params = seeded_params(
            ControlLoopGateKind::ReflectionContinue,
            "Reflection requested continuation without tool execution.",
            "Please continue.",
            &reviewer,
        );
        let result = recover(params, &make_deps()).await;
        assert_eq!(result.action, LoopRecoveryAction::Replan);
        assert!(has(&result.gate, "[LOOP RECOVERY REQUIRED]"));
    });
}

#[test]
fn a_loop_review_that_cannot_be_reached_still_replans_and_says_so() {
    run(async {
        let reviewer = reviewer_with(Err("503 service unavailable"));
        let tracker = tracker(ControlLoopConfig {
            same_fingerprint_threshold: Some(1.0),
            ..caps(100.0, 99.0, 100.0)
        });
        tracker.borrow_mut().increment_text_only_gate();
        let mut params = base_params(tracker, &reviewer);
        params.available_tool_names = Some(Vec::new());
        params.progress_assessment_enabled = Some(false);
        params.kind = ControlLoopGateKind::VerifierContinue;

        let result = recover(params, &make_deps()).await;

        assert_eq!(result.action, LoopRecoveryAction::Replan);
        assert_eq!(result.review_unavailable, Some(true));
    });
}

fn guard() -> Rc<StradaConformanceGuard> {
    Rc::new(StradaConformanceGuard::new(
        None,
        ConformanceGuardOptions {
            enabled: Some(false),
            ..ConformanceGuardOptions::default()
        },
    ))
}

#[test]
fn visibility_review_keeps_multilingual_handoff_drafts_internal() {
    run(async {
        let mut deps = deps_with(answering("unused"));
        deps.visibility = Some((
            VisibilityReviewDecisionKind::InternalContinue,
            "The draft is a handoff that gives the next engineering step back to the user.",
            "Continue the repository audit internally and inspect the duplicate editor paths directly.",
        ));
        let deps = Rc::new(deps);

        let mut state = executing("Audit the duplicate editors");
        let mut listed = step("list_directory", true, sb_rt::date_now() - 200.0);
        listed.summary = "Listed Assets/Game/LevelEditor/Editor/Windows".into();
        state.step_results.push(listed);
        let mut strategy = strategy_of(&reviewer_with(Ok(PROGRESSING)));
        strategy.task = TaskClassification {
            r#type: TaskType::Analysis,
            complexity: TaskComplexity::Moderate,
            criticality: TaskCriticality::Medium,
        };

        let result = sb_rt::start(resolve_verifier_intervention(
            VerifierInterventionParams {
                chat_id: "chat-visibility-review".to_owned(),
                identity_key: "identity-1".to_owned(),
                execution_mode: ExecutionMode::Background,
                prompt: "Projeyi audit et ve duplicate level editorleri bularak ilerle.".into(),
                state,
                draft: Some("Yaklaşımım netleşti. İstersen bir sonraki adımda bunu plan olmaktan çıkarıp direkt repo üzerinde audit’e başlayayım: önce duplicate level editor’leri bulayım, sonra mevcut 100 level’ın ne kadar bozuk olduğunu ölçeyim.".into()),
                self_verification: Rc::new(RefCell::new(SelfVerification::new())),
                strada_conformance: guard(),
                strategy,
                task_started_at_ms: sb_rt::date_now() - 1000.0,
                available_tool_names: Some(
                    ["list_directory", "file_read", "search"]
                        .map(str::to_owned)
                        .to_vec(),
                ),
                usage_handler: None,
            },
            Rc::clone(&deps) as Rc<dyn InterventionDeps>,
        ))
        .await
        .unwrap();

        assert_eq!(deps.visibility_calls.get(), 1);
        assert_eq!(result.kind, VerifierInterventionKind::Continue);
        assert!(has(&result.gate, "[VISIBILITY REVIEW REQUIRED]"));
    });
}

#[test]
fn parks_the_plan_review_for_the_identity_that_asked_for_the_plan() {
    run(async {
        let deps = make_deps();
        let decision = sb_rt::start(resolve_visible_draft_decision(
            VisibleDraftParams {
                chat_id: "chat-1".to_owned(),
                identity_key: "identity-alice".to_owned(),
                prompt: "show me your plan before you proceed".into(),
                draft: "## Plan\n1. First, read the files\n2. Then apply the change".into(),
                agent_state: executing("show me your plan"),
                strategy: strategy_of(&reviewer_with(Ok(PROGRESSING))),
                system_prompt: "test".into(),
                self_verification: Rc::new(RefCell::new(SelfVerification::new())),
                task_started_at_ms: sb_rt::date_now(),
                available_tool_names: Vec::new(),
                terminal_failure_reported: false,
                usage_handler: None,
            },
            Rc::clone(&deps) as Rc<dyn InterventionDeps>,
        ))
        .await
        .unwrap();

        assert_eq!(decision.kind.as_str(), "plan_review");
        let reviews = deps.plan_reviews.borrow();
        assert_eq!(reviews.len(), 1);
        let (chat_id, _reason, plan, requested_by) = &reviews[0];
        assert_eq!(chat_id, "chat-1");
        assert!(plan.contains("## Plan"));
        assert_eq!(requested_by, "identity-alice");
    });
}

// ---------------------------------------------------------------------------
// The parent-run file: what the end-turn route hands the recovery delegate. The
// delegate itself (manager, its orchestrator, metrics) is a later unit; here it
// is `execute_tool_calls`.
// ---------------------------------------------------------------------------

/// The calling run. The recovery reads only its signal.
struct Parent(Rc<AbortController>);

#[async_trait::async_trait(?Send)]
impl ParentRun for Parent {
    fn signal(&self) -> AbortSignal {
        self.0.signal().clone()
    }

    fn budget(&self) -> Rc<dyn Budget> {
        unimplemented!("the delegation manager's side")
    }

    fn clock_view(&self) -> Rc<dyn RunClockView> {
        unimplemented!("the delegation manager's side")
    }

    fn metric_id(&self) -> Option<String> {
        Some("parent-metric".to_owned())
    }

    fn instinct_user_id(&self) -> Option<String> {
        None
    }
}

/// Answers end turns in text until loop recovery calls its delegate, at most twelve times.
async fn end_turns_until_delegated(parent: Rc<dyn ParentRun>, deps: Rc<Deps>) {
    let prompt: JsString = "Check the north anemometer.".into();
    let reviewer = reviewer_with(Ok("{}"));
    let strategy = Rc::new(strategy_of(&reviewer));
    let journal = Rc::new(RefCell::new(ExecutionJournal::new(&prompt)));
    let verification = Rc::new(RefCell::new(SelfVerification::new()));
    // An edit nothing verified: the end-turn gates refuse each text answer.
    let input: Object = [("path", Value::from("Station.cs"))].into_iter().collect();
    verification
        .borrow_mut()
        .track(
            "file_write",
            &input,
            &ToolResult {
                tool_call_id: "w".to_owned().into(),
                content: "ok".into(),
                is_error: Some(false),
                metadata: None,
            },
        )
        .unwrap();
    let session: SessionRef = Rc::new(RefCell::new(Session::default()));
    let control = tracker(ControlLoopConfig::default());
    let conformance = guard();
    let mut state = executing("Check the north anemometer.");
    state
        .step_results
        .push(step("anemometer_read", false, sb_rt::date_now()));

    for _ in 0..12 {
        let core = HandlerCore {
            chat_id: "parent-chat".to_owned(),
            identity_key: "user-1".to_owned(),
            prompt: prompt.clone(),
            response_text: Some("The north anemometer reads 12 knots.".into()),
            response_usage: None,
            execution_strategy: Rc::clone(&strategy),
            execution_journal: Rc::clone(&journal),
            self_verification: Rc::clone(&verification),
            strada_conformance: Rc::clone(&conformance),
            task_started_at_ms: sb_rt::date_now(),
            current_tool_names: vec!["delegate_code_review".to_owned()],
            current_assignment: strategy.executor.clone(),
            intervention_deps: Rc::clone(&deps) as Rc<dyn InterventionDeps>,
            session: Rc::clone(&session),
            record_phase_outcome: Rc::new(|_| Ok(())),
            build_phase_outcome_telemetry: Rc::new(|_| Ok(None)),
            usage_handler: None,
            parent_run: Some(Rc::clone(&parent)),
        };
        let bg = BgHandlerContext {
            progress_assessment_enabled: Some(false),
            control_loop_tracker: Rc::clone(&control),
            worker_collector: None,
            progress_title: "Title".into(),
            progress_language: ProgressLanguage::En,
            iteration: state.iteration,
            workspace_lease: None,
            system_prompt: "SYSTEM".into(),
            emit_progress: Rc::new(|_: TaskProgressUpdate| Ok(())),
            build_structured_progress_signal: Rc::new(|_, _, signal, _| Ok(signal)),
            get_clarification_context: Rc::new(|| Ok(clarification_context())),
            format_boundary_visible_text: Rc::new(|d| Ok(d.visible_text.clone())),
            append_visible_assistant_message: Rc::new(|_, _| Ok(())),
            synthesize_user_facing_response: Rc::new(|p: SynthesisParams| {
                Box::pin(async move { Ok(p.draft) })
            }),
            persist_session_to_memory: Rc::new(|_, _, _| Box::pin(async { Ok(()) })),
            get_visible_transcript: Rc::new(|s| Ok(s.borrow().messages.clone())),
        };
        let action = sb_rt::start(handle_bg_end_turn(
            state.clone(),
            BgEndTurnContext {
                core,
                bg,
                task_classification: None,
                daemon_mode: Some(false),
            },
        ))
        .await;
        if deps.execute_calls.get() > 0 {
            return;
        }
        match action {
            Ok(LoopAction::Continue { new_state }) => {
                state = new_state;
                state.phase = AgentPhase::Executing;
            }
            _ => panic!("the run ended before loop recovery delegated"),
        }
    }
}

/// What each `executeToolCalls` was handed.
type Handed = Rc<RefCell<Vec<(Vec<ToolCall>, ToolExecutionOptions)>>>;

#[test]
fn the_recovery_delegate_is_handed_the_run_that_looped() {
    run(async {
        let parent: Rc<dyn ParentRun> = Rc::new(Parent(Rc::new(AbortController::new())));
        let seen: Handed = Rc::default();
        let sink = Rc::clone(&seen);
        let answer = answering("north: 12 knots");
        let deps = Rc::new(deps_with(Rc::new(move |calls, options| {
            sink.borrow_mut().push((calls.clone(), options.clone()));
            answer(calls, options)
        })));

        end_turns_until_delegated(Rc::clone(&parent), Rc::clone(&deps)).await;

        assert_eq!(deps.execute_calls.get(), 1, "loop recovery never delegated");
        let phases = deps.gate_phases.borrow();
        assert!(!phases.is_empty());
        assert!(phases.iter().all(|p| *p == AgentPhase::Executing));
        let seen = seen.borrow();
        let (calls, options) = &seen[0];
        assert_eq!(calls[0].name, "delegate_code_review");
        let task = calls[0].input.get("task").and_then(Value::as_str).unwrap();
        assert!(
            task.to_string_lossy()
                .starts_with("Review the touched files")
        );
        let handed = options.parent_run.as_ref().expect("the run's scope");
        assert!(Rc::ptr_eq(handed, &parent));
        assert_eq!(handed.metric_id().as_deref(), Some("parent-metric"));
    });
}

#[test]
fn cancelling_the_run_aborts_the_recovery_delegate_it_is_waiting_on() {
    run(async {
        let cancel = Rc::new(AbortController::new());
        let parent: Rc<dyn ParentRun> = Rc::new(Parent(Rc::clone(&cancel)));
        let held: Rc<RefCell<Option<AbortSignal>>> = Rc::default();
        let slot = Rc::clone(&held);
        // A delegate that answers only when the signal it was handed aborts.
        let deps = Rc::new(deps_with(Rc::new(move |_, options| {
            let signal = options.signal.clone().expect("the delegate got no signal");
            *slot.borrow_mut() = Some(signal.clone());
            Box::pin(async move {
                let pending = std::future::pending::<()>();
                assert!(sb_rt::abortable(pending, &signal).await.is_err());
                Err(AppError::new("Request aborted"))
            })
        })));

        let looping = sb_rt::start(end_turns_until_delegated(parent, Rc::clone(&deps)));
        for _ in 0..1_000 {
            if held.borrow().is_some() {
                break;
            }
            sb_rt::yield_now().await;
        }
        let signal = held
            .borrow()
            .clone()
            .expect("loop recovery never delegated");
        assert!(!signal.aborted());
        cancel.abort(AbortReason::Aborted);
        looping.await;

        assert!(signal.aborted());
        assert_eq!(deps.execute_calls.get(), 1);
        let phases = deps.gate_phases.borrow();
        assert!(!phases.is_empty());
        assert!(phases.iter().all(|p| *p == AgentPhase::Executing));
    });
}

/// A reviewer behind a chain: another member answers than the one assigned.
struct Chain;

#[async_trait::async_trait(?Send)]
impl IAIProvider for Chain {
    fn name(&self) -> String {
        "opencode".to_owned()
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
        Ok(ProviderResponse {
            text: "{}".into(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: None,
            served_by: Some(ProviderServedBy {
                provider: "claude".to_owned(),
                model: Some("claude-sonnet-5".to_owned()),
            }),
            meta: None,
            auxiliary_usage: None,
        })
    }
}

/// `auxiliary-usage.test.ts`: the loop-recovery case of "the auxiliary callers say which model
/// answered".
#[test]
fn loop_recovery_review_bills_the_chain_member_that_served() {
    run(async {
        let deps = make_deps();
        let mut strategy = strategy_of(&reviewer_with(Ok("{}")));
        strategy.reviewer.provider = Rc::new(Chain);
        strategy.reviewer.provider_name = "opencode".to_owned();
        strategy.reviewer.model_id = Some("grok-code-free".to_owned());
        resolve_loop_recovery_review(
            LoopRecoveryReviewParams {
                chat_id: "c".to_owned(),
                identity_key: "i".to_owned(),
                brief: sb_verify::agents::autonomy::loop_recovery_review::LoopRecoveryBrief {
                    fingerprint: "loop".into(),
                    latest_reason: None,
                    verifier_summary: None,
                    required_actions: Vec::new(),
                    recent_tool_summaries: Vec::new(),
                    touched_files: Vec::new(),
                    recent_user_facing_progress: Vec::new(),
                    recovery_episode: 1.0,
                    available_delegations: Vec::new(),
                },
                strategy,
                usage_handler: None,
                daemon_mode: false,
                max_recovery_episodes: None,
            },
            Rc::clone(&deps) as Rc<dyn InterventionDeps>,
        )
        .await
        .unwrap();
        assert_eq!(
            *deps.billed.borrow(),
            [("claude".to_owned(), Some("claude-sonnet-5".to_owned()))]
        );
    });
}
