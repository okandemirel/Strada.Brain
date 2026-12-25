//! `agents/autonomy/visibility-boundary.ts`: what of a worker's draft the user may see.

use sb_js::{JsError, JsString};
use sb_values::agents::orchestrator_text_utils::strip_visible_provider_artifacts;

use super::completion_review::{
    CompletionReviewEvidence, DriftKind, build_autonomy_deflection_gate, classify_autonomy_drift,
    draft_leaves_open_investigations, draft_looks_like_internal_plan_artifact,
    user_explicitly_asked_for_plan,
};
use super::review_text::{collapse_spaces, trim};
use super::verifier_pipeline::ReviewTask;
use super::visibility_review::is_executable_task;
use crate::agents::prompt_targets::{TARGET_LIMIT, analyze_prompt_targets};
use crate::re::Pattern;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractionBoundaryDecisionKind {
    InternalContinue,
    AskUser,
    Blocked,
    PlanReview,
    TerminalFailure,
    FinalAnswer,
}

impl InteractionBoundaryDecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InternalContinue => "internal_continue",
            Self::AskUser => "ask_user",
            Self::Blocked => "blocked",
            Self::PlanReview => "plan_review",
            Self::TerminalFailure => "terminal_failure",
            Self::FinalAnswer => "final_answer",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InteractionBoundaryDecision {
    pub kind: InteractionBoundaryDecisionKind,
    pub reason: String,
    pub visible_text: Option<JsString>,
    pub gate: Option<String>,
}

pub struct InteractionBoundaryInput<'a> {
    pub prompt: &'a JsString,
    pub worker_draft: &'a JsString,
    pub visible_draft: &'a JsString,
    pub task: &'a ReviewTask,
    pub evidence: &'a CompletionReviewEvidence,
    pub can_inspect_locally: bool,
    pub terminal_failure_reported: bool,
    pub available_tool_names: Option<&'a [String]>,
}

fn visibility_continue_gate(
    summary: &str,
    next_action: &str,
    evidence: &CompletionReviewEvidence,
) -> String {
    [
        "[VISIBILITY REVIEW REQUIRED] The current draft is not safe to surface yet.",
        summary,
        &format!(
            "Evidence so far:\n- Tool steps observed: {}\n- Inspection steps: {}\n- Verification steps: {}",
            evidence.total_step_count,
            evidence.inspection_step_count,
            evidence.verification_step_count
        ),
        next_action,
    ]
    .join("\n\n")
}

fn project_artifact_signal() -> Pattern {
    re!(
        r#"\b(?:file|files|path|folder|directory|repo(?:sitory)?|project|workspace|codebase|module|component|service|system|class|struct|interface|method|function|scene|asset|prefab|scriptable|package|config|migration|database|portal|wizard|setup|dashboard|page|screen|view)\b|(?:\/|\\)[\w./-]+|(?:^|[\s`'"])\w+\.(?:ts|tsx|js|jsx|cjs|mjs|cs|json|md|yml|yaml|toml|xml|sql|py|java|kt|swift|go|rs|asset|prefab|meta)\b"#,
        "iu"
    )
}

fn runtime_diagnostic_signal() -> Pattern {
    re!(
        r"\b(?:build|compile|lint|typecheck|runtime|profiler|call stack|stack trace|freeze|crash|exception|editor|play mode|log|logs|warning|warnings|error|errors)\b",
        "iu"
    )
}

fn looks_like_external_blocker(text: &str) -> Result<bool, JsError> {
    if !re!(
        r"\b(?:blocked|blocker|missing|requires?|need(?:s)?|waiting on|pending|approval|permission|credential|token|subscription|login|access|account|external(?:ly)?|cannot|can't|could not|couldn't|unable|manual|intervention|timed out|timeout|error|errors|failed|failure|not found|corrupted|risk(?:y)?|irreversible|decision)\b",
        "iu"
    )
    .test(text)?
    {
        return Ok(false);
    }
    if looks_like_internal_decision_memo(text)? || looks_like_internal_progress_memo(text)? {
        return Ok(false);
    }
    looks_like_user_actionable_terminal_blocker(text)
}

fn looks_like_user_actionable_terminal_blocker(text: &str) -> Result<bool, JsError> {
    if re!(
        r"\b(?:irreversible|destructive|delete|drop|wipe|reset|migrate|deploy)\b.{0,40}\b(?:approval|permission|confirm|confirmation)\b|\b(?:need|requires?)\b.{0,40}\b(?:approval|permission|confirmation)\b",
        "iu"
    )
    .test(text)?
    {
        return Ok(true);
    }
    if re!(
        r"\bmanual(?:ly)?\s+intervention\b|\brestore(?:d)?\b.{0,40}\bversion control\b|\brecreate(?:d)?\b.{0,20}\bproject\b",
        "iu"
    )
    .test(text)?
    {
        return Ok(true);
    }
    Ok(re!(
        r"\b(?:credential|token|subscription|login|account|permission|approval|confirmation|access|api key|auth(?:entication)?|billing|quota|network|internet|external service|missing info|path)\b",
        "iu"
    )
    .test(text)?
        && re!(
            r"\b(?:please|you need to|you'll need to|you must|sign in|log in|re-?authenticate|provide|share|grant|approve|confirm|choose|decide|configure|set|renew|enable|connect)\b",
            "iu"
        )
        .test(text)?)
}

fn task_looks_locally_inspectable(
    task: &ReviewTask,
    prompt: &str,
    can_inspect_locally: bool,
) -> Result<bool, JsError> {
    if !can_inspect_locally || !is_executable_task(task) {
        return Ok(false);
    }
    if project_artifact_signal().test(prompt)? {
        return Ok(true);
    }
    Ok(matches!(
        task.r#type.as_str(),
        "analysis" | "debugging" | "refactoring"
    ) && runtime_diagnostic_signal().test(prompt)?)
}

fn extract_terminal_failure_visible_text(text: &JsString) -> Result<Option<JsString>, JsError> {
    let normalized = trim(text);
    if normalized.is_empty() {
        return Ok(None);
    }
    let section = re!(
        r"(?:^|\n)\s*(?:plan|steps?|next steps?|follow-?up|checklist|implementation plan|execution plan)\s*:|\n\s*(?:\d+\.\s+|[A-D]\)\s+|[-*]\s+)",
        "iu"
    )
    .exec(&normalized.to_string_lossy())?;
    let cut = match section {
        Some(found) => JsString::from_units(
            normalized
                .units()
                .get(..found.index)
                .unwrap_or_default()
                .to_vec(),
        ),
        None => normalized,
    };
    let head = trim(&collapse_spaces(&cut));
    if head.is_empty() || draft_looks_like_internal_plan_artifact(&head, None)? {
        return Ok(None);
    }
    let lossy = head.to_string_lossy();
    if looks_like_internal_decision_memo(&lossy)? || looks_like_internal_progress_memo(&lossy)? {
        return Ok(None);
    }
    if !looks_like_user_actionable_terminal_blocker(&lossy)? {
        return Ok(None);
    }
    Ok(Some(head))
}

fn looks_like_internal_decision_memo(text: &str) -> Result<bool, JsError> {
    re!(
        r"\b(?:pending|awaiting|waiting on)\b.{0,40}\b(?:decision|approval|confirmation|choice|selection)\b|\bbefore implementation\b|\b(?:approval|confirmation|decision|selection|choice)\b.{0,40}\b(?:before|prior to)\b.{0,20}\b(?:implementation|execution|proceed(?:ing)?|changes?)\b|\b(?:choose|select)\b.{0,30}\b(?:between|among)\b",
        "iu"
    )
    .test(text)
}

/// A progress memo is the agent saying what it still has to do: the modal's subject is "I" or
/// "we", or it is elided at the start of a sentence.
fn looks_like_internal_progress_memo(text: &str) -> Result<bool, JsError> {
    Ok(re!(
        r"(?:\b(?:i|we)(?:['’]ll\b|\s+(?:still\s+|also\s+|now\s+|first\s+|then\s+|just\s+)?(?:need(?:s)?\s+to|must|should|have\s+to|will|am\s+going\s+to|are\s+going\s+to)\b)|\b(?:i['’]m|we['’]re)\s+going\s+to\b|(?:^|[.!?;:\n]\s*)(?:still\s+|next,?\s+|then\s+)?(?:need(?:s)?\s+to|must|should|have\s+to|will|going\s+to)\b).{0,50}\b(?:inspect|read|open|check|search|review|analy[sz]e|investigat(?:e|ing)|trace|run|rerun|test|build|compile|profile|instrument|compare|verify)\b",
        "iu"
    )
    .test(text)?
        && (project_artifact_signal().test(text)? || runtime_diagnostic_signal().test(text)?))
}

fn looks_like_internal_milestone_handoff(text: &str) -> Result<bool, JsError> {
    re!(
        r"\b(?:next steps? available|ready for whichever direction|ready for whatever direction|want me to start on|which direction(?: do)? you prefer|which path(?: do)? you prefer|should i continue|start on the .* implementation|implementation or the .* integration)\b",
        "iu"
    )
    .test(text)
}

fn looks_like_internal_capability_memo(text: &str) -> Result<bool, JsError> {
    re!(
        r"\b(?:current tool(?:s|set)?|tool(?:s|set)? available|available tool(?:s)?|ability|capability)\b.{0,80}\b(?:cannot|can't|unable|missing|lack|do not have)\b|\b(?:mevcut\s+araç\s+set(?:i|imde)?|araç\s+set(?:i|imde)?|yetene(?:ğim|gi)m?|yeteneği\s+olmadığı|araç\s+setimde|yapamıyorum|edemiyorum|oluşturamıyorum)\b",
        "iu"
    )
    .test(text)
}

pub fn decide_interaction_boundary(
    input: &InteractionBoundaryInput<'_>,
) -> Result<InteractionBoundaryDecision, JsError> {
    use InteractionBoundaryDecisionKind as Kind;
    let raw = trim(&strip_visible_provider_artifacts(input.worker_draft));
    let visible = trim(&strip_visible_provider_artifacts(input.visible_draft));
    let shown = if visible.is_empty() {
        raw.clone()
    } else {
        visible.clone()
    };
    let profile = analyze_prompt_targets(input.prompt, TARGET_LIMIT)?;
    let go_on = |reason: &str, summary: &str, next_action: &str| InteractionBoundaryDecision {
        kind: Kind::InternalContinue,
        reason: reason.to_owned(),
        visible_text: None,
        gate: Some(visibility_continue_gate(
            summary,
            next_action,
            input.evidence,
        )),
    };

    if shown.is_empty() {
        return Ok(go_on(
            "No user-visible result exists yet.",
            "The current turn ended without a user-facing result.",
            "Continue internally and produce a verified result or a real blocker.",
        ));
    }

    if user_explicitly_asked_for_plan(input.prompt)?
        && draft_looks_like_internal_plan_artifact(&raw, input.available_tool_names)?
    {
        return Ok(InteractionBoundaryDecision {
            kind: Kind::PlanReview,
            reason: "The user explicitly asked to review the plan before execution.".to_owned(),
            visible_text: Some(raw),
            gate: None,
        });
    }

    if classify_autonomy_drift(&shown, input.prompt, input.available_tool_names)? != DriftKind::None
    {
        let reason = "The current draft is still an internal orchestration artifact.";
        let gate = match build_autonomy_deflection_gate(
            &shown,
            input.evidence,
            input.prompt,
            input.available_tool_names,
        )? {
            Some(gate) => gate,
            None => visibility_continue_gate(
                reason,
                "Continue internally until the result is directly usable for the user.",
                input.evidence,
            ),
        };
        return Ok(InteractionBoundaryDecision {
            kind: Kind::InternalContinue,
            reason: reason.to_owned(),
            visible_text: None,
            gate: Some(gate),
        });
    }

    let text = shown.to_string_lossy();
    if looks_like_internal_decision_memo(&text)? {
        return Ok(go_on(
            "The current draft only records an unresolved internal decision or approval memo.",
            "The current draft still describes an unresolved internal decision rather than a user-ready blocker.",
            "Continue internally until the decision is resolved or surface one concise user-facing blocker/question only if a real external decision remains.",
        ));
    }

    if looks_like_internal_progress_memo(&text)? {
        return Ok(go_on(
            "The current draft describes internal inspection or verification work, not a user-ready blocker.",
            "The current draft is still an internal progress memo about inspection or verification work.",
            "Continue internally until the work is finished or surface one concise external blocker only if user action is truly required.",
        ));
    }

    if looks_like_internal_milestone_handoff(&text)? {
        return Ok(go_on(
            "The current draft is a milestone update that hands the next engineering decision back to the user.",
            "The current draft is a milestone or handoff memo, not the final user-facing outcome.",
            "Continue internally until the task is actually complete, or surface one concise hard blocker only if external action is truly required.",
        ));
    }

    if draft_leaves_open_investigations(Some(&shown))? {
        return Ok(go_on(
            "The current draft still lists unresolved investigations or runtime hypotheses.",
            "The draft still contains open investigations, so completion is premature.",
            "Finish the remaining investigation, verify the real outcome, and then return the result.",
        ));
    }

    if profile.has_explicit_targets
        && input.can_inspect_locally
        && looks_like_internal_capability_memo(&text)?
        && !looks_like_user_actionable_terminal_blocker(&text)?
    {
        return Ok(go_on(
            "The current draft describes an internal tool/capability limitation, not a user-ready blocker.",
            "The current draft reports an internal capability limitation instead of a verified external blocker.",
            "Continue internally. Use the available local tools on the named targets, and only surface a blocker if a real external permission/access dependency remains.",
        ));
    }

    if task_looks_locally_inspectable(
        input.task,
        &input.prompt.to_string_lossy(),
        input.can_inspect_locally,
    )? && input.evidence.total_step_count == 0
        && !looks_like_external_blocker(&text)?
    {
        return Ok(go_on(
            "An executable task tried to finish without any real tool evidence.",
            "Executable work cannot finish from a plain-text draft alone.",
            "Use the relevant tools or surface a real external blocker instead of returning an internal memo.",
        ));
    }

    if (input.terminal_failure_reported || looks_like_external_blocker(&text)?)
        && let Some(terminal) = extract_terminal_failure_visible_text(&shown)?
    {
        let lossy = terminal.to_string_lossy();
        if !looks_like_internal_decision_memo(&lossy)?
            && !looks_like_internal_progress_memo(&lossy)?
        {
            return Ok(InteractionBoundaryDecision {
                kind: Kind::TerminalFailure,
                reason: "A real external blocker remains and can be surfaced cleanly.".to_owned(),
                visible_text: Some(terminal),
                gate: None,
            });
        }
    }

    Ok(InteractionBoundaryDecision {
        kind: Kind::FinalAnswer,
        reason: "The current draft is safe to surface as the user-facing result.".to_owned(),
        visible_text: Some(shown),
        gate: None,
    })
}
