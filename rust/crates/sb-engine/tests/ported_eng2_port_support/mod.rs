//! What stands in for the `vi.mock`s of the reflection cases, and the port's shell.

pub mod world;

use std::cell::RefCell;
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::{
    EscalationPolicy, InteractionConfig, InteractionMode,
};
use sb_contracts::agent_core::routing::routing_types::*;
use sb_contracts::agents::agent_state::{AgentPhase, AgentState, create_initial_state};
use sb_contracts::agents::providers::provider_core_interface::*;
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::{AppError, LocalFuture};
use sb_engine::agent_core::engine::engine_deps::EngineRunContext;
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_log::LogEntry;
use sb_session::agents::orchestrator_session_manager::SessionManager;
use sb_turn::agents::orchestrator_clarification::{
    ClarificationContext, ClarificationIntervention, ClarificationKind,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::*;
use sb_turn::agents::orchestrator_intervention_pipeline::{
    VerifierIntervention, VerifierInterventionKind,
};
use sb_turn::agents::orchestrator_supervisor_routing::{
    SupervisorAssignment, SupervisorExecutionStrategy, SupervisorRole,
};
use sb_verify::agents::autonomy::completion_review::CompletionReviewEvidence;
use sb_verify::agents::autonomy::control_loop_tracker::{ControlLoopConfig, ControlLoopTracker};
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::verifier_pipeline::{
    VerifierPipelineDecision, VerifierPipelineEvidence, VerifierPipelineResult,
};
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};

use crate::common_eng2::deps::{MockDeps, NoProviders};
use crate::common_eng2::{provider, run_context};

pub fn start_logger() {
    let path = std::env::temp_dir().join("eng2-ported-port.log");
    let _ = sb_log::create_logger("error", &path.to_string_lossy());
}

fn task() -> TaskClassification {
    TaskClassification {
        r#type: TaskType::CodeGeneration,
        complexity: TaskComplexity::Moderate,
        criticality: TaskCriticality::Medium,
    }
}

fn assignment(role: SupervisorRole) -> SupervisorAssignment {
    SupervisorAssignment {
        role,
        provider_name: "p".to_owned(),
        model_id: Some("m".to_owned()),
        served_by: None,
        provider: provider("p"),
        substitution: None,
        reason: "because".to_owned(),
        trace_source: None,
        assignment_version: None,
        catalog_version: None,
    }
}

pub fn strategy() -> SupervisorExecutionStrategy {
    SupervisorExecutionStrategy {
        task: task(),
        planner: assignment(SupervisorRole::Planner),
        executor: assignment(SupervisorRole::Executor),
        reviewer: assignment(SupervisorRole::Reviewer),
        synthesizer: assignment(SupervisorRole::Synthesizer),
        uses_multiple_providers: false,
        provider_pinned: false,
    }
}

/// A run context holding what every step sets before a dispatch.
pub fn dispatch_context() -> EngineRunContext {
    let mut ctx = run_context();
    ctx.system_prompt = RefCell::new("s".into());
    ctx.execution_strategy = RefCell::new(Some(strategy()));
    ctx.last_assignment = RefCell::new(Some(assignment(SupervisorRole::Executor)));
    ctx.control_loop_tracker = Some(Rc::new(RefCell::new(ControlLoopTracker::new(
        ControlLoopConfig::default(),
    ))));
    ctx
}

/// The intervention deps of a handler whose interventions are all hooked.
struct Inert;

impl InterventionDeps for Inert {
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
        unreachable!("hooked")
    }
    fn classify_task(&self, _prompt: &JsString) -> Result<TaskClassification, AppError> {
        Ok(task())
    }
    fn build_supervisor_role_prompt(
        &self,
        _strategy: &SupervisorExecutionStrategy,
        _assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        unreachable!("hooked")
    }
    fn system_prompt(&self) -> JsString {
        "s".into()
    }
    fn project_path(&self) -> Option<String> {
        None
    }
    fn clarification_context(&self) -> ClarificationContext {
        clarification_context(Vec::new())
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
        unreachable!("hooked")
    }
    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        draft.clone()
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
        _params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        unreachable!("the handlers synthesize through their own context")
    }
    fn run_visibility_review(
        &self,
        _params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        unreachable!("hooked")
    }
    fn execute_tool_calls(
        &self,
        _chat_id: String,
        _tool_calls: Vec<ToolCall>,
        _options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        unreachable!("no tool runs")
    }
    fn phase_refuses(&self, _tool_name: &str, _phase: AgentPhase) -> bool {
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

pub fn clarification_context(tools: Vec<(&str, Option<bool>)>) -> ClarificationContext {
    ClarificationContext {
        interaction_config: InteractionConfig {
            mode: InteractionMode::SilentFirst,
            heartbeat_after_ms: 1000.0,
            heartbeat_interval_ms: 1000.0,
            escalation_policy: EscalationPolicy::HardBlockersOnly,
        },
        tool_metadata_by_name: Rc::new(
            tools
                .into_iter()
                .map(|(name, read_only)| (name.to_owned(), read_only))
                .collect(),
        ),
    }
}

/// The reflection deps of a case; synthesis answers `synthesized`.
pub fn reflection_deps(manager: Rc<SessionManager>, synthesized: &'static str) -> MockDeps {
    MockDeps {
        session_manager: manager,
        router: None,
        provider_manager: Rc::new(NoProviders),
        classify: Rc::new(|_| task()),
        system_prompt: "s".into(),
        progress_assessment: false,
        task_manager: None,
        dm: None,
        task_context: None,
        require_plan_review: Rc::new(|_, _, _, _| unreachable!("no plan is reviewed")),
        intervention: Rc::new(|_| Ok(Rc::new(Inert) as Rc<dyn InterventionDeps>)),
        signal: Rc::new(|_, _, signal, _| Ok(signal)),
        clarification: Rc::new(|| Ok(clarification_context(Vec::new()))),
        synthesize: Rc::new(move |_| Box::pin(std::future::ready(Ok(synthesized.into())))),
        proactive: Rc::new(|o| Box::pin(std::future::ready(Ok(o.agent_state)))),
        reactive: Rc::new(|_| Box::pin(std::future::ready(Ok(())))),
        chat_work: Rc::new(|| Err(AppError::new("no chat work"))),
    }
}

pub fn state_in(prompt: &str, phase: AgentPhase) -> AgentState {
    let mut state = create_initial_state(prompt.into());
    state.phase = phase;
    state
}

pub fn clarification(kind: ClarificationKind, text: Option<&str>) -> ClarificationIntervention {
    let mut out = ClarificationIntervention::of(kind);
    match kind {
        ClarificationKind::Continue => out.gate = text.map(JsString::from),
        _ => out.message = text.map(JsString::from),
    }
    out
}

pub fn verifier(kind: VerifierInterventionKind, gate: Option<&str>) -> VerifierIntervention {
    let decision = match kind {
        VerifierInterventionKind::Approve => VerifierPipelineDecision::Approve,
        VerifierInterventionKind::Continue => VerifierPipelineDecision::Continue,
        VerifierInterventionKind::Replan => VerifierPipelineDecision::Replan,
    };
    let evidence = VerifierPipelineEvidence {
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
        task: task().into(),
        has_terminal_failure_report: false,
        conformance_required: false,
        consecutive_same_errors: 0,
        repeated_error_signature: None,
        verification_tooling: None,
        unverifiable_decision: None,
    };
    VerifierIntervention {
        kind,
        gate: gate.map(JsString::from),
        result: VerifierPipelineResult {
            decision,
            gate: gate.map(JsString::from),
            summary: "ok".into(),
            checks: Vec::new(),
            evidence,
            review_decision: None,
            stage_results: None,
        },
        summary: "ok".into(),
    }
}

pub fn boundary(
    kind: InteractionBoundaryDecisionKind,
    visible: Option<&str>,
) -> InteractionBoundaryDecision {
    InteractionBoundaryDecision {
        kind,
        reason: "r".to_owned(),
        visible_text: visible.map(JsString::from),
        gate: None,
    }
}
