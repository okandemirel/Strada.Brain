//! The contexts the reflection and end-turn handlers are handed.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::LocalFuture;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::traits::ParentRun;
use sb_js::JsString;
use sb_session::agents::message::Message;
use sb_session::agents::orchestrator_session_manager::SessionRef;
use sb_turn::agents::orchestrator_end_turn_handler::{BgEndTurnContext, InteractiveEndTurnContext};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ExecutionTraceRecord, InterventionDeps, PhaseOutcomeCallParams, PhaseTelemetryRequest,
    RuntimeArtifactEvaluation, SynthesisParams, ToolExecutionOptions, UsageHandler,
    VisibilityReviewParams, VisibilityReviewResult,
};
use sb_turn::agents::orchestrator_phase_telemetry::{
    PhaseTelemetryParams, build_phase_outcome_telemetry,
};
use sb_turn::agents::orchestrator_reflection_handler::types::{
    BgHandlerContext, BgReflectionContext, HandlerCore, InteractiveHandlerContext,
};
use sb_verify::agents::autonomy::strada_conformance::conformance_project_path;
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::{ToolsRoot, ToolsRootSource};

use crate::agent_core::engine::accounting::{RecordPhaseOutcomeParams, record_phase_outcome};
use crate::agent_core::engine::engine_deps::EngineRunContext;
use crate::agent_core::engine::reflection::ReflectionDeps;
use crate::error::{js_error, session_error};

/// `withToolsRoot(buildInterventionDeps(..), lease)`: the same deps, told where the run's tools
/// write.
struct ToolsRootedDeps {
    inner: Rc<dyn InterventionDeps>,
    root: ToolsRoot,
}

fn with_tools_root(
    deps: Rc<dyn InterventionDeps>,
    lease_path: Option<&str>,
) -> Rc<dyn InterventionDeps> {
    let source = if lease_path.is_some() {
        ToolsRootSource::Lease
    } else {
        ToolsRootSource::ProjectRoot
    };
    let project = deps.project_path();
    match conformance_project_path(lease_path, project.as_deref()).map(str::to_owned) {
        Some(path) => Rc::new(ToolsRootedDeps {
            inner: deps,
            root: ToolsRoot { path, source },
        }),
        None => deps,
    }
}

impl InterventionDeps for ToolsRootedDeps {
    fn tools_root(&self) -> Option<ToolsRoot> {
        Some(self.root.clone())
    }
    fn get_reviewer_assignment(
        &self,
        identity_key: &str,
        strategy: Option<
            &sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy,
        >,
    ) -> Result<
        sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment,
        AppError,
    > {
        self.inner.get_reviewer_assignment(identity_key, strategy)
    }
    fn classify_task(
        &self,
        prompt: &JsString,
    ) -> Result<sb_contracts::agent_core::routing::routing_types::TaskClassification, AppError>
    {
        self.inner.classify_task(prompt)
    }
    fn build_supervisor_role_prompt(
        &self,
        strategy: &sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy,
        assignment: &sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        self.inner
            .build_supervisor_role_prompt(strategy, assignment)
    }
    fn system_prompt(&self) -> JsString {
        self.inner.system_prompt()
    }
    fn project_path(&self) -> Option<String> {
        self.inner.project_path()
    }
    fn clarification_context(
        &self,
    ) -> sb_turn::agents::orchestrator_clarification::ClarificationContext {
        self.inner.clarification_context()
    }
    fn strip_internal_decision_markers(&self, text: &JsString) -> JsString {
        self.inner.strip_internal_decision_markers(text)
    }
    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        self.inner
            .require_plan_review(chat_id, reason, plan_text, requested_by)
    }
    fn is_autonomous_active(&self, chat_id: &str) -> Result<bool, AppError> {
        self.inner.is_autonomous_active(chat_id)
    }
    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        self.inner.format_plan_review_message(draft)
    }
    fn record_execution_trace(&self, record: &ExecutionTraceRecord<'_>) -> Result<(), AppError> {
        self.inner.record_execution_trace(record)
    }
    fn record_auxiliary_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.inner
            .record_auxiliary_usage(provider_name, usage, handler, model_id)
    }
    fn record_phase_outcome(&self, params: &PhaseOutcomeCallParams<'_>) -> Result<(), AppError> {
        self.inner.record_phase_outcome(params)
    }
    fn build_phase_outcome_telemetry(
        &self,
        params: &PhaseTelemetryRequest<'_>,
    ) -> Result<
        Option<sb_contracts::agent_core::routing::routing_types::PhaseOutcomeTelemetry>,
        AppError,
    > {
        self.inner.build_phase_outcome_telemetry(params)
    }
    fn record_runtime_artifact_evaluation(
        &self,
        params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError> {
        self.inner.record_runtime_artifact_evaluation(params)
    }
    fn get_task_run_id(&self) -> Option<String> {
        self.inner.get_task_run_id()
    }
    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        self.inner.synthesize_user_facing_response(params)
    }
    fn run_visibility_review(
        &self,
        params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        self.inner.run_visibility_review(params)
    }
    fn execute_tool_calls(
        &self,
        chat_id: String,
        tool_calls: Vec<sb_contracts::agents::providers::provider_core_interface::ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<
        'static,
        Result<Vec<sb_contracts::agents::providers::provider_core_interface::ToolResult>, AppError>,
    > {
        self.inner.execute_tool_calls(chat_id, tool_calls, options)
    }
    fn phase_refuses(
        &self,
        tool_name: &str,
        phase: sb_contracts::agents::agent_state::AgentPhase,
    ) -> bool {
        self.inner.phase_refuses(tool_name, phase)
    }
    fn get_log_ring_buffer(&self) -> Vec<sb_log::LogEntry> {
        self.inner.get_log_ring_buffer()
    }
    fn random_uuid(&self) -> String {
        self.inner.random_uuid()
    }
    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: sb_contracts::tasks::types::TaskProgressSignal,
        language: Option<sb_goals::tasks::progress_signals::ProgressLanguage>,
    ) -> Result<sb_contracts::tasks::types::TaskProgressSignal, AppError> {
        self.inner
            .build_structured_progress_signal(prompt, title, signal, language)
    }
}

pub fn build_reflection_core_context(
    deps: &Rc<dyn ReflectionDeps>,
    run_ctx: &Rc<EngineRunContext>,
    response_text: Option<JsString>,
    parent_run: Option<Rc<dyn ParentRun>>,
) -> Result<HandlerCore, AppError> {
    let strategy = run_ctx
        .execution_strategy
        .borrow()
        .clone()
        .ok_or_else(|| missing("executionStrategy"))?;
    let current_tool_names = run_ctx.last_tool_names.borrow().clone();
    let assignment = run_ctx
        .last_assignment
        .borrow()
        .clone()
        .ok_or_else(|| missing("currentAssignment"))?;
    let ctx = Rc::clone(run_ctx);
    let intervention =
        deps.build_intervention_deps(Rc::new(move || ctx.system_prompt.borrow().clone()))?;
    let lease = run_ctx.workspace_lease.as_ref().map(|lease| lease.path());
    let recorder = Rc::clone(deps);
    Ok(HandlerCore {
        chat_id: run_ctx.chat_id.clone(),
        identity_key: run_ctx.identity_key.clone(),
        prompt: run_ctx.request_text.clone(),
        response_text,
        // The spine carries no per-step usage into the dispatch.
        response_usage: Some(TokenUsage {
            input_tokens: 0.0,
            output_tokens: 0.0,
            total_tokens: 0.0,
            ..TokenUsage::default()
        }),
        execution_strategy: Rc::new(strategy),
        execution_journal: Rc::clone(&run_ctx.execution_journal),
        self_verification: Rc::clone(&run_ctx.self_verification),
        strada_conformance: Rc::clone(&run_ctx.strada_conformance),
        task_started_at_ms: run_ctx.task_started_at_ms,
        current_tool_names,
        current_assignment: assignment,
        intervention_deps: with_tools_root(intervention, lease.as_deref()),
        session: run_ctx.session.clone(),
        record_phase_outcome: Rc::new(move |p| {
            record_phase_outcome(
                recorder.as_ref(),
                &RecordPhaseOutcomeParams {
                    chat_id: Some(p.chat_id),
                    identity_key: p.identity_key,
                    assignment: p.assignment,
                    phase: p.phase,
                    status: p.status,
                    task: p.task,
                    source: None,
                    reason: p.reason,
                    telemetry: p.telemetry,
                    task_run_id: None,
                    awaits_owner: p.awaits_owner,
                },
            )
        }),
        build_phase_outcome_telemetry: Rc::new(|p| {
            Ok(build_phase_outcome_telemetry(PhaseTelemetryParams {
                state: p.state,
                usage: p.usage,
                verifier_decision: p.verifier_decision,
                failure_reason: p.failure_reason,
                project_world_fingerprint: None,
            }))
        }),
        usage_handler: run_ctx.on_usage.clone(),
        parent_run,
    })
}

/// A value the original reads without checking and every step sets before a dispatch.
fn missing(name: &str) -> AppError {
    js_error(sb_js::JsError {
        kind: sb_js::ErrorKind::TypeError,
        message: format!("Cannot read properties of undefined (reading '{name}')"),
    })
}

fn bg_context(
    deps: &Rc<dyn ReflectionDeps>,
    run_ctx: &Rc<EngineRunContext>,
    iteration: f64,
) -> Result<BgHandlerContext, AppError> {
    let tracker = run_ctx
        .control_loop_tracker
        .clone()
        .ok_or_else(|| missing("controlLoopTracker"))?;
    let signal = Rc::clone(deps);
    let clarification = Rc::clone(deps);
    let formatter = Rc::clone(deps);
    let appender = Rc::clone(deps);
    let synthesizer = Rc::clone(deps);
    let persister = Rc::clone(deps);
    let transcript = Rc::clone(deps);
    let owner = run_ctx.memory_owner_id.clone();
    Ok(BgHandlerContext {
        progress_assessment_enabled: Some(deps.progress_assessment_enabled()),
        control_loop_tracker: tracker,
        worker_collector: run_ctx.worker_collector.clone(),
        progress_title: run_ctx.progress_title.clone(),
        progress_language: run_ctx.progress_language,
        iteration,
        // Loop recovery's delegate works in the run's lease, not the project root.
        workspace_lease: run_ctx.workspace_lease.clone(),
        system_prompt: run_ctx.system_prompt.borrow().clone(),
        emit_progress: Rc::clone(&run_ctx.emit_progress),
        build_structured_progress_signal: Rc::new(move |p, t, s, l| {
            signal.build_structured_progress_signal(p, t, s, l)
        }),
        get_clarification_context: Rc::new(move || clarification.get_clarification_context()),
        format_boundary_visible_text: Rc::new(move |b| {
            Ok(formatter.session_manager().format_boundary_visible_text(b))
        }),
        append_visible_assistant_message: Rc::new(move |s: &SessionRef, t: &JsString| {
            appender
                .session_manager()
                .append_visible_assistant_message(s, t);
            Ok(())
        }),
        synthesize_user_facing_response: Rc::new(move |p| {
            synthesizer.synthesize_user_facing_response(p)
        }),
        persist_session_to_memory: Rc::new(
            move |chat_id: String, messages: Vec<Message>, force| {
                let write = persister.session_manager().persist_session_to_memory(
                    &chat_id,
                    &messages,
                    force,
                    None,
                    Some(owner.clone()),
                );
                // The original hands the write's own promise to the handler: one already
                // settled costs that await and no more.
                match write {
                    Ok(write) => match write.peek() {
                        Some(done) => Box::pin(std::future::ready(done.map_err(session_error))),
                        None => Box::pin(async move { write.await.map_err(session_error) }),
                    },
                    Err(error) => Box::pin(std::future::ready(Err(session_error(error)))),
                }
            },
        ),
        get_visible_transcript: Rc::new(move |s| {
            Ok(transcript.session_manager().get_visible_transcript(s))
        }),
    })
}

fn interactive_context(
    deps: &Rc<dyn ReflectionDeps>,
    run_ctx: &EngineRunContext,
) -> InteractiveHandlerContext {
    InteractiveHandlerContext {
        system_prompt: run_ctx.system_prompt.borrow().clone(),
        progress_assessment_enabled: Some(deps.progress_assessment_enabled()),
        control_loop_tracker: run_ctx.control_loop_tracker.clone(),
    }
}

pub fn build_bg_reflection_context(
    deps: &Rc<dyn ReflectionDeps>,
    core: HandlerCore,
    run_ctx: &Rc<EngineRunContext>,
    iteration: f64,
) -> Result<BgReflectionContext, AppError> {
    Ok(BgReflectionContext {
        core,
        bg: bg_context(deps, run_ctx, iteration)?,
    })
}

pub fn build_bg_end_turn_context(
    deps: &Rc<dyn ReflectionDeps>,
    core: HandlerCore,
    run_ctx: &Rc<EngineRunContext>,
    iteration: f64,
) -> Result<BgEndTurnContext, AppError> {
    let task_classification = deps
        .task_classifier()
        .classify(&core.prompt.to_string_lossy());
    Ok(BgEndTurnContext {
        core,
        bg: bg_context(deps, run_ctx, iteration)?,
        task_classification: Some(task_classification),
        daemon_mode: Some(true),
    })
}

pub fn build_interactive_end_turn_context(
    deps: &Rc<dyn ReflectionDeps>,
    core: HandlerCore,
    run_ctx: &EngineRunContext,
) -> InteractiveEndTurnContext {
    InteractiveEndTurnContext {
        core,
        interactive: interactive_context(deps, run_ctx),
        default_language: deps.default_language(),
        profile_language: run_ctx.profile_language.clone(),
    }
}

pub(super) fn interactive_reflection_context(
    deps: &Rc<dyn ReflectionDeps>,
    run_ctx: &EngineRunContext,
) -> InteractiveHandlerContext {
    interactive_context(deps, run_ctx)
}
