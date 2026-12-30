//! Clarification and review dependencies, the dependency install prompts and the post-setup
//! bootstrap.

use std::collections::HashMap;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTraceSource, PhaseOutcomeTelemetry, TaskClassification,
};
use sb_contracts::agents::agent_state::{AgentPhase, AgentState};
use sb_contracts::agents::providers::provider_core_interface::{TokenUsage, ToolCall, ToolResult};
use sb_contracts::tasks::types::TaskProgressSignal;
use sb_contracts::{AppError, LocalFuture};
use sb_goals::tasks::progress_signals::ProgressLanguage;
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::jsre::RegExp;
use sb_log::LogEntry;
use sb_rt::{date_now, start};
use sb_security::security::dm_policy::AutonomousPreferences;
use sb_session::agents::orchestrator_session_manager::format_plan_review_message;
use sb_turn::agents::orchestrator_clarification::{
    ClarificationContext, ClarificationIntervention, resolve_ask_user_clarification_intervention,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::{
    ExecutionTraceRecord, InterventionDeps, PhaseOutcomeCallParams, PhaseTelemetryRequest,
    RuntimeArtifactEvaluation, SynthesisParams, ToolExecutionOptions, UsageHandler,
    VisibilityReviewParams, VisibilityReviewResult,
};
use sb_turn::agents::orchestrator_intervention_pipeline::review::clarification::{
    ClarificationReviewParams, review_clarification,
};
use sb_turn::agents::orchestrator_phase_telemetry::{
    PhaseTelemetryParams, build_phase_outcome_telemetry,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::{
    SupervisorAssignment, SupervisorExecutionStrategy,
};
use sb_turn::agents::providers::selection::clarification_review_assignment::clarification_review_assignment;
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;
use sb_values::common::setup_contract::{PostSetupBootstrap, PostSetupBootstrapContext};
use sb_verify::agents::autonomy::verifier_pipeline_unverifiable::ToolsRoot;

use super::Orchestrator;
use super::engine_bridge::{OutcomeParams, TraceParams};
use crate::error::AgentError;

/// Whether a reply agrees to an install prompt.
pub fn is_install_consent(text: &JsString) -> Result<bool, AgentError> {
    let pattern = RegExp::new(
        JsString::from(r"^\s*(?:evet|yes|kur)(?![\p{L}\p{N}_])").units(),
        "iu",
    )?;
    Ok(pattern.clone().try_test(text.units())?)
}

/// The key of an install prompt: the chat and the person asked.
pub(crate) fn setup_prompt_key(chat_id: &str, user_id: &str) -> String {
    format!("{chat_id}\0{user_id}")
}

/// What `resolveAskUserClarificationIntervention` is given.
pub struct AskUserClarification {
    pub chat_id: String,
    pub identity_key: String,
    pub tool_call: ToolCall,
    pub prompt: JsString,
    pub state: AgentState,
    pub strategy: Option<SupervisorExecutionStrategy>,
    pub touched_files: Option<Vec<String>>,
    pub usage_handler: Option<UsageHandler>,
}

/// The pipeline names a phase and a source by their texts.
fn execution_phase(text: &str) -> Result<ExecutionPhase, AppError> {
    ExecutionPhase::parse(text).ok_or_else(|| AppError::new(format!("unknown phase {text}")))
}

fn trace_source(text: &str) -> Result<ExecutionTraceSource, AppError> {
    ExecutionTraceSource::parse(text)
        .ok_or_else(|| AppError::new(format!("unknown trace source {text}")))
}

struct Intervention {
    orchestrator: Rc<Orchestrator>,
    /// The live system prompt of a loop; the base prompt where none is given.
    system_prompt: Option<Rc<dyn Fn() -> JsString>>,
    clarification: ClarificationContext,
}

impl InterventionDeps for Intervention {
    fn tools_root(&self) -> Option<ToolsRoot> {
        None
    }

    fn get_reviewer_assignment(
        &self,
        identity_key: &str,
        strategy: Option<&SupervisorExecutionStrategy>,
    ) -> Result<SupervisorAssignment, AppError> {
        let routing = self.orchestrator.get_supervisor_routing_context();
        clarification_review_assignment(&routing, identity_key, strategy)
    }

    fn classify_task(&self, prompt: &JsString) -> Result<TaskClassification, AppError> {
        Ok(self
            .orchestrator
            .task_classifier
            .classify(&prompt.to_string_lossy()))
    }

    fn build_supervisor_role_prompt(
        &self,
        strategy: &SupervisorExecutionStrategy,
        assignment: &SupervisorAssignment,
    ) -> Result<JsString, AppError> {
        self.orchestrator
            .build_supervisor_role_prompt(strategy, assignment)
    }

    fn system_prompt(&self) -> JsString {
        match &self.system_prompt {
            Some(live) => live(),
            // The rebuild only fails where there is no logger; the built prompt stands.
            None => self
                .orchestrator
                .system_prompt()
                .unwrap_or_else(|_| self.orchestrator.base_system_prompt.borrow().clone()),
        }
    }

    fn project_path(&self) -> Option<String> {
        Some(self.orchestrator.project_path.clone())
    }

    fn clarification_context(&self) -> ClarificationContext {
        self.clarification.clone()
    }

    fn strip_internal_decision_markers(&self, text: &JsString) -> JsString {
        strip_internal_decision_markers(Some(text))
    }

    fn require_plan_review(
        &self,
        chat_id: &str,
        reason: &str,
        plan_text: &JsString,
        requested_by: &str,
    ) -> Result<(), AppError> {
        self.orchestrator
            .interaction_policy
            .0
            .borrow_mut()
            .require_plan_review(
                chat_id,
                &JsString::from(reason),
                Some(plan_text),
                requested_by,
            );
        Ok(())
    }

    fn is_autonomous_active(&self, chat_id: &str) -> Result<bool, AppError> {
        Ok(self
            .orchestrator
            .dm_policy
            .is_autonomous_active(chat_id, None))
    }

    fn format_plan_review_message(&self, draft: &JsString) -> JsString {
        format_plan_review_message(draft)
    }

    fn record_execution_trace(&self, record: &ExecutionTraceRecord<'_>) -> Result<(), AppError> {
        self.orchestrator.record_execution_trace(&TraceParams {
            chat_id: Some(record.chat_id.to_owned()),
            identity_key: record.identity_key.to_owned(),
            assignment: record.assignment.clone(),
            phase: execution_phase(record.phase)?,
            source: Some(trace_source(record.source)?),
            task: record.task,
            reason: None,
            task_run_id: None,
        })
    }

    fn record_auxiliary_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        self.orchestrator
            .record_auxiliary_usage(provider_name, usage, handler, model_id)
    }

    fn record_phase_outcome(&self, params: &PhaseOutcomeCallParams<'_>) -> Result<(), AppError> {
        self.orchestrator.record_phase_outcome(&OutcomeParams {
            chat_id: Some(params.chat_id.to_owned()),
            identity_key: params.identity_key.to_owned(),
            assignment: params.assignment.clone(),
            phase: execution_phase(params.phase)?,
            status: params.status,
            task: params.task,
            source: Some(trace_source(params.source)?),
            reason: Some(params.reason.clone()),
            telemetry: params.telemetry.clone(),
            task_run_id: None,
            awaits_owner: None,
        })
    }

    fn build_phase_outcome_telemetry(
        &self,
        params: &PhaseTelemetryRequest<'_>,
    ) -> Result<Option<PhaseOutcomeTelemetry>, AppError> {
        Ok(build_phase_outcome_telemetry(PhaseTelemetryParams {
            state: params.state,
            usage: params.usage,
            verifier_decision: params.verifier_decision,
            failure_reason: params.failure_reason,
            project_world_fingerprint: params.project_world_fingerprint,
        }))
    }

    fn record_runtime_artifact_evaluation(
        &self,
        params: &RuntimeArtifactEvaluation<'_>,
    ) -> Result<(), AppError> {
        self.orchestrator.record_runtime_artifact_evaluation(params)
    }

    fn get_task_run_id(&self) -> Option<String> {
        self.orchestrator
            .get_task_execution_context()?
            .task_run_id
            .clone()
    }

    fn synthesize_user_facing_response(
        &self,
        params: SynthesisParams,
    ) -> LocalFuture<'static, Result<JsString, AppError>> {
        let orchestrator = self.orchestrator.clone();
        let synthesis =
            start(async move { orchestrator.synthesize_user_facing_response(params).await });
        Box::pin(async move { synthesis.await })
    }

    fn run_visibility_review(
        &self,
        params: VisibilityReviewParams,
    ) -> LocalFuture<'static, Result<VisibilityReviewResult, AppError>> {
        self.orchestrator.run_visibility_review(params)
    }

    fn execute_tool_calls(
        &self,
        chat_id: String,
        tool_calls: Vec<ToolCall>,
        options: ToolExecutionOptions,
    ) -> LocalFuture<'static, Result<Vec<ToolResult>, AppError>> {
        self.orchestrator
            .execute_tool_calls(chat_id, tool_calls, options)
    }

    fn phase_refuses(&self, tool_name: &str, phase: AgentPhase) -> bool {
        self.orchestrator.phase_refuses(tool_name, phase)
    }

    fn get_log_ring_buffer(&self) -> Vec<LogEntry> {
        sb_log::get_log_ring_buffer()
    }

    fn random_uuid(&self) -> String {
        let mut bytes = [0u8; 16];
        // The system's generator does not fail on a supported platform; `randomUUID` would throw.
        getrandom::fill(&mut bytes).expect("the system random generator");
        sb_js::uuid_v4(bytes)
    }

    fn build_structured_progress_signal(
        &self,
        prompt: &JsString,
        title: &JsString,
        signal: TaskProgressSignal,
        language: Option<ProgressLanguage>,
    ) -> Result<TaskProgressSignal, AppError> {
        self.orchestrator
            .build_structured_progress_signal(prompt, title, signal, language)
    }
}

impl Orchestrator {
    pub(crate) fn get_clarification_context(&self) -> ClarificationContext {
        let read_only: HashMap<String, Option<bool>> = self
            .tool_metadata_by_name
            .borrow()
            .iter()
            .map(|(name, metadata)| (name.clone(), metadata.read_only))
            .collect();
        ClarificationContext {
            interaction_config: self.interaction_config.clone(),
            tool_metadata_by_name: Rc::new(read_only),
        }
    }

    /// The dependencies of the intervention, clarification and review pipeline. Callers inside
    /// a loop pass the live system prompt.
    pub(crate) fn build_intervention_deps(
        self: &Rc<Self>,
        system_prompt: Option<Rc<dyn Fn() -> JsString>>,
    ) -> Rc<dyn InterventionDeps> {
        Rc::new(Intervention {
            orchestrator: self.clone(),
            system_prompt,
            clarification: self.get_clarification_context(),
        })
    }

    pub(crate) async fn resolve_ask_user_clarification_intervention(
        self: Rc<Self>,
        params: AskUserClarification,
    ) -> Result<ClarificationIntervention, AgentError> {
        let empty = sb_js::json::Object::new();
        let input = params.tool_call.input.as_object().unwrap_or(&empty);
        let field = |name: &str| {
            self.normalize_interactive_text(input.get(name).unwrap_or(&Value::Undefined))
        };
        let question = field("question");
        let context = field("context");
        let options: Vec<JsString> = input
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .map(|option| self.normalize_interactive_text(option))
                    .filter(|option| !option.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let recommended = field("recommended");

        let mut lines: Vec<JsString> = Vec::new();
        let mut line = |label: &str, value: &JsString| {
            if !value.is_empty() {
                let mut text = JsString::from(label);
                text.push(value);
                lines.push(text);
            }
        };
        line("Context: ", &context);
        line("Question: ", &question);
        if !options.is_empty() {
            let mut text = JsString::from("Options: ");
            for (index, option) in options.iter().enumerate() {
                if index > 0 {
                    text.push_str(" | ");
                }
                text.push(option);
            }
            lines.push(text);
        }
        if !recommended.is_empty() {
            let mut text = JsString::from("Recommended: ");
            text.push(&recommended);
            lines.push(text);
        }
        let mut draft = JsString::new();
        for (index, text) in lines.iter().enumerate() {
            if index > 0 {
                draft.push_str("\n");
            }
            draft.push(text);
        }

        let deps = self.build_intervention_deps(None);
        let review = review_clarification(
            ClarificationReviewParams {
                chat_id: params.chat_id,
                identity_key: params.identity_key,
                prompt: params.prompt,
                draft,
                state: params.state,
                touched_files: params.touched_files,
                strategy: params.strategy,
                usage_handler: params.usage_handler,
            },
            deps,
        );
        let review = start(review).await?;

        let this = self.clone();
        let input = params
            .tool_call
            .input
            .as_object()
            .cloned()
            .unwrap_or_default();
        Ok(resolve_ask_user_clarification_intervention(
            &self.get_clarification_context(),
            &input,
            &review,
            move |value| this.normalize_interactive_text(value),
        )?)
    }

    /// Greets the person whose setup just finished, once per session.
    pub async fn deliver_post_setup_bootstrap(
        self: Rc<Self>,
        context: PostSetupBootstrapContext,
        bootstrap: PostSetupBootstrap,
    ) -> Result<(), AgentError> {
        let session = self
            .session_manager
            .get_or_create_session(&context.chat_id)?;
        {
            let mut session = session.borrow_mut();
            if session.post_setup_bootstrap_delivered == Some(true) {
                return Ok(());
            }
            session.post_setup_bootstrap_delivered = Some(true);
            session.last_activity = date_now();
            let profile = || Value::from(context.profile_id.as_str());
            if session
                .profile_key
                .as_ref()
                .is_none_or(|v| matches!(v, Value::Null | Value::Undefined))
            {
                session.profile_key = Some(profile());
            }
            if session
                .conversation_scope
                .as_ref()
                .is_none_or(|v| matches!(v, Value::Null | Value::Undefined))
            {
                session.conversation_scope = Some(profile());
            }
            session.mixed_participants = Some(false);
        }

        let manager = self.session_manager.clone();
        let chat_id = context.chat_id.clone();
        let welcome = JsString::from(
            sb_config::common::setup_state::build_post_setup_welcome_message(&bootstrap.language),
        );
        start(async move {
            manager
                .send_visible_assistant_markdown(&chat_id, &session, &welcome, None)
                .await
        })
        .await?;

        let Some(autonomy) = bootstrap.autonomy.filter(|a| a.enabled) else {
            return Ok(());
        };
        let expires_at = autonomy.hours.map(|hours| date_now() + hours * 3_600_000.0);
        let written: sb_memory::memory::unified::user_profile_store::SetFuture =
            match &self.user_profile_store {
                Some(store) => store.set_autonomous_mode(&context.profile_id, true, expires_at),
                None => Box::pin(std::future::ready(Ok(()))),
            };
        start(written)
            .await
            .map_err(|e| AgentError::other(e.to_string()))?;
        self.dm_policy.init_from_profile(
            &context.chat_id,
            AutonomousPreferences {
                autonomous_mode: true,
                // `...(expiresAt ? …)`: zero and NaN are left out.
                autonomous_expires_at: expires_at.filter(|at| *at != 0.0 && !at.is_nan()),
            },
            Some(&context.profile_id),
        );
        Ok(())
    }
}
