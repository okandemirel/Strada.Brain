//! What becomes of the draft: a question, a plan to review, or the answer.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::agent_core::routing::routing_types::TaskType;
use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;
use sb_verify::agents::autonomy::clarification_review::should_run_clarification_review;
use sb_verify::agents::autonomy::completion_review::{
    draft_looks_like_internal_plan_artifact, user_explicitly_asked_for_plan,
};
use sb_verify::agents::autonomy::self_verification::SelfVerification;
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind,
};

use crate::agents::orchestrator_clarification::{
    self as clarification, ClarificationIntervention, ClarificationKind, UserVisibleBoundaryParams,
    decide_user_visible_boundary,
};
use crate::agents::orchestrator_end_turn_handler::synthesis_routing::holds_raw_tool_output;
use crate::agents::orchestrator_intervention_pipeline::InterventionError;
use crate::agents::orchestrator_intervention_pipeline::deps::{
    InterventionDeps, SynthesisParams, UsageHandler,
};
use crate::agents::orchestrator_supervisor_routing::supervisor::types::SupervisorExecutionStrategy;
use crate::text::trim;

use super::clarification::{ClarificationReviewParams, review_clarification};

pub struct DraftClarificationParams {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub draft: JsString,
    pub state: AgentState,
    pub strategy: Option<SupervisorExecutionStrategy>,
    pub touched_files: Option<Vec<String>>,
    pub usage_handler: Option<UsageHandler>,
}

/// Cleans the draft, asks for a review where one is due, and reads its verdict.
pub async fn resolve_draft_clarification_intervention(
    params: DraftClarificationParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<ClarificationIntervention, InterventionError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(out) = crate::agents::test_hooks::hooks()
        .draft_clarification
        .and_then(|hook| hook(&params))
    {
        return out;
    }
    let cleaned_draft = deps.strip_internal_decision_markers(&params.draft);
    if cleaned_draft.is_empty() || !should_run_clarification_review(&cleaned_draft)? {
        return Ok(ClarificationIntervention::of(ClarificationKind::None));
    }

    let draft = params.draft.clone();
    let review = sb_rt::start(review_clarification(
        ClarificationReviewParams {
            chat_id: params.chat_id,
            identity_key: params.identity_key,
            prompt: params.prompt,
            draft: cleaned_draft,
            state: params.state,
            touched_files: params.touched_files,
            strategy: params.strategy,
            usage_handler: params.usage_handler,
        },
        Rc::clone(&deps),
    ))
    .await?;

    Ok(clarification::resolve_draft_clarification_intervention(
        &deps.clarification_context(),
        &draft,
        &review,
    )?)
}

pub struct VisibleDraftParams {
    pub chat_id: String,
    pub identity_key: String,
    pub prompt: JsString,
    pub draft: JsString,
    pub agent_state: AgentState,
    pub strategy: SupervisorExecutionStrategy,
    pub system_prompt: JsString,
    pub self_verification: Rc<RefCell<SelfVerification>>,
    pub task_started_at_ms: f64,
    pub available_tool_names: Vec<String>,
    pub terminal_failure_reported: bool,
    pub usage_handler: Option<UsageHandler>,
}

fn boundary(
    params: &VisibleDraftParams,
    deps: &Rc<dyn InterventionDeps>,
    worker_draft: &JsString,
    visible_draft: Option<&JsString>,
) -> Result<InteractionBoundaryDecision, InterventionError> {
    Ok(decide_user_visible_boundary(
        &deps.clarification_context(),
        &UserVisibleBoundaryParams {
            chat_id: &params.chat_id,
            prompt: &params.prompt,
            worker_draft,
            visible_draft,
            task: params.strategy.task,
            state: &params.agent_state,
            self_verification: &params.self_verification.borrow(),
            task_started_at_ms: params.task_started_at_ms,
            available_tool_names: &params.available_tool_names,
            terminal_failure_reported: params.terminal_failure_reported,
        },
    )?)
}

/// Whether the draft is a final answer, a plan to review, or more internal work.
pub async fn resolve_visible_draft_decision(
    params: VisibleDraftParams,
    deps: Rc<dyn InterventionDeps>,
) -> Result<InteractionBoundaryDecision, InterventionError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(out) = crate::agents::test_hooks::hooks()
        .visible_draft
        .and_then(|hook| hook(&params))
    {
        return out;
    }
    let cleaned_draft = trim(&deps.strip_internal_decision_markers(&params.draft));
    let explicit_plan_review = user_explicitly_asked_for_plan(&params.prompt)?;

    if explicit_plan_review
        && draft_looks_like_internal_plan_artifact(
            &cleaned_draft,
            Some(&params.available_tool_names),
        )?
    {
        // In autonomous mode plans are executed, not surfaced for review.
        if deps.is_autonomous_active(&params.chat_id)? {
            return Ok(InteractionBoundaryDecision {
                kind: InteractionBoundaryDecisionKind::InternalContinue,
                reason: "Autonomous mode: plan auto-approved for execution.".to_owned(),
                visible_text: Some(JsString::default()),
                gate: Some(
                    "Plan recorded. Now execute it step by step using the available tools. Start with the first actionable step."
                        .to_owned(),
                ),
            });
        }
        deps.require_plan_review(
            &params.chat_id,
            "user explicitly asked to review a plan first",
            &cleaned_draft,
            &params.identity_key,
        )?;
        return Ok(InteractionBoundaryDecision {
            kind: InteractionBoundaryDecisionKind::PlanReview,
            reason: "The user explicitly asked to review the plan before execution.".to_owned(),
            visible_text: Some(deps.format_plan_review_message(&cleaned_draft)),
            gate: None,
        });
    }

    let raw = boundary(&params, &deps, &cleaned_draft, None)?;
    if raw.kind != InteractionBoundaryDecisionKind::FinalAnswer {
        return Ok(raw);
    }

    // Skip the synthesis pass when the draft already reads as an answer. Only for
    // conversational and simple-question tasks: an interactive draft faces the person.
    let run_used_tools =
        params.agent_state.iteration > 0.0 || !params.agent_state.step_results.is_empty();
    let is_direct_user_facing = matches!(
        params.strategy.task.r#type,
        TaskType::Conversational | TaskType::SimpleQuestion
    ) && cleaned_draft.len() < 2000;
    let needs_synthesis =
        run_used_tools || holds_raw_tool_output(&cleaned_draft)? || !is_direct_user_facing;

    let visible_draft = if !cleaned_draft.is_empty() && needs_synthesis {
        sb_rt::start(deps.synthesize_user_facing_response(SynthesisParams {
            chat_id: params.chat_id.clone(),
            identity_key: params.identity_key.clone(),
            prompt: params.prompt.clone(),
            draft: cleaned_draft.clone(),
            agent_state: params.agent_state.clone(),
            strategy: params.strategy.clone(),
            system_prompt: params.system_prompt.clone(),
            usage_handler: params.usage_handler.clone(),
        }))
        .await?
    } else {
        cleaned_draft.clone()
    };
    boundary(&params, &deps, &cleaned_draft, Some(&visible_draft))
}
