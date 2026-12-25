//! `agents/autonomy/clarification-review.ts`.

use sb_contracts::agents::agent_state::AgentState;
use sb_js::json::{self, Value};
use sb_js::{DepthGuard, JsError, JsString, cmp16, template_string};

use super::completion::evidence::last;
use super::review_reply::{format_list, json_candidates};
use super::review_text::{collapse_spaces, join, js, trim};
use crate::re::Pattern;

/// How deep an option may nest before JavaScript's stack gives out.
const MAX_DEPTH: usize = 3126;

#[derive(Clone, Debug, PartialEq)]
pub struct ClarificationReviewEvidence {
    pub prompt: JsString,
    pub draft: JsString,
    pub project_path: String,
    pub recent_steps: Vec<JsString>,
    pub recent_failures: Vec<JsString>,
    pub touched_files: Vec<String>,
    pub has_local_project_access: bool,
    pub can_inspect_locally: bool,
}

/// A reviewer's decision, its texts bounded. `decision` and `blocking_type` are whatever the
/// reply held.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClarificationReviewDecision {
    pub decision: Option<Value>,
    pub reason: Option<JsString>,
    pub blocking_type: Option<Value>,
    pub recommended_next_action: Option<JsString>,
    pub question: Option<JsString>,
    pub options: Option<Vec<JsString>>,
    pub recommended_option: Option<JsString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClarificationDraftSignals {
    pub has_question_mark: bool,
    pub has_question_stem: bool,
    pub addresses_user: bool,
    pub requests_user_input: bool,
    pub enumerates_choices: bool,
    pub mentions_external_blocker: bool,
    pub gathers_requirements: bool,
}

pub const CLARIFICATION_REVIEW_SYSTEM_PROMPT: &str = r#"You are Strada Brain's clarification reviewer.
Strada is the only user-facing agent. Worker providers are internal.

Your job:
- Decide whether a draft or proposed clarification should be handled internally by Strada or surfaced to the user.
- Prefer internal continuation whenever Strada still has a local inspection path: files, repo search, logs, build/test tools, runtime traces, or prior evidence can move the task forward.
- Only approve user clarification when it is truly required to continue.
- Do not allow broad intake behavior, discovery checklists, or "tell me what you want me to act on" behavior to reach the user.
- Local technical decisions stay inside Strada: package selection, refactor path, implementation sequencing, and similar engineering choices are not user escalations by default.

Allowed decisions:
- "none": this draft is not asking for clarification and can continue through normal orchestration.
- "internal_continue": the worker is asking too early; Strada must continue internally.
- "ask_user": exactly one concise, decision-ready user question is required.
- "blocked": a real external blocker must be surfaced now.

Choose "ask_user" or "blocked" only when at least one of these is true:
1. External information is missing and cannot be inferred locally.
2. Multiple valid product directions remain and the choice is materially important.
3. Credentials, access, or a risky irreversible action block progress.

Return JSON only:
{"decision":"none"|"internal_continue"|"ask_user"|"blocked","reason":"short reason","blockingType":"missing_external_info"|"product_direction"|"credential_or_access"|"risky_irreversible_action"|"other","recommendedNextAction":"short action","question":"single concise user-facing question when needed","options":["optional","decision-ready","choices"],"recommendedOption":"optional recommended choice"}"#;

fn directive_request() -> Pattern {
    re!(
        r"^(?:please\s+)?(?:clarify|confirm|choose|pick|select|decide|prefer|share|provide|tell|specify|describe|send|paste|attach|upload|rephrase|explain)\b",
        "iu"
    )
}

pub struct ClarificationEvidenceParams<'a> {
    pub prompt: &'a JsString,
    pub draft: &'a JsString,
    pub state: &'a AgentState,
    pub project_path: &'a str,
    pub touched_files: Option<&'a [String]>,
}

pub fn collect_clarification_review_evidence(
    params: &ClarificationEvidenceParams<'_>,
) -> ClarificationReviewEvidence {
    let steps = &params.state.step_results;
    let line = |tool: &str, summary: &JsString| -> JsString { js!(tool, ": ", summary) };
    let recent_steps = last(steps, 8)
        .iter()
        .map(|step| {
            js!(
                "[",
                if step.success { "OK" } else { "FAIL" },
                "] ",
                line(&step.tool_name, &step.summary)
            )
        })
        .collect();
    let failed: Vec<_> = steps.iter().filter(|step| !step.success).collect();
    let mut touched_files = params.touched_files.unwrap_or_default().to_vec();
    touched_files.sort_by(|a, b| cmp16(a, b));
    let has_project = !sb_js::trim(params.project_path).is_empty();
    ClarificationReviewEvidence {
        prompt: params.prompt.clone(),
        draft: params.draft.clone(),
        project_path: params.project_path.to_owned(),
        recent_steps,
        recent_failures: last(&failed, 5)
            .iter()
            .map(|step| line(&step.tool_name, &step.summary))
            .collect(),
        touched_files,
        has_local_project_access: has_project,
        can_inspect_locally: has_project
            || steps.iter().any(|step| {
                step.tool_name == "file_read"
                    || step.tool_name == "list_directory"
                    || step.tool_name.contains("search")
            }),
    }
}

pub fn analyze_clarification_draft(draft: &JsString) -> Result<ClarificationDraftSignals, JsError> {
    let text = trim(draft).to_string_lossy();
    Ok(ClarificationDraftSignals {
        has_question_mark: text.contains('?'),
        has_question_stem: re!(
            r"\b(?:what|which|who|where|when|why|how|can you|could you|would you|do you|are you|should we|should i|shall we|want me to)\b",
            "iu"
        )
        .test(&text)?,
        addresses_user: re!(r"\b(?:you|your|yours|user|sen|seni|senin|siz|size|sizin)\b", "iu")
            .test(&text)?,
        requests_user_input: re!(
            r"\b(?:clarif(?:y|ication)|confirm|choose|pick|select|decide|prefer|share|provide|tell|specify|describe|send|paste|attach|upload|rephrase|explain|mean|want|continue|approve|allow|install|need from you)\b",
            "iu"
        )
        .test(&text)?,
        enumerates_choices: re!(r"(?:^|\n)\s*(?:[A-D]\)|[1-9]\)|[-*])\s+\S", "m").test(&text)?,
        mentions_external_blocker: re!(
            r"\b(?:missing|blocked|blocker|requires?|need|without|cannot|can't|unable|access|credential|permission|token|api[_ -]?key|login|account|subscription|approval|irreversible|external)\b",
            "iu"
        )
        .test(&text)?,
        gathers_requirements: re!(
            r"\b(?:objective|scope|requirements?|inputs?|constraints?|repro(?:duction)?|expected|actual|symptom|target behavior)\b",
            "iu"
        )
        .test(&text)?,
    })
}

pub fn should_run_clarification_review(draft: &JsString) -> Result<bool, JsError> {
    let normalized = trim(draft);
    if normalized.is_empty() {
        return Ok(false);
    }
    let signals = analyze_clarification_draft(&normalized)?;
    if signals.enumerates_choices {
        return Ok(true);
    }
    if signals.requests_user_input && directive_request().test(&normalized.to_string_lossy())? {
        return Ok(true);
    }
    let count = [
        signals.has_question_mark || signals.has_question_stem,
        signals.addresses_user || signals.requests_user_input,
        signals.mentions_external_blocker || signals.gathers_requirements,
    ]
    .iter()
    .filter(|&&on| on)
    .count();
    Ok(count >= 2
        && (signals.requests_user_input
            || signals.mentions_external_blocker
            || signals.gathers_requirements))
}

pub fn build_clarification_review_request(evidence: &ClarificationReviewEvidence) -> JsString {
    let yes_no = |on| if on { "yes" } else { "no" };
    let touched: Vec<JsString> = evidence
        .touched_files
        .iter()
        .map(|file| file.as_str().into())
        .collect();
    let draft = if evidence.draft.is_empty() {
        "(empty)".into()
    } else {
        evidence.draft.clone()
    };
    let lines: Vec<JsString> = vec![
        "Evaluate whether this should become a user-facing clarification.".into(),
        JsString::new(),
        js!("User request:\n", evidence.prompt),
        JsString::new(),
        js!("Candidate draft or proposed clarification:\n", draft),
        JsString::new(),
        js!(
            "Local access:\n- Project path available: ",
            yes_no(evidence.has_local_project_access),
            "\n- Local inspection path exists: ",
            yes_no(evidence.can_inspect_locally)
        ),
        JsString::new(),
        js!("Touched files:\n", format_list(&touched, "(none)")),
        JsString::new(),
        js!(
            "Recent step results:\n",
            format_list(&evidence.recent_steps, "(none)")
        ),
        JsString::new(),
        js!(
            "Recent unresolved failures:\n",
            format_list(&evidence.recent_failures, "(none)")
        ),
        JsString::new(),
        "If Strada can still inspect, search, verify, compare, or re-route internally, choose internal_continue.".into(),
        "Never approve broad intake behavior or requirement-gathering checklists as user-facing clarification.".into(),
    ];
    join(&lines, "\n")
}

/// The first candidate of the reply that is a JSON object or array, as it stands.
pub fn parse_clarification_review_decision(text: &JsString) -> Option<Value> {
    json_candidates(&trim(text))
        .iter()
        .filter_map(|candidate| json::parse_js(candidate).ok())
        .find(|parsed| matches!(parsed, Value::Object(_) | Value::Array(_)))
}

/// `String(option)`, a lone surrogate kept.
fn option_text(option: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    match option {
        Value::String(text) => Ok(text.clone()),
        Value::Array(items) => {
            let parts = depth.enter(|depth| {
                items
                    .iter()
                    .map(|item| match item {
                        Value::Null => Ok(JsString::new()),
                        other => option_text(other, depth),
                    })
                    .collect::<Result<Vec<_>, _>>()
            })??;
            Ok(join(&parts, ","))
        }
        other => Ok(template_string(other, depth)?.as_str().into()),
    }
}

pub fn sanitize_clarification_review_decision(
    decision: Option<&Value>,
) -> Result<Option<ClarificationReviewDecision>, JsError> {
    let Some(decision) = decision.filter(|d| !matches!(d, Value::Null | Value::Undefined)) else {
        return Ok(None);
    };
    let text = |key: &str| match decision.get(key) {
        Some(Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    let collapsed = |text: &JsString| trim(&collapse_spaces(text));
    let options = match decision.get("options") {
        Some(Value::Array(items)) => {
            let mut options = Vec::new();
            for item in items {
                let option = option_text(item, &mut DepthGuard::new(MAX_DEPTH))?;
                options.push(collapsed(&option));
            }
            options.retain(|option| !option.is_empty());
            options.truncate(4);
            Some(options)
        }
        _ => None,
    };
    Ok(Some(ClarificationReviewDecision {
        decision: decision.get("decision").cloned(),
        reason: text("reason").map(|t| trim(&t).slice(0, Some(220))),
        blocking_type: decision.get("blockingType").cloned(),
        recommended_next_action: text("recommendedNextAction")
            .map(|t| trim(&t).slice(0, Some(220))),
        question: text("question").map(|t| collapsed(&t).slice(0, Some(280))),
        options,
        recommended_option: text("recommendedOption").map(|t| collapsed(&t).slice(0, Some(120))),
    }))
}

/// `text?.trim() || fallback`.
pub(crate) fn trimmed_or(text: Option<&JsString>, fallback: &str) -> JsString {
    let trimmed = text.map(trim).unwrap_or_default();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed
    }
}

pub fn build_clarification_continuation_gate(
    evidence: &ClarificationReviewEvidence,
    decision: Option<&ClarificationReviewDecision>,
) -> JsString {
    let reason = trimmed_or(
        decision.and_then(|d| d.reason.as_ref()),
        "The current draft asks the user too early.",
    );
    let next_action = trimmed_or(
        decision.and_then(|d| d.recommended_next_action.as_ref()),
        "Continue inspecting locally and resolve the ambiguity inside Strada.",
    );
    let lines: Vec<JsString> = vec![
        "[CLARIFICATION REVIEW REQUIRED] Do not surface a clarification request yet.".into(),
        reason,
        js!(
            "Local inspection path available: ",
            if evidence.can_inspect_locally { "yes" } else { "no" },
            "."
        ),
        js!("Required next action: ", next_action),
        "Continue internally. Inspect files, logs, traces, runtime state, or use another worker/reviewer as needed.".into(),
        "Do not ask the user broad intake, requirement-gathering, or approval questions unless a real external blocker remains after that work.".into(),
    ];
    join(&lines, "\n\n")
}

pub fn format_clarification_prompt(
    decision: Option<&ClarificationReviewDecision>,
) -> Option<JsString> {
    let decision = decision?;
    match &decision.decision {
        Some(Value::String(kind)) if *kind == *"ask_user" || *kind == *"blocked" => {}
        _ => return None,
    }
    let question = trim(decision.question.as_ref()?);
    if question.is_empty() {
        return None;
    }
    let reason = decision.reason.as_ref().map(trim).unwrap_or_default();
    let mut lines: Vec<JsString> = vec![
        if reason.is_empty() {
            "**Clarification needed**".into()
        } else {
            js!("**Clarification needed:** ", reason)
        },
        JsString::new(),
        question,
    ];
    let options: Vec<&JsString> = decision
        .options
        .iter()
        .flatten()
        .filter(|option| !trim(option).is_empty())
        .collect();
    if !options.is_empty() {
        lines.push(JsString::new());
        for (index, option) in options.into_iter().enumerate() {
            let recommended = decision
                .recommended_option
                .as_ref()
                .is_some_and(|r| !r.is_empty() && option == r);
            lines.push(js!(
                index + 1,
                ". ",
                option,
                if recommended { " *(recommended)*" } else { "" }
            ));
        }
    }
    Some(join(&lines, "\n"))
}
