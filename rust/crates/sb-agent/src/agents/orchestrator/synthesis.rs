//! The final user-facing answer of a run whose phases ran on more than one provider.

use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::{
    ExecutionPhase, ExecutionTraceSource, PhaseOutcomeStatus,
};
use sb_contracts::agents::providers::provider_interface::{StreamOrChatMode, stream_or_chat_text};
use sb_js::JsString;
use sb_js::trim_units;
use sb_prompt::agents::orchestrator_text_utils::response_contract::{
    apply_visible_response_contract, extract_exact_response_literal,
};
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;
use sb_rt::start;
use sb_turn::agents::orchestrator_clarification::build_safe_visible_fallback_from_draft;
use sb_turn::agents::orchestrator_intervention_pipeline::deps::SynthesisParams;
use sb_turn::agents::orchestrator_phase_telemetry::{
    PhaseTelemetryParams, build_phase_outcome_telemetry,
};
use sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy;
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;

use super::Orchestrator;
use crate::error::AgentError;
use sb_contracts::AppError;
use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_contracts::agents::agent_state::AgentPhase;
use sb_contracts::agents::providers::provider_core_interface::TokenUsage;
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_engine::agent_core::engine::accounting::record_auxiliary_usage;
use sb_engine::agent_core::engine::accounting::{
    RecordExecutionTraceParams, RecordPhaseOutcomeParams,
};
use sb_kernel::agent_core::routing::provider_router::{ProviderRouter, ResolveOptions};
use sb_providers::agents::providers::selection::task_aware_provider::{
    TaskAwareOptions, TaskAwareRouter, task_aware_provider,
};
use sb_turn::agents::orchestrator_intervention_pipeline::deps::UsageHandler;

const SUPERVISOR_SYNTHESIS_SYSTEM_PROMPT: &str =
    "You are a synthesis worker inside Strada Brain's orchestrator.
The orchestrator remains the primary intelligence and the user-facing agent.
You are not the overall assistant for the session.

Your job:
- Convert verified execution artifacts into the final user-facing response.
- Preserve completed work, blockers, verification status, and next steps.
- Remove internal control markers such as DONE, CONTINUE, or REPLAN.
- Do not invent tool results, code changes, or success claims.
- If the task is incomplete or blocked, say that clearly.
- Do not ask for permission unless the evidence truly shows missing user intent.";

/// The request the synthesis worker is sent.
fn synthesis_request(
    params: &SynthesisParams,
    cleaned: &JsString,
    exact_literal: Option<&JsString>,
) -> JsString {
    let state = &params.agent_state;
    let skipped = state.step_results.len().saturating_sub(8);
    let mut steps = JsString::new();
    for (index, step) in state.step_results.iter().skip(skipped).enumerate() {
        if index > 0 {
            steps.push_str("\n");
        }
        let status = if step.success { "OK" } else { "FAIL" };
        steps.push_str(&format!("- [{status}] {}: ", step.tool_name));
        steps.push(&step.summary);
    }

    let mut out = JsString::from(
        "Create the final user-facing response for this completed orchestrated task.\n\n\
         Original user request:\n",
    );
    out.push(&params.prompt);
    out.push_str("\n\nCurrent plan:\n");
    match state.plan.as_ref().filter(|plan| !plan.is_empty()) {
        Some(plan) => out.push(plan),
        None => out.push_str("(none)"),
    }
    out.push_str("\n\nVerified execution evidence:\n");
    if steps.is_empty() {
        out.push_str("(no tool evidence)");
    } else {
        out.push(&steps);
    }
    out.push_str("\n\nWorker draft:\n");
    out.push(cleaned);
    out.push_str(
        "\n\nRequirements:\n\
         - Preserve only verified facts.\n\
         - Mention blockers if any remain.\n\
         - Remove internal workflow markers.\n\
         - Do not expose internal tool names, tool-run checklists, or orchestration instructions unless the user explicitly asked for a plan or audit trail.\n\
         - Keep the answer directly usable for the user.",
    );
    if let Some(literal) = exact_literal.filter(|l| !l.is_empty()) {
        out.push_str("\n- The user requested this exact visible output literal: \"");
        out.push(literal);
        out.push_str(
            "\".\n- Return exactly that literal if it is consistent with the verified execution evidence.",
        );
    }
    out
}

impl Orchestrator {
    pub(crate) fn should_use_supervisor_synthesis(
        &self,
        strategy: &SupervisorExecutionStrategy,
    ) -> bool {
        let routed = self.provider_router.is_some();
        #[cfg(any(test, feature = "test-hooks"))]
        let routed = routed || self.test_hooks.provider_routing.is_some();
        routed && strategy.uses_multiple_providers
    }

    pub(crate) async fn synthesize_user_facing_response(
        self: Rc<Self>,
        params: SynthesisParams,
    ) -> Result<JsString, sb_contracts::AppError> {
        self.synthesize(params)
            .await
            .map_err(AgentError::into_app_error)
    }

    async fn synthesize(self: Rc<Self>, params: SynthesisParams) -> Result<JsString, AgentError> {
        let cleaned = strip_internal_decision_markers(Some(&params.draft));
        let exact_literal = extract_exact_response_literal(&params.prompt)?;
        if cleaned.is_empty() {
            return Ok(JsString::new());
        }
        if !self.should_use_supervisor_synthesis(&params.strategy) {
            return Ok(apply_visible_response_contract(&params.prompt, &cleaned)?);
        }

        let request = synthesis_request(&params, &cleaned, exact_literal.as_ref());
        match self
            .synthesize_with_provider(&params, &cleaned, request)
            .await
        {
            Ok(visible) => Ok(visible),
            Err(_) => {
                self.record_synthesis_outcome(
                    &params,
                    &params.strategy.synthesizer,
                    PhaseOutcomeStatus::Failed,
                    "Synthesis failed; falling back to the boundary-safe summary.",
                    None,
                    Some(&cleaned),
                )?;
                Ok(build_safe_visible_fallback_from_draft(
                    &params.prompt,
                    &cleaned,
                    params.strategy.task,
                    false,
                )?)
            }
        }
    }

    /// The body of the original's `try`.
    async fn synthesize_with_provider(
        self: &Rc<Self>,
        params: &SynthesisParams,
        cleaned: &JsString,
        request: JsString,
    ) -> Result<JsString, AgentError> {
        let synthesizer = &params.strategy.synthesizer;
        let mut system = params.system_prompt.clone();
        system.push_str("\n\n");
        system.push_str(SUPERVISOR_SYNTHESIS_SYSTEM_PROMPT);
        system.push(&self.build_supervisor_role_prompt(&params.strategy, synthesizer)?);

        let response = start(stream_or_chat_text(
            synthesizer.provider.clone(),
            system,
            request,
            None,
            Some(StreamOrChatMode {
                streaming: Some(self.streaming_enabled),
            }),
        ))
        .await?;

        // The chain member that answered is named and billed, not the pick.
        let mut served = synthesizer.clone();
        served.served_by = response.served_by.clone();
        let (billed_provider, billed_model) = resolve_served_identity(
            &synthesizer.provider_name,
            synthesizer.model_id.as_deref(),
            response.served_by.as_ref(),
        );
        self.record_execution_trace(&RecordExecutionTraceParams {
            chat_id: Some(params.chat_id.clone()),
            identity_key: params.identity_key.clone(),
            assignment: served.clone(),
            phase: ExecutionPhase::Synthesis,
            source: Some(ExecutionTraceSource::Synthesis),
            task: params.strategy.task,
            reason: None,
            task_run_id: None,
        })?;
        self.record_provider_usage(
            &billed_provider,
            response.usage.as_ref(),
            params.usage_handler.as_ref(),
            billed_model.as_deref(),
        )?;
        let stripped = strip_internal_decision_markers(Some(&response.text));
        let synthesized = JsString::from_units(trim_units(stripped.units()).to_vec());
        let visible = if synthesized.is_empty() {
            build_safe_visible_fallback_from_draft(
                &params.prompt,
                cleaned,
                params.strategy.task,
                false,
            )?
        } else {
            apply_visible_response_contract(&params.prompt, &synthesized)?
        };
        let (status, reason, failure) = if synthesized.is_empty() {
            (
                PhaseOutcomeStatus::Failed,
                "Synthesis returned no safe visible text; falling back to the boundary-safe summary.",
                Some(cleaned),
            )
        } else {
            (
                PhaseOutcomeStatus::Approved,
                "Synthesis produced the final user-facing response.",
                None,
            )
        };
        self.record_synthesis_outcome(
            params,
            &served,
            status,
            reason,
            response.usage.as_ref(),
            failure,
        )?;
        Ok(visible)
    }

    fn record_synthesis_outcome(
        &self,
        params: &SynthesisParams,
        assignment: &sb_turn::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorAssignment,
        status: PhaseOutcomeStatus,
        reason: &str,
        usage: Option<&sb_contracts::agents::providers::provider_core_interface::TokenUsage>,
        failure_reason: Option<&JsString>,
    ) -> Result<(), AgentError> {
        let telemetry = build_phase_outcome_telemetry(PhaseTelemetryParams {
            state: None,
            usage,
            verifier_decision: None,
            failure_reason,
            project_world_fingerprint: None,
        });
        self.record_phase_outcome(&RecordPhaseOutcomeParams {
            chat_id: Some(params.chat_id.clone()),
            identity_key: params.identity_key.clone(),
            assignment: assignment.clone(),
            phase: ExecutionPhase::Synthesis,
            status,
            task: params.strategy.task,
            source: Some(ExecutionTraceSource::Synthesis),
            reason: Some(JsString::from(reason)),
            telemetry,
            task_run_id: None,
            awaits_owner: None,
        })?;
        Ok(())
    }
}

/// The router as the worker-turn provider asks it.
struct RankedRouter<'a>(&'a ProviderRouter);

impl TaskAwareRouter for RankedRouter<'_> {
    fn resolve_ranked(
        &self,
        task: &TaskClassification,
        phase: Option<&str>,
        identity_key: Option<&str>,
    ) -> Result<Vec<String>, AppError> {
        self.0.resolve_ranked(
            *task,
            phase,
            &ResolveOptions {
                identity_key,
                task_description: None,
                project_world_fingerprint: None,
            },
        )
    }
}

impl Orchestrator {
    pub(crate) fn record_auxiliary_usage(
        &self,
        provider_name: &str,
        usage: Option<&TokenUsage>,
        handler: Option<&UsageHandler>,
        model_id: Option<&str>,
    ) -> Result<(), AppError> {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(hook) = self.test_hooks.record_auxiliary_usage.clone() {
            hook(provider_name, usage, handler, model_id);
            return Ok(());
        }
        record_auxiliary_usage(
            self,
            provider_name,
            usage,
            handler.map(|h| h.as_ref()),
            model_id,
        )
    }

    /// The provider a worker turn is sent to.
    pub(crate) fn build_task_aware_provider(
        &self,
        primary_name: &str,
        task: &TaskClassification,
        phase: AgentPhase,
        options: TaskAwareOptions,
    ) -> Result<Option<Rc<dyn IAIProvider>>, AppError> {
        let router = self.provider_router.as_deref().map(RankedRouter);
        task_aware_provider(
            self.provider_manager.task_aware_seats(),
            router.as_ref().map(|r| r as &dyn TaskAwareRouter),
            primary_name,
            Some(task),
            Some(phase.as_str()),
            Some(&options),
        )
    }
}
