//! A draft that hands the turn back instead of a result: a question to the user, or the agent's
//! own plan.

use sb_js::{JsError, JsString, Regex, len16};

use super::types::CompletionReviewEvidence;
use crate::agents::autonomy::review_text::trim;
use crate::re::Pattern;

/// The tool names of the turn, read by the checklist test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriftKind {
    None,
    UserDeflection,
    Plan,
}

impl DriftKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DriftKind::None => "none",
            DriftKind::UserDeflection => "user_deflection",
            DriftKind::Plan => "plan",
        }
    }
}

const INTERNAL_TOOL_NAMES: &str = "file_read|file_write|file_edit|file_delete|file_rename|glob_search|grep_search|list_directory|code_search|memory_search|rag_search|git_status|git_diff|git_log|git_commit|git_push|dotnet_build|dotnet_test|shell_exec|show_plan|ask_user|strada_analyze_project|strada_create_module|strada_create_component|strada_create_mediator|strada_create_system";

fn subgoal_heading() -> Pattern {
    re!(r"^(?:#{1,6}\s*)?sub-?goal\b", "iu")
}

/// `draft.split("\n", 1)[0]`.
fn first_line(normalized: &str) -> &str {
    normalized.split('\n').next().unwrap_or("")
}

pub fn build_autonomy_deflection_gate(
    draft: &JsString,
    evidence: &CompletionReviewEvidence,
    prompt: &JsString,
    tool_names: Option<&[String]>,
) -> Result<Option<String>, JsError> {
    let kind = classify_autonomy_drift(draft, prompt, tool_names)?;
    if kind == DriftKind::None {
        return Ok(None);
    }
    let evidence_summary = format!(
        "- Tool steps observed: {}\n- Inspection steps: {}\n- Verification steps: {}",
        evidence.total_step_count, evidence.inspection_step_count, evidence.verification_step_count
    );
    let plan = kind == DriftKind::Plan;
    Ok(Some(
        [
            if plan {
                "[AUTONOMY REQUIRED] The current draft is an internal execution plan, tool checklist, or intake checklist, not a user-facing result."
            } else {
                "[AUTONOMY REQUIRED] The current draft hands the next step back to the user without surfacing a terminal blocker."
            },
            "Strada must continue autonomously here.",
            if plan {
                "Do not surface internal plans, tool-run checklists, requirement-gathering checklists, or execution TODOs as the final user-facing reply unless the user explicitly asked for a plan."
            } else {
                "Do not ask the user what to do next, request a screenshot, or ask them to choose between fix paths unless there is a real external blocker or a materially risky irreversible decision."
            },
            &format!("Evidence so far:\n{evidence_summary}"),
            "Inspect the relevant files/assets directly, use another provider/reviewer if needed, verify the concrete outcome, and only then return the result.",
        ]
        .join("\n\n"),
    ))
}

pub fn classify_autonomy_drift(
    draft: &JsString,
    prompt: &JsString,
    tool_names: Option<&[String]>,
) -> Result<DriftKind, JsError> {
    let trimmed = trim(draft);
    let normalized = trimmed.to_string_lossy();
    if normalized.is_empty() {
        return Ok(DriftKind::None);
    }
    if re!(
        r"\b(?:what should i do|what do you want me to do|do you want me to|would you like me to|should i\b|which direction|which path|want me to start on|next steps? available|ready for whichever direction|ready for whatever direction|ister misin|ne yapmalıyım|ne yapayım|ekran görüntüsü|screenshot)\b",
        "iu"
    )
    .test(&normalized)?
    {
        return Ok(DriftKind::UserDeflection);
    }
    let structured_steps = re!(
        r"(?:^|\n)\s*(?:\d+\.\s+|[A-D]\)\s+|[-*]\s+)(?:run|read|inspect|search|trace|collect|get|locate|identify|check|verify|create|update|fix|branch|treat|add|remove|ask|confirm|clarify)\b",
        "gimu"
    )
    .all(&normalized)?
    .len();
    let looks_like_plan = draft_looks_like_internal_plan_artifact(&trimmed, tool_names)?;
    let sub_goal = subgoal_heading().test(first_line(&normalized))?;
    let user_asked = user_explicitly_asked_for_plan(prompt)?;
    if looks_like_plan
        && (structured_steps >= 2
            || sub_goal
            || draft_looks_like_internal_tooling_checklist(&trimmed, tool_names)?)
        && !user_asked
    {
        return Ok(DriftKind::Plan);
    }
    Ok(DriftKind::None)
}

pub fn user_explicitly_asked_for_plan(prompt: &JsString) -> Result<bool, JsError> {
    re!(
        r"\b(?:show|share|outline|walk me through|review)\b.{0,24}\b(?:your|the)\b.{0,16}\b(?:plan|approach|steps?|checklist)\b.{0,40}\b(?:before|first|prior to)\b|\b(?:before|first)\b.{0,40}\b(?:touch|change|edit|write|implement|execute|proceed|run)\b.{0,20}\b(?:show|share|outline|review|walk me through)\b.{0,20}\b(?:your|the)?\s*(?:plan|approach|steps?|checklist)\b|\b(?:plan[ıi]|yaklaş[ıi]m[ıi]n[ıi]|yaklas[ıi]m[ıi]n[ıi]|ad[ıi]mlar[ıi]n[ıi])\b.{0,30}\b(?:önce|once)\b.{0,30}\b(?:göster|goster|paylaş|paylas|anlat)\b",
        "iu"
    )
    .test(&trim(prompt).to_string_lossy())
}

pub fn user_explicitly_asked_for_completion_review(prompt: &JsString) -> Result<bool, JsError> {
    re!(
        r"\b(?:full|final|complete|thorough|strict)\b.{0,24}\b(?:review|verification|validation|audit|check)\b|\b(?:review|verification|validation|audit|check)\b.{0,24}\b(?:before|prior to|until|only after|after)\b.{0,24}\b(?:finish|complete|finalize|declare done|return|ship)\b|\b(?:finish|complete|finalize|declare done|return|ship)\b.{0,24}\b(?:only after|after|until)\b.{0,24}\b(?:review|verification|validation|audit|check)\b|\b(?:tam\s+inceleme|tam\s+doğrulama|tam\s+kontrol|kapsamlı\s+inceleme|kapsamlı\s+doğrulama)\b|\b(?:inceleme|doğrulama|kontrol|denetim)\b.{0,24}\b(?:önce|olmadan|bitirmeden|tamamlamadan)\b.{0,24}\b(?:bitir|tamamla|kapat|dön)\b|\b(?:bitir|tamamla|kapat|dön)\b.{0,24}\b(?:önce|olmadan|sonra)\b.{0,24}\b(?:inceleme|doğrulama|kontrol|denetim)\b",
        "iu"
    )
    .test(&trim(prompt).to_string_lossy())
}

pub fn draft_looks_like_internal_plan_artifact(
    draft: &JsString,
    tool_names: Option<&[String]>,
) -> Result<bool, JsError> {
    let trimmed = trim(draft);
    let normalized = trimmed.to_string_lossy();
    if normalized.is_empty() {
        return Ok(false);
    }
    let first = first_line(&normalized);
    Ok(re!(
        r"\b(?:execution-ready plan|execution plan|plan to fix|next step is|first step|second step|minimum inputs to proceed)\b",
        "iu"
    )
    .test(&normalized)?
        || re!(r"^(?:#{1,6}\s*)?(?:plan|execution plan|approach|next steps?)\b", "iu").test(first)?
        || re!(
            r"^(?:#{1,6}\s*)?(?:minimum inputs|requirements?|objective|scope|project health check)\b",
            "iu"
        )
        .test(first)?
        || subgoal_heading().test(first)?
        || draft_looks_like_internal_tooling_checklist(&trimmed, tool_names)?)
}

pub fn draft_looks_like_internal_tooling_checklist(
    draft: &JsString,
    tool_names: Option<&[String]>,
) -> Result<bool, JsError> {
    let draft = draft.to_string_lossy();
    let mentions = internal_tool_mentions(&draft, tool_names)?;
    let sections = re!(r"(?:^|\n)\s*[^\n:]{1,80}:\s*[^\n]+", "gmu")
        .all(&draft)?
        .len();
    let verbs = re!(
        r"\b(?:run|use|call|search|read|inspect|trace|collect|get|locate|identify|check|verify|create|update|fix|branch|treat|add|remove|ask|confirm|clarify|review|analy[sz]e|reproduce|arat|ara|oku|incele|kontrol et|doğrula|teyit et|çıkar|bak)\b",
        "giu"
    )
    .all(&draft)?
    .len();
    Ok(mentions >= 2
        && (sections >= 2
            || verbs >= 3
            || re!(
                r"\b(?:executor|worker|provider|orchestrator|planner|reviewer|synthesizer)\b",
                "iu"
            )
            .test(&draft)?))
}

/// How many different tools the draft names.
fn internal_tool_mentions(draft: &str, dynamic: Option<&[String]>) -> Result<usize, JsError> {
    let known = re!(&format!(r"\b(?:{INTERNAL_TOOL_NAMES})\b"), "giu");
    let mut mentions: Vec<String> = Vec::new();
    let add = |mentions: &mut Vec<String>, found: Vec<sb_js::Captures>| {
        for m in found {
            let token = sb_js::to_lower_case(&crate::re::group(&m, 0).unwrap_or_default());
            if !mentions.contains(&token) {
                mentions.push(token);
            }
        }
    };
    add(&mut mentions, known.all(draft)?);
    if let Some(pattern) = dynamic_tool_token_pattern(dynamic)? {
        add(&mut mentions, pattern.match_all(draft)?);
    }
    Ok(mentions.len())
}

fn dynamic_tool_token_pattern(tool_names: Option<&[String]>) -> Result<Option<Regex>, JsError> {
    let mut names: Vec<&str> = Vec::new();
    for name in tool_names.unwrap_or_default() {
        let name = sb_js::trim(name);
        if len16(name) >= 3 && !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return Ok(None);
    }
    let escaped: Vec<String> = names.iter().map(|name| escape_pattern(name)).collect();
    let source = format!(r"(?<![a-z0-9_])(?:{})(?![a-z0-9_])", escaped.join("|"));
    Regex::new(&source, "giu").map(Some)
}

fn escape_pattern(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if ".*+?^${}()|[]\\".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
