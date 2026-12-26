//! `agents/orchestrator-clarification.ts`: when a question may reach the person, and in what
//! words.

use std::collections::HashMap;
use std::rc::Rc;

use sb_config::config::config_types::types::tasks::{EscalationPolicy, InteractionConfig};
use sb_contracts::agent_core::routing::routing_types::{TaskClassification, TaskType};
use sb_contracts::agents::agent_state::AgentState;
use sb_js::json::{Object, Value};
use sb_js::{JsError, JsString};
use sb_log::get_log_ring_buffer;
use sb_prompt::agents::orchestrator_text_utils::response_contract::{
    apply_visible_response_contract, extract_exact_response_literal,
};
use sb_values::agents::orchestrator_supervisor_routing::strip_internal_decision_markers;
use sb_verify::agents::autonomy::clarification_review::{
    ClarificationReviewDecision, ClarificationReviewEvidence,
    build_clarification_continuation_gate, format_clarification_prompt,
    should_run_clarification_review,
};
use sb_verify::agents::autonomy::completion_review::{
    CompletionEvidenceParams, CompletionReviewEvidence, ReviewLogEntry,
    collect_completion_review_evidence,
};
use sb_verify::agents::autonomy::self_verification::{SelfVerification, VerificationState};
use sb_verify::agents::autonomy::verifier_pipeline::ReviewTask;
use sb_verify::agents::autonomy::visibility_boundary::{
    InteractionBoundaryDecision, InteractionBoundaryDecisionKind, InteractionBoundaryInput,
    decide_interaction_boundary,
};

use crate::re::fixed;
use crate::text::{join, js, trim};

fixed!(
    LOCAL_INSPECTION_SCOPE_RE,
    r"(?:[A-Za-z0-9_./\\-]+\.(?:cs|ts|tsx|js|jsx|json|ya?ml|md|asset|prefab|unity|scene)|\b(?:file|repo|repository|project|module|component|system|class|function|provider|orchestrator|memory|routing|build|compile|error|warning|bug|crash|freeze|runtime|editor|unity|stack trace|log|test|implement|create|write|add|fix|debug|refactor|review|analy[sz]e)\b)",
    "iu"
);
fixed!(
    INTERNAL_TECHNICAL_CHOICE_RE,
    r"\b(?:package|dependency|library|provider|refactor|architecture|implementation|approach|path|module|service|screen|tool|install|upgrade|downgrade|split|merge|integration)\b",
    "iu"
);
fixed!(
    HARD_BLOCKER_TEXT_RE,
    r"\b(?:credential|token|api[_ -]?key|login|account|subscription|permission|access|billing|quota|approval|approve|destructive|irreversible|delete|drop|wipe|deploy|upload|attach|artifact|external)\b",
    "iu"
);

const HARD_BLOCKER_CLARIFICATION_TYPES: [&str; 3] = [
    "missing_external_info",
    "credential_or_access",
    "risky_irreversible_action",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClarificationKind {
    None,
    Continue,
    AskUser,
    Blocked,
}

impl ClarificationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Continue => "continue",
            Self::AskUser => "ask_user",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClarificationIntervention {
    pub kind: ClarificationKind,
    pub gate: Option<JsString>,
    pub message: Option<JsString>,
    pub input: Option<Object>,
}

impl ClarificationIntervention {
    pub fn of(kind: ClarificationKind) -> Self {
        Self {
            kind,
            gate: None,
            message: None,
            input: None,
        }
    }
}

/// The orchestrator fields the clarification functions read.
#[derive(Clone)]
pub struct ClarificationContext {
    pub interaction_config: InteractionConfig,
    /// `toolMetadataByName`: each tool's `readOnly`.
    pub tool_metadata_by_name: Rc<HashMap<String, Option<bool>>>,
}

/// `{ decision, evidence }` of a clarification review.
#[derive(Clone)]
pub struct ClarificationReviewResult {
    pub decision: Option<ClarificationReviewDecision>,
    pub evidence: ClarificationReviewEvidence,
}

fn matches(re: &sb_js::jsre::RegExp, text: &JsString) -> Result<bool, JsError> {
    re.clone().try_test(text.units())
}

pub fn has_local_inspection_scope(
    prompt: &JsString,
    task: TaskClassification,
) -> Result<bool, JsError> {
    let trimmed = trim(prompt);
    if trimmed.is_empty() {
        return Ok(false);
    }
    if extract_exact_response_literal(&trimmed)?.is_some_and(|l| !l.is_empty()) {
        return Ok(false);
    }
    if task.r#type == TaskType::SimpleQuestion {
        return Ok(false);
    }
    matches(&LOCAL_INSPECTION_SCOPE_RE, &trimmed)
}

pub fn can_inspect_locally(
    ctx: &ClarificationContext,
    prompt: &JsString,
    task: TaskClassification,
    available_tool_names: &[String],
) -> Result<bool, JsError> {
    let has_readable_tool = available_tool_names
        .iter()
        .any(|name| ctx.tool_metadata_by_name.get(name) != Some(&Some(false)));
    Ok(has_readable_tool && has_local_inspection_scope(prompt, task)?)
}

pub fn collect_interaction_boundary_evidence(
    chat_id: &str,
    state: &AgentState,
    self_verification: &SelfVerification,
    task_started_at_ms: f64,
) -> Result<CompletionReviewEvidence, JsError> {
    let log_entries: Vec<ReviewLogEntry> = get_log_ring_buffer()
        .iter()
        .map(ReviewLogEntry::from)
        .collect();
    collect_completion_review_evidence(&CompletionEvidenceParams {
        state,
        verification_state: &self_verification.get_state(),
        log_entries: &log_entries,
        chat_id,
        task_started_at_ms,
        project_path: None,
    })
}

pub struct UserVisibleBoundaryParams<'a> {
    pub chat_id: &'a str,
    pub prompt: &'a JsString,
    pub worker_draft: &'a JsString,
    pub visible_draft: Option<&'a JsString>,
    pub task: TaskClassification,
    pub state: &'a AgentState,
    pub self_verification: &'a SelfVerification,
    pub task_started_at_ms: f64,
    pub available_tool_names: &'a [String],
    pub terminal_failure_reported: bool,
}

pub fn decide_user_visible_boundary(
    ctx: &ClarificationContext,
    params: &UserVisibleBoundaryParams<'_>,
) -> Result<InteractionBoundaryDecision, JsError> {
    #[cfg(any(test, feature = "test-hooks"))]
    if let Some(out) = crate::agents::test_hooks::hooks()
        .boundary
        .and_then(|hook| hook(params))
    {
        return out;
    }
    let evidence = collect_interaction_boundary_evidence(
        params.chat_id,
        params.state,
        params.self_verification,
        params.task_started_at_ms,
    )?;
    let can_inspect =
        can_inspect_locally(ctx, params.prompt, params.task, params.available_tool_names)?;
    let empty = JsString::default();
    decide_interaction_boundary(&InteractionBoundaryInput {
        prompt: params.prompt,
        worker_draft: params.worker_draft,
        visible_draft: params.visible_draft.unwrap_or(&empty),
        task: &ReviewTask::from(params.task),
        evidence: &evidence,
        can_inspect_locally: can_inspect,
        terminal_failure_reported: params.terminal_failure_reported,
        available_tool_names: Some(params.available_tool_names),
    })
}

pub fn build_safe_visible_fallback_from_draft(
    prompt: &JsString,
    draft: &JsString,
    task: TaskClassification,
    allow_direct_final_answer: bool,
) -> Result<JsString, JsError> {
    let cleaned_draft = trim(&strip_internal_decision_markers(Some(draft)));
    if cleaned_draft.is_empty() {
        return Ok(JsString::default());
    }

    let evidence = CompletionReviewEvidence {
        touched_files: Vec::new(),
        recent_failures: Vec::new(),
        recent_failures_retried_ok: false,
        recent_failure_answers: None,
        recent_log_issues: Vec::new(),
        recent_steps: Vec::new(),
        total_step_count: 0,
        inspection_step_count: 0,
        verification_step_count: 0,
        mutation_step_count: 0,
        verification_state: VerificationState {
            pending_files: Vec::new(),
            touched_files: Vec::new(),
            has_compilable_changes: false,
            last_build_ok: None,
            last_verification_at: None,
            unity_console_errors: Vec::new(),
            unity_error_resolution_attempts: 0,
            build_gate_exhausted: false,
        },
    };
    let empty = JsString::default();
    let fallback = decide_interaction_boundary(&InteractionBoundaryInput {
        prompt,
        worker_draft: &cleaned_draft,
        visible_draft: &empty,
        task: &ReviewTask::from(task),
        evidence: &evidence,
        can_inspect_locally: false,
        terminal_failure_reported: false,
        available_tool_names: Some(&[]),
    })?;

    let shown = fallback.visible_text.as_ref().filter(|t| !t.is_empty());
    if fallback.kind == InteractionBoundaryDecisionKind::TerminalFailure
        && let Some(text) = shown
    {
        return apply_visible_response_contract(prompt, text);
    }
    if allow_direct_final_answer
        && fallback.kind == InteractionBoundaryDecisionKind::FinalAnswer
        && let Some(text) = shown
    {
        return apply_visible_response_contract(prompt, text);
    }

    apply_visible_response_contract(
        prompt,
        &JsString::from(
            "Task execution completed, but Strada could not safely synthesize a user-facing summary from the internal worker output. Review the task trace or rerun the task for a clean final summary.",
        ),
    )
}

pub fn looks_like_internal_technical_choice(text: &JsString) -> Result<bool, JsError> {
    matches(&INTERNAL_TECHNICAL_CHOICE_RE, text)
}

fn decision_is(decision: Option<&ClarificationReviewDecision>, kind: &str) -> bool {
    matches!(
        decision.and_then(|d| d.decision.as_ref()),
        Some(Value::String(s)) if *s == *kind
    )
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Undefined => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub fn should_keep_clarification_internal(
    ctx: &ClarificationContext,
    decision: Option<&ClarificationReviewDecision>,
    text: &JsString,
    progress_stuck: bool,
) -> Result<bool, JsError> {
    if progress_stuck {
        return Ok(false);
    }
    if !decision_is(decision, "ask_user") && !decision_is(decision, "blocked") {
        return Ok(false);
    }
    if ctx.interaction_config.escalation_policy != EscalationPolicy::HardBlockersOnly {
        return Ok(false);
    }
    if looks_like_internal_technical_choice(text)? {
        return Ok(true);
    }
    if let Some(blocking) = decision
        .and_then(|d| d.blocking_type.as_ref())
        .filter(|t| truthy(t))
    {
        let listed = matches!(blocking, Value::String(s)
            if HARD_BLOCKER_CLARIFICATION_TYPES.iter().any(|t| *s == **t));
        return Ok(!listed);
    }
    Ok(!matches(&HARD_BLOCKER_TEXT_RE, text)?)
}

/// `text?.trim() || fallback`.
fn trimmed_or(text: Option<&JsString>, fallback: &str) -> JsString {
    let trimmed = text.map(trim).unwrap_or_default();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed
    }
}

pub fn to_internal_clarification_decision(
    decision: Option<&ClarificationReviewDecision>,
) -> ClarificationReviewDecision {
    ClarificationReviewDecision {
        decision: Some(Value::from("internal_continue")),
        reason: Some(trimmed_or(
            decision.and_then(|d| d.reason.as_ref()),
            "Silent-first autonomy keeps local engineering decisions inside Strada until a real hard blocker exists.",
        )),
        recommended_next_action: Some(trimmed_or(
            decision.and_then(|d| d.recommended_next_action.as_ref()),
            "Resolve the local technical decision internally and continue execution without user escalation.",
        )),
        ..ClarificationReviewDecision::default()
    }
}

fn continue_intervention(result: &ClarificationReviewResult) -> ClarificationIntervention {
    let internal = to_internal_clarification_decision(result.decision.as_ref());
    ClarificationIntervention {
        gate: Some(build_clarification_continuation_gate(
            &result.evidence,
            Some(&internal),
        )),
        ..ClarificationIntervention::of(ClarificationKind::Continue)
    }
}

/// `ask_user` or `blocked`, when the review decided either.
fn escalation(decision: Option<&ClarificationReviewDecision>) -> Option<ClarificationKind> {
    if decision_is(decision, "ask_user") {
        Some(ClarificationKind::AskUser)
    } else if decision_is(decision, "blocked") {
        Some(ClarificationKind::Blocked)
    } else {
        None
    }
}

pub fn resolve_draft_clarification_intervention(
    ctx: &ClarificationContext,
    draft: &JsString,
    review_result: &ClarificationReviewResult,
) -> Result<ClarificationIntervention, JsError> {
    let cleaned_draft = strip_internal_decision_markers(Some(draft));
    if cleaned_draft.is_empty() || !should_run_clarification_review(&cleaned_draft)? {
        return Ok(ClarificationIntervention::of(ClarificationKind::None));
    }

    let decision = review_result.decision.as_ref();
    if decision_is(decision, "internal_continue")
        || should_keep_clarification_internal(ctx, decision, &cleaned_draft, false)?
    {
        return Ok(continue_intervention(review_result));
    }

    Ok(match escalation(decision) {
        Some(kind) => ClarificationIntervention {
            message: format_clarification_prompt(decision),
            ..ClarificationIntervention::of(kind)
        },
        None => ClarificationIntervention::of(ClarificationKind::None),
    })
}

/// The `ask_user` tool's input, read into its fields and the draft a reviewer is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct AskUserInput {
    pub question: JsString,
    pub context: JsString,
    pub options: Vec<JsString>,
    pub recommended: JsString,
    pub draft: JsString,
}

pub fn read_ask_user_input(
    tool_call_input: &Object,
    mut normalize_text: impl FnMut(&Value) -> JsString,
) -> AskUserInput {
    let undefined = Value::Undefined;
    let member = |key: &str| tool_call_input.get(key).unwrap_or(&undefined);
    let question = normalize_text(member("question"));
    let context = normalize_text(member("context"));
    let options: Vec<JsString> = member("options")
        .as_array()
        .map(|options| {
            options
                .iter()
                .map(&mut normalize_text)
                .filter(|option| !option.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let recommended = normalize_text(member("recommended"));

    let line = |label: &str, value: &JsString| {
        if value.is_empty() {
            JsString::default()
        } else {
            js!(label, value.clone())
        }
    };
    let options_line = if options.is_empty() {
        JsString::default()
    } else {
        js!("Options: ", join(&options, " | "))
    };
    let lines = [
        line("Context: ", &context),
        line("Question: ", &question),
        options_line,
        line("Recommended: ", &recommended),
    ];
    let present: Vec<JsString> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    let draft = join(&present, "\n");
    AskUserInput {
        question,
        context,
        options,
        recommended,
        draft,
    }
}

pub fn resolve_ask_user_clarification_intervention(
    ctx: &ClarificationContext,
    tool_call_input: &Object,
    review_result: &ClarificationReviewResult,
    normalize_text: impl FnMut(&Value) -> JsString,
) -> Result<ClarificationIntervention, JsError> {
    let AskUserInput {
        question,
        context,
        options,
        recommended,
        draft,
    } = read_ask_user_input(tool_call_input, normalize_text);

    let decision = review_result.decision.as_ref();
    if decision_is(decision, "internal_continue")
        || should_keep_clarification_internal(ctx, decision, &draft, false)?
    {
        return Ok(continue_intervention(review_result));
    }

    let Some(kind) = escalation(decision) else {
        return Ok(ClarificationIntervention::of(ClarificationKind::None));
    };
    let approved_question = decision
        .and_then(|d| d.question.as_ref())
        .map(trim)
        .filter(|q| !q.is_empty())
        .unwrap_or(question);
    let approved_options = decision
        .and_then(|d| d.options.as_ref())
        .map_or(options, |o| {
            o.iter().filter(|o| !trim(o).is_empty()).cloned().collect()
        });
    let approved_recommended = decision
        .and_then(|d| d.recommended_option.as_ref())
        .map(trim)
        .filter(|r| !r.is_empty())
        .unwrap_or(recommended);

    let mut input = Object::new();
    input.insert("question", Value::String(approved_question));
    if !approved_options.is_empty() {
        input.insert(
            "options",
            Value::Array(approved_options.into_iter().map(Value::String).collect()),
        );
    }
    if !approved_recommended.is_empty() {
        input.insert("recommended", Value::String(approved_recommended));
    }
    let reason = decision
        .and_then(|d| d.reason.as_ref())
        .map(trim)
        .filter(|r| !r.is_empty());
    if let Some(reason) = reason {
        input.insert("context", Value::String(reason));
    } else if !context.is_empty() {
        input.insert("context", Value::String(context));
    }
    Ok(ClarificationIntervention {
        input: Some(input),
        ..ClarificationIntervention::of(kind)
    })
}
