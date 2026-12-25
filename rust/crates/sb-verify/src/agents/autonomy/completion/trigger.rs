//! Whether a draft is reviewed at all.

use sb_js::{JsError, JsString};

use super::claims::{draft_claims_completion, draft_leaves_open_investigations};
use super::drift::{
    DriftKind, classify_autonomy_drift, user_explicitly_asked_for_completion_review,
};
use super::types::CompletionReviewEvidence;
use crate::agents::autonomy::review_text::trim;
use crate::agents::prompt_targets::{PromptTargetProfile, TARGET_LIMIT, analyze_prompt_targets};

const SAFE_BOUNDED_DIRECT_OPERATION_TOOLS: &[&str] = &[
    "list_directory",
    "glob_search",
    "grep_search",
    "find_file",
    "file_read",
    "file_write",
    "file_edit",
    "file_delete",
    "file_manage",
    "shell_exec",
];

pub fn should_run_completion_review(
    evidence: &CompletionReviewEvidence,
    draft: &JsString,
    prompt: &JsString,
) -> Result<bool, JsError> {
    // Always run completion review when Unity console errors exist
    if !evidence.verification_state.unity_console_errors.is_empty() {
        return Ok(true);
    }
    if is_low_risk_mutation_footprint(evidence, draft, prompt)? {
        return Ok(false);
    }
    Ok(!evidence.touched_files.is_empty()
        || !evidence.recent_failures.is_empty()
        || !evidence.recent_log_issues.is_empty()
        || draft_needs_review(draft, evidence, prompt)?)
}

fn draft_needs_review(
    draft: &JsString,
    evidence: &CompletionReviewEvidence,
    prompt: &JsString,
) -> Result<bool, JsError> {
    let normalized = trim(draft);
    if normalized.is_empty() {
        return Ok(false);
    }
    if classify_autonomy_drift(&normalized, prompt, None)? != DriftKind::None {
        return Ok(true);
    }
    if user_explicitly_asked_for_completion_review(prompt)? {
        return Ok(true);
    }
    if draft_leaves_open_investigations(Some(&normalized))? {
        return Ok(evidence.total_step_count > 0);
    }
    if draft_claims_completion(&normalized)? && evidence.inspection_step_count > 0 {
        return Ok(true);
    }
    let text = normalized.to_string_lossy();
    Ok(re!(r"\b(?:all|every|entire|whole|full|tüm|hepsi|bütün)\b", "iu").test(&text)?
        && re!(
            r"\b(?:verified|reviewed|analy[sz]ed|complete(?:d)?|tamamlandı|doğrulandı|analiz(?:i)? tamamlandı)\b",
            "iu"
        )
        .test(&text)?
        && evidence.total_step_count > 0)
}

fn is_low_risk_mutation_footprint(
    evidence: &CompletionReviewEvidence,
    draft: &JsString,
    prompt: &JsString,
) -> Result<bool, JsError> {
    let profile = analyze_prompt_targets(prompt, TARGET_LIMIT)?;
    let bounded = is_bounded_direct_target_operation(evidence, &profile)?;
    let has_mutation_evidence = evidence.mutation_step_count > 0 || bounded;
    let has_target_evidence =
        !evidence.touched_files.is_empty() || (bounded && profile.has_explicit_targets);
    if !has_target_evidence || !has_mutation_evidence {
        return Ok(false);
    }
    if evidence.verification_state.has_compilable_changes {
        return Ok(false);
    }
    if !evidence.recent_failures.is_empty() || !evidence.recent_log_issues.is_empty() {
        return Ok(false);
    }
    if evidence.mutation_step_count > if bounded { 3 } else { 1 }
        || evidence.verification_step_count > 0
    {
        return Ok(false);
    }
    if evidence.inspection_step_count > if bounded { 4 } else { 2 }
        || evidence.total_step_count > if bounded { 8 } else { 4 }
    {
        return Ok(false);
    }
    if bounded && (!profile.is_bounded_target_set || profile.has_compilable_target) {
        return Ok(false);
    }
    let normalized = trim(draft);
    if normalized.is_empty() {
        return Ok(false);
    }
    Ok(!draft_needs_review(&normalized, evidence, prompt)?)
}

fn is_bounded_direct_target_operation(
    evidence: &CompletionReviewEvidence,
    profile: &PromptTargetProfile,
) -> Result<bool, JsError> {
    if !profile.has_explicit_targets || !profile.is_bounded_target_set {
        return Ok(false);
    }
    if !profile.has_ephemeral_root_target || !profile.all_targets_non_compilable {
        return Ok(false);
    }
    let mut tool_names = Vec::new();
    let recorded = re!(r"^\[[A-Z]+\]\s+([^:]+):", "u");
    for step in &evidence.recent_steps {
        if let Some(name) = recorded.group(&step.to_string_lossy())? {
            let name = sb_js::trim(&name).to_owned();
            if !name.is_empty() {
                tool_names.push(name);
            }
        }
    }
    let has_direct_mutation_tool = tool_names.iter().any(|name| {
        matches!(
            name.as_str(),
            "shell_exec" | "file_write" | "file_edit" | "file_delete" | "file_manage"
        )
    });
    if !has_direct_mutation_tool {
        return Ok(false);
    }
    Ok(tool_names
        .iter()
        .all(|name| SAFE_BOUNDED_DIRECT_OPERATION_TOOLS.contains(&name.as_str())))
}
