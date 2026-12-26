//! `completeBgReflectionDone`, and the end-turn route's completion of the same outcomes.

use sb_contracts::agent_core::routing::routing_types::{PhaseOutcomeStatus, VerifierDecision};
use sb_contracts::agents::agent_state::AgentState;
use sb_js::JsString;
use sb_verify::agents::not_delivered_report::not_delivered_report;

use super::types::{ActionStatus, BgHandlerContext, HandlerCore, HandlerResult, LoopAction};
use crate::agents::orchestrator_end_turn_handler::end_turn::mode::CompletionMode;
use crate::agents::orchestrator_end_turn_handler::end_turn::outcome_recorder::{Outcome, record};
use crate::agents::orchestrator_intervention_pipeline::InterventionError;

pub(crate) const COMPLETED_WITHOUT_OUTPUT: &str = "Task completed without output.";

/// A background answer that is final.
pub(crate) struct Completion {
    pub visible_text: JsString,
    pub status: Option<ActionStatus>,
    pub approved: Option<bool>,
    pub boundary_reason: Option<String>,
}

/// `persistSessionToMemory(chatId, getVisibleTranscript(session), true)`.
async fn persist(core: &HandlerCore, bg: &BgHandlerContext) -> Result<(), InterventionError> {
    let transcript = (bg.get_visible_transcript)(&core.session)?;
    sb_rt::start((bg.persist_session_to_memory)(
        core.chat_id.clone(),
        transcript,
        true,
    ))
    .await?;
    Ok(())
}

fn append(
    core: &HandlerCore,
    bg: &BgHandlerContext,
    text: &JsString,
) -> Result<(), InterventionError> {
    (bg.append_visible_assistant_message)(&core.session, text)?;
    Ok(())
}

/// The end-turn route's answer to a clarification question: saved, and done for now.
pub(crate) async fn complete_bg_question(
    agent_state: AgentState,
    core: HandlerCore,
    bg: BgHandlerContext,
    question: JsString,
) -> HandlerResult {
    append(&core, &bg, &question)?;
    persist(&core, &bg).await?;
    Ok(LoopAction::Done {
        visible_text: question,
        new_state: agent_state,
        status: Some(ActionStatus::Blocked),
        awaits_answer: Some(true),
    })
}

pub(crate) async fn complete_bg_done(
    agent_state: AgentState,
    core: HandlerCore,
    bg: BgHandlerContext,
    mode: CompletionMode,
    completion: Completion,
) -> HandlerResult {
    let Completion {
        visible_text,
        status,
        approved,
        boundary_reason,
    } = completion;
    let blocked = status == Some(ActionStatus::Blocked);

    if !mode.is_reflection() && approved != Some(true) {
        // A boundary ends an end-turn here: surfaced whatever its text, and on the synthesized
        // text also recorded.
        append(&core, &bg, &visible_text)?;
        if approved == Some(false) {
            let reason = JsString::from(boundary_reason.unwrap_or_default().as_str());
            let outcome_status = if blocked {
                PhaseOutcomeStatus::Blocked
            } else {
                PhaseOutcomeStatus::Failed
            };
            record(
                &core,
                Outcome {
                    phase: mode.phase(&agent_state),
                    status: outcome_status,
                    reason: reason.clone(),
                    awaits_owner: Some(blocked),
                    state: &agent_state,
                    verifier_decision: Some(VerifierDecision::Approve),
                    failure_reason: Some(&reason),
                },
            )?;
        }
        persist(&core, &bg).await?;
        return Ok(LoopAction::Done {
            visible_text,
            new_state: agent_state,
            status,
            awaits_answer: Some(blocked),
        });
    }

    // Approved by every verifier is not the same as delivered. Blocked rather than failed: the
    // work stopped short of what was asked for.
    let approved = approved == Some(true);
    let not_delivered = if approved && status.is_none() {
        not_delivered_report(&core.strada_conformance, &visible_text)?
    } else {
        None
    };
    if let Some(report) = not_delivered {
        append(&core, &bg, &report.text)?;
        let reason = JsString::from(report.reason.as_str());
        record(
            &core,
            Outcome {
                phase: mode.phase(&agent_state),
                status: PhaseOutcomeStatus::Blocked,
                reason: reason.clone(),
                awaits_owner: None,
                state: &agent_state,
                verifier_decision: Some(VerifierDecision::Approve),
                failure_reason: Some(&reason),
            },
        )?;
        persist(&core, &bg).await?;
        return Ok(LoopAction::Done {
            visible_text: report.text,
            new_state: agent_state,
            status: Some(ActionStatus::Blocked),
            awaits_answer: None,
        });
    }
    if !visible_text.is_empty() {
        append(&core, &bg, &visible_text)?;
    }
    if approved {
        let reason = if mode.is_reflection() {
            "Reflection accepted completion after the verifier pipeline cleared the task."
        } else {
            "Execution produced a final response after the verifier pipeline cleared the task."
        };
        record(
            &core,
            Outcome {
                phase: mode.phase(&agent_state),
                status: PhaseOutcomeStatus::Approved,
                reason: reason.into(),
                awaits_owner: None,
                state: &agent_state,
                verifier_decision: Some(VerifierDecision::Approve),
                failure_reason: None,
            },
        )?;
    }
    persist(&core, &bg).await?;
    Ok(LoopAction::Done {
        visible_text: if visible_text.is_empty() {
            COMPLETED_WITHOUT_OUTPUT.into()
        } else {
            visible_text
        },
        new_state: agent_state,
        status,
        // Only a plan review blocks here.
        awaits_answer: mode.is_reflection().then_some(blocked),
    })
}
