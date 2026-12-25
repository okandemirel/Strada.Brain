//! What the run's record says, gathered for the review.

use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_js::{JsError, JsString, cmp16, index_of16};
use sb_security::security::path_guard::is_path_target_refusal;

use super::claims::verification_step_verdict;
use super::types::{CompletionReviewEvidence, ReviewLogEntry};
use crate::agents::autonomy::completion_review_answers::{FailureRun, failure_answered_by};
use crate::agents::autonomy::constants::PROGRESS_MUTATION_TOOLS;
use crate::agents::autonomy::review_text::js;
use crate::agents::autonomy::self_verification::{OutputVerdict, VerificationState};

const INSPECTION_TOOL_NAMES: &[&str] = &[
    "file_read",
    "list_directory",
    "search",
    "code_search",
    "memory_search",
    "rag_search",
    "agent_status",
    "strada_analyze_project",
];

/// Whether a step of this tool counts as work done: the shared mutation set without
/// `shell_exec`, and `file_manage`.
pub fn is_mutation_tool_name(tool_name: &str) -> bool {
    PROGRESS_MUTATION_TOOLS.contains(&tool_name) || tool_name == "file_manage"
}

pub struct CompletionEvidenceParams<'a> {
    pub state: &'a AgentState,
    pub verification_state: &'a VerificationState,
    pub log_entries: &'a [ReviewLogEntry],
    pub chat_id: &'a str,
    pub task_started_at_ms: f64,
    /// The root the run's tools write in: where a write's failure is measured.
    pub project_path: Option<&'a str>,
}

pub fn collect_completion_review_evidence(
    params: &CompletionEvidenceParams<'_>,
) -> Result<CompletionReviewEvidence, JsError> {
    let steps = &params.state.step_results;
    let mut touched_files = params.verification_state.touched_files.clone();
    touched_files.sort_by(|a, b| cmp16(a, b));
    let review_cutoff = params.task_started_at_ms.max(
        params
            .verification_state
            .last_verification_at
            .unwrap_or(params.task_started_at_ms),
    );
    let mut open_failures: Vec<(&StepResult, &[StepResult])> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let later = steps.get(i + 1..).unwrap_or_default();
        if !step.success && step.timestamp >= review_cutoff && !refusal_retried_ok(step, later)? {
            open_failures.push((step, later));
        }
    }
    let line = |step: &StepResult| -> JsString { js!(step.tool_name, ": ", step.summary) };
    let recent_failures = last(&open_failures, 5)
        .iter()
        .map(|(step, _)| line(step))
        .collect();
    let task = params.state.task_description.to_string_lossy();
    let run = FailureRun { steps, task: &task };
    let mut answers = Vec::new();
    for (step, later) in &open_failures {
        answers.push(failure_answered_by(step, later, params.project_path, &run)?);
    }
    let recent_failure_answers = (!answers.is_empty())
        .then(|| answers.into_iter().collect::<Option<Vec<_>>>())
        .flatten();
    let recent_steps = last(steps, 8)
        .iter()
        .map(|step| {
            js!(
                "[",
                if step.success { "OK" } else { "FAIL" },
                "] ",
                line(step)
            )
        })
        .collect();
    let inspection_step_count = steps
        .iter()
        .filter(|step| INSPECTION_TOOL_NAMES.contains(&step.tool_name.as_str()))
        .count();
    let mut verification_step_count = 0;
    for step in steps {
        if verification_step_verdict(step)?.is_some_and(|v| v != OutputVerdict::Unmeasured) {
            verification_step_count += 1;
        }
    }
    let mutation_step_count = steps
        .iter()
        .filter(|step| is_mutation_tool_name(&step.tool_name))
        .count();
    let chat_id = JsString::from(params.chat_id);
    let relevant: Vec<&ReviewLogEntry> = params
        .log_entries
        .iter()
        .filter(|entry| is_relevant_log_issue(entry, &chat_id, review_cutoff))
        .filter(|entry| !provider_drop_answered(entry, steps))
        .collect();
    Ok(CompletionReviewEvidence {
        touched_files,
        recent_failures,
        recent_failures_retried_ok: recent_failure_answers.is_some(),
        recent_failure_answers,
        recent_steps,
        total_step_count: steps.len(),
        inspection_step_count,
        verification_step_count,
        mutation_step_count,
        recent_log_issues: last(&relevant, 8).iter().map(|e| (*e).clone()).collect(),
        verification_state: params.verification_state.clone(),
    })
}

/// `items.slice(-n)`.
pub(crate) fn last<T>(items: &[T], n: usize) -> &[T] {
    items
        .get(items.len().saturating_sub(n)..)
        .unwrap_or_default()
}

/// The path guard refused the target the call named, so the tool did nothing, and a later call of
/// the same tool succeeded.
fn refusal_retried_ok(step: &StepResult, later: &[StepResult]) -> Result<bool, JsError> {
    Ok(is_path_target_refusal(&step.summary.to_string_lossy())?
        && later
            .iter()
            .any(|next| next.success && next.tool_name == step.tool_name))
}

/// When a log line was logged: its millisecond stamp, the string only for a line without one.
fn log_entry_ms(entry: &ReviewLogEntry) -> f64 {
    entry
        .timestamp_ms
        .unwrap_or_else(|| sb_js::date::parse(&entry.timestamp))
}

/// What the orchestrator logs when a provider call drops.
const PROVIDER_DROP_MESSAGES: &[&str] =
    &["Silent stream error", "Silent stream fallback chat failed"];

/// A provider drop that a later call has answered: a step succeeded after it.
fn provider_drop_answered(entry: &ReviewLogEntry, steps: &[StepResult]) -> bool {
    if !PROVIDER_DROP_MESSAGES.iter().any(|m| entry.message == **m) {
        return false;
    }
    let dropped_at = log_entry_ms(entry);
    steps
        .iter()
        .any(|step| step.success && step.timestamp > dropped_at)
}

fn is_relevant_log_issue(entry: &ReviewLogEntry, chat_id: &JsString, cutoff_ms: f64) -> bool {
    let timestamp_ms = log_entry_ms(entry);
    if !timestamp_ms.is_finite() || timestamp_ms < cutoff_ms {
        return false;
    }
    let level = sb_js::to_lower_case(&entry.level);
    if level != "warn" && level != "error" {
        return false;
    }
    match entry.meta_text("chatId") {
        Some(entry_chat_id) => entry_chat_id == chat_id,
        None => index_of16(
            &entry.message.to_string_lossy(),
            &chat_id.to_string_lossy(),
            0,
        )
        .is_some(),
    }
}
