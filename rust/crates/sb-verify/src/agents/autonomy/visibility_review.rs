//! `agents/autonomy/visibility-review.ts`.

use sb_contracts::agent_core::routing::routing_types::TaskType;
use sb_js::json::{self, Value};
use sb_js::{JsError, JsString};

use super::clarification_review::trimmed_or;
use super::completion_review::CompletionReviewEvidence;
use super::review_reply::{format_list, json_candidates};
use super::review_text::{join, js, trim};
use super::verifier_pipeline::ReviewTask;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibilityReviewDecisionKind {
    Allow,
    InternalContinue,
}

impl VisibilityReviewDecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::InternalContinue => "internal_continue",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VisibilityReviewDecision {
    pub decision: Option<VisibilityReviewDecisionKind>,
    pub reason: Option<JsString>,
    pub recommended_next_action: Option<JsString>,
}

pub struct VisibilityReviewRequestParams<'a> {
    pub prompt: &'a JsString,
    pub draft: &'a JsString,
    pub evidence: &'a CompletionReviewEvidence,
    pub task: &'a ReviewTask,
    pub can_inspect_locally: bool,
}

/// The task types whose work is done with tools.
pub(crate) fn is_executable_task(task: &ReviewTask) -> bool {
    [
        TaskType::Analysis,
        TaskType::Debugging,
        TaskType::CodeGeneration,
        TaskType::Refactoring,
        TaskType::DestructiveOperation,
    ]
    .iter()
    .any(|t| t.as_str() == task.r#type)
}

pub const VISIBILITY_REVIEW_SYSTEM_PROMPT: &str = r#"You are Strada Brain's visibility reviewer.
Decide whether a worker draft is truly safe to surface as the final user-facing output.

This review must work across any user language.

Choose "internal_continue" when the draft is still any of these:
- an internal plan, checklist, or orchestration artifact
- a milestone or progress memo instead of the final result
- a handoff that gives the next engineering step back to the user
- an invitation to continue or start the next engineering step later without a real blocker
- an unfinished audit or investigation summary where Strada can still continue locally

Choose "allow" only when the draft is already one of these:
- the actual completed result
- a concise user-facing blocker that truly requires external action
- a plan review only when the user explicitly asked to see the plan first

Return JSON only:
{"decision":"allow"|"internal_continue","reason":"short reason","recommendedNextAction":"short concrete next action when continuing"}"#;

pub fn should_run_visibility_review(
    draft: &JsString,
    evidence: &CompletionReviewEvidence,
    task: &ReviewTask,
) -> bool {
    !trim(draft).is_empty() && evidence.total_step_count > 0 && is_executable_task(task)
}

pub fn build_visibility_review_request(params: &VisibilityReviewRequestParams<'_>) -> JsString {
    let evidence = params.evidence;
    let touched: Vec<JsString> = evidence
        .touched_files
        .iter()
        .map(|file| file.as_str().into())
        .collect();
    let lines: Vec<JsString> = vec![
        "Decide whether the current worker draft is safe to surface as the final user-facing result.".into(),
        JsString::new(),
        js!("User request:\n", params.prompt),
        JsString::new(),
        js!("Candidate visible draft:\n", params.draft),
        JsString::new(),
        js!("Task type: ", params.task.r#type),
        js!(
            "Local inspection path still exists: ",
            if params.can_inspect_locally { "yes" } else { "no" }
        ),
        JsString::new(),
        js!(
            "Evidence summary:\n- Total tool steps: ",
            evidence.total_step_count,
            "\n- Inspection steps: ",
            evidence.inspection_step_count,
            "\n- Verification steps: ",
            evidence.verification_step_count,
            "\n- Mutation steps: ",
            evidence.mutation_step_count
        ),
        JsString::new(),
        js!("Recent steps:\n", format_list(&evidence.recent_steps, "(none)")),
        JsString::new(),
        js!("Touched files:\n", format_list(&touched, "(none)")),
        JsString::new(),
        "If the draft still hands the next engineering move back to the user in any language, choose internal_continue.".into(),
        "If Strada can keep inspecting, editing, verifying, or auditing locally, choose internal_continue.".into(),
    ];
    join(&lines, "\n")
}

/// The reviewer's verdict, or nothing when it named none of the two.
fn decision_kind(value: &str) -> Result<Option<VisibilityReviewDecisionKind>, JsError> {
    let spelled = re!(r"[\s-]+", "g").replace(&sb_js::to_lower_case(sb_js::trim(value)), "_")?;
    Ok(match spelled.as_str() {
        "allow" => Some(VisibilityReviewDecisionKind::Allow),
        "internal_continue" => Some(VisibilityReviewDecisionKind::InternalContinue),
        _ => None,
    })
}

pub fn parse_visibility_review_decision(
    text: &JsString,
) -> Result<Option<VisibilityReviewDecision>, JsError> {
    let trimmed = trim(text);
    for candidate in json_candidates(&trimmed) {
        match &json::parse_js(&candidate) {
            // A bare JSON string is a verdict with no reason.
            Ok(Value::String(verdict)) => {
                return Ok(Some(VisibilityReviewDecision {
                    decision: decision_kind(&verdict.to_string_lossy())?,
                    ..Default::default()
                }));
            }
            Ok(parsed @ Value::Object(_)) => {
                let string = |key: &str| match parsed.get(key) {
                    Some(Value::String(text)) => Some(text.clone()),
                    _ => None,
                };
                let decision = match string("decision") {
                    Some(verdict) => decision_kind(&verdict.to_string_lossy())?,
                    None => None,
                };
                return Ok(Some(VisibilityReviewDecision {
                    decision,
                    reason: string("reason"),
                    recommended_next_action: string("recommendedNextAction"),
                }));
            }
            _ => {}
        }
    }
    // No JSON at all: a reply that plainly leads with one verdict still says it.
    match re!(r"^\W*(internal[\s_-]continue|allow)\b", "i").group(&trimmed.to_string_lossy())? {
        Some(lead) => Ok(Some(VisibilityReviewDecision {
            decision: decision_kind(&lead)?,
            ..Default::default()
        })),
        None => Ok(None),
    }
}

pub fn sanitize_visibility_review_decision(
    decision: Option<&VisibilityReviewDecision>,
) -> Option<VisibilityReviewDecision> {
    let bounded = |text: &Option<JsString>| text.as_ref().map(|t| trim(t).slice(0, Some(220)));
    decision.map(|decision| VisibilityReviewDecision {
        decision: decision.decision,
        reason: bounded(&decision.reason),
        recommended_next_action: bounded(&decision.recommended_next_action),
    })
}

pub fn build_visibility_review_gate(
    decision: Option<&VisibilityReviewDecision>,
    evidence: &CompletionReviewEvidence,
) -> JsString {
    let reason = trimmed_or(
        decision.and_then(|d| d.reason.as_ref()),
        "The current draft is still an internal memo or handoff, not the final user-facing outcome.",
    );
    let next_action = trimmed_or(
        decision.and_then(|d| d.recommended_next_action.as_ref()),
        "Continue internally until the work is actually finished or a real external blocker remains.",
    );
    let lines: Vec<JsString> = vec![
        "[VISIBILITY REVIEW REQUIRED] The current draft is not safe to surface yet.".into(),
        reason,
        js!(
            "Evidence so far:\n- Tool steps observed: ",
            evidence.total_step_count,
            "\n- Inspection steps: ",
            evidence.inspection_step_count,
            "\n- Verification steps: ",
            evidence.verification_step_count
        ),
        js!("Required next action: ", next_action),
    ];
    join(&lines, "\n\n")
}
