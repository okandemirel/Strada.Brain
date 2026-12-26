//! `agents/autonomy/progress-assessment.ts`: whether a run is getting anywhere, asked of a
//! reviewer over a measured snapshot.

use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_contracts::agents::providers::provider_core_interface::{
    ConversationMessage, TokenUsage, UserContent, UserMessage,
};
use sb_contracts::agents::providers::provider_interface::IAIProvider;
use sb_js::json::{Value, parse_js};
use sb_js::number::number_to_string;
use sb_js::{JsError, JsString};
use sb_log::secret_patterns::sanitize_secrets;
use sb_providers::agents::orchestrator_phase_telemetry::resolve_served_identity;

use super::constants::{PROGRESS_MUTATION_TOOLS, is_verification_tool_name};
use super::review_reply::json_candidates;
use super::review_text::{join, js, trim};
use crate::agents::prompt_targets::extract_prompt_targets;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorVelocity {
    Decreasing,
    Stable,
    Increasing,
    Unknown,
}

impl ErrorVelocity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decreasing => "decreasing",
            Self::Stable => "stable",
            Self::Increasing => "increasing",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BehavioralSnapshot {
    pub prompt: JsString,
    pub prompt_targets: Vec<JsString>,
    pub current_phase: String,
    pub total_step_count: usize,
    pub mutation_step_count: usize,
    pub inspection_step_count: usize,
    pub verification_step_count: usize,
    pub consecutive_text_only_gates: f64,
    pub reflection_count: f64,
    pub failed_approach_count: usize,
    pub consecutive_errors: f64,
    pub touched_file_count: f64,
    pub has_active_plan: bool,
    pub last_tool_name: Option<String>,
    pub error_velocity: ErrorVelocity,
    pub time_since_last_mutation_ms: f64,
    pub draft_excerpt: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Progressing,
    Stuck,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Progressing => "progressing",
            Self::Stuck => "stuck",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    High,
    Medium,
    Low,
}

impl Confidence {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProgressAssessment {
    pub verdict: Verdict,
    pub confidence: Confidence,
    pub directive: Option<JsString>,
}

pub struct BuildBehavioralSnapshotParams<'a> {
    pub prompt: &'a JsString,
    pub state: &'a AgentState,
    pub touched_file_count: f64,
    pub consecutive_text_only_gates: f64,
    pub task_started_at_ms: f64,
    pub draft_excerpt: &'a JsString,
}

const INSPECTION_TOOL_NAMES: &[&str] = &[
    "file_read",
    "list_directory",
    "grep_search",
    "find_file",
    "strada_search_api",
    "get_project_info",
];

pub fn build_behavioral_snapshot(
    params: &BuildBehavioralSnapshotParams<'_>,
) -> Result<BehavioralSnapshot, JsError> {
    let state = params.state;
    let steps = &state.step_results;
    let (mut mutations, mut inspections, mut verifications) = (0, 0, 0);
    // Progress mutations: `ls` through the shell is not an edit.
    for step in steps {
        let name = step.tool_name.as_str();
        if PROGRESS_MUTATION_TOOLS.contains(&name) {
            mutations += 1;
        } else if is_verification_tool_name(name) {
            verifications += 1;
        } else if INSPECTION_TOOL_NAMES.contains(&name) {
            inspections += 1;
        }
    }

    let now = sb_rt::date_now();
    let since = steps
        .iter()
        .rev()
        .find(|s| PROGRESS_MUTATION_TOOLS.contains(&s.tool_name.as_str()))
        .map_or(params.task_started_at_ms, |s| s.timestamp);

    let mut error_velocity = ErrorVelocity::Unknown;
    let recent = steps
        .get(steps.len().saturating_sub(9)..)
        .unwrap_or_default();
    if recent.len() >= 6 {
        let (first, second) = recent.split_at(recent.len() / 2);
        let errors = |half: &[StepResult]| half.iter().filter(|s| !s.success).count();
        error_velocity = match errors(second).cmp(&errors(first)) {
            std::cmp::Ordering::Less => ErrorVelocity::Decreasing,
            std::cmp::Ordering::Greater => ErrorVelocity::Increasing,
            std::cmp::Ordering::Equal => ErrorVelocity::Stable,
        };
    }

    Ok(BehavioralSnapshot {
        prompt: sanitize_secrets(params.prompt.slice(0, Some(200)))?,
        prompt_targets: extract_prompt_targets(params.prompt, 6)?,
        current_phase: state.phase.as_str().to_owned(),
        total_step_count: steps.len(),
        mutation_step_count: mutations,
        inspection_step_count: inspections,
        verification_step_count: verifications,
        consecutive_text_only_gates: params.consecutive_text_only_gates,
        reflection_count: state.reflection_count,
        failed_approach_count: state.failed_approaches.len(),
        consecutive_errors: state.consecutive_errors,
        touched_file_count: params.touched_file_count,
        has_active_plan: state.plan.is_some(),
        last_tool_name: steps.last().map(|s| s.tool_name.clone()),
        error_velocity,
        time_since_last_mutation_ms: now - since,
        draft_excerpt: params.draft_excerpt.slice(0, Some(200)),
    })
}

pub const PROGRESS_ASSESSMENT_SYSTEM_PROMPT: &str = r#"You are Strada Brain's progress assessor.
Given a behavioral snapshot of an executing agent, determine whether it is making meaningful progress toward the user's goal or is stuck in a repetitive analysis/clarification loop.

"progressing" means: the agent has recently used tools to read files, write code, run commands, or otherwise interact with the project. Text-only responses that analyze or plan DO NOT count as progress unless the agent has also executed tools in the same session.

"stuck" means ANY of these:
- consecutiveTextOnlyGates >= 3 with zero mutations and zero inspections
- The agent keeps generating analysis, plans, or clarification text without calling any tools
- The same analysis or clarification pattern repeats across gates
- The agent has context to act but keeps discussing instead of using tools
- inspectionStepCount >= 8 AND mutationStepCount === 0: the agent is stuck in a read-only loop, reading files endlessly without ever writing or editing. This is NOT exploration — it is analysis paralysis.

CRITICAL: An agent that has never used a single tool and has 3+ consecutive text-only gates is STUCK, not "in an early exploration phase". Exploration requires tool calls (file_read, grep_search, etc).
CRITICAL: An agent that has 8+ inspection steps (file_read, grep_search) but ZERO mutation steps (file_write, file_edit, bash) is STUCK in a read-only analysis loop. It must transition to action.
CRITICAL: If errorVelocity is "increasing" — errors are getting worse, not better. This is a strong signal the agent should REPLAN rather than continue the failing approach.

If the user goal contains a concrete file name, directory, path fragment, or other explicit target, preserve that target in your directive. Do NOT invent a different absolute OS path unless the user explicitly asked for that path.

Return JSON only:
{"verdict":"progressing"|"stuck","confidence":"high"|"medium"|"low","directive":"one concrete next action if stuck"}"#;

/// A mutation this recent makes "stuck" a claim the step log contradicts.
const RECENT_MUTATION_MS: f64 = 5.0 * 60_000.0;
const RECENT_MUTATION_STEPS: usize = 4;

/// Why a "stuck" verdict must not be acted on, when the step log contradicts it. Of the
/// snapshot only the two measurements are read.
pub fn stuck_verdict_contradicted_by(
    time_since_last_mutation_ms: f64,
    mutation_step_count: usize,
    step_results: &[(&str, bool)],
) -> Option<String> {
    let recent = step_results
        .get(step_results.len().saturating_sub(RECENT_MUTATION_STEPS)..)
        .unwrap_or_default();
    let edited: Vec<&str> = recent
        .iter()
        .filter(|(name, success)| *success && PROGRESS_MUTATION_TOOLS.contains(name))
        .map(|(name, _)| *name)
        .collect();
    if !edited.is_empty() {
        return Some(format!(
            "{} successful mutation(s) in the last {} steps ({})",
            edited.len(),
            recent.len(),
            edited.join(", ")
        ));
    }
    // With no mutation ever, the time counts from the task's start.
    if mutation_step_count > 0 && time_since_last_mutation_ms < RECENT_MUTATION_MS {
        let seconds = sb_js::number::round(time_since_last_mutation_ms / 1000.0);
        return Some(format!("last mutation {}s ago", number_to_string(seconds)));
    }
    None
}

pub fn build_progress_assessment_request(snapshot: &BehavioralSnapshot) -> JsString {
    let targets = if snapshot.prompt_targets.is_empty() {
        "none detected".into()
    } else {
        join(&snapshot.prompt_targets, ", ")
    };
    let lines: Vec<JsString> = vec![
        js!("User goal: ", snapshot.prompt),
        js!("Prompt targets: ", targets),
        js!("Phase: ", snapshot.current_phase),
        js!(
            "Steps: ",
            snapshot.total_step_count,
            " total (",
            snapshot.mutation_step_count,
            " mutations, ",
            snapshot.inspection_step_count,
            " inspections, ",
            snapshot.verification_step_count,
            " verifications)"
        ),
        js!(
            "Consecutive text-only gates: ",
            number_to_string(snapshot.consecutive_text_only_gates)
        ),
        js!(
            "Reflections: ",
            number_to_string(snapshot.reflection_count),
            ", Failed approaches: ",
            snapshot.failed_approach_count
        ),
        js!(
            "Files touched: ",
            number_to_string(snapshot.touched_file_count)
        ),
        js!("Error velocity: ", snapshot.error_velocity.as_str()),
        js!(
            "Has plan: ",
            if snapshot.has_active_plan {
                "true"
            } else {
                "false"
            }
        ),
        js!(
            "Last tool: ",
            snapshot.last_tool_name.as_deref().unwrap_or("none")
        ),
        js!(
            "Time since last mutation: ",
            number_to_string(snapshot.time_since_last_mutation_ms),
            "ms"
        ),
        js!("Current draft excerpt: ", snapshot.draft_excerpt),
        "".into(),
        "Is this agent making meaningful progress or stuck?".into(),
    ];
    join(&lines, "\n")
}

/// The first candidate that is an object with a known verdict and confidence.
pub fn parse_progress_assessment(text: &JsString) -> Option<ProgressAssessment> {
    json_candidates(&trim(text)).iter().find_map(|candidate| {
        let parsed = parse_js(candidate).ok()?;
        let name = |key: &str| parsed.get(key).and_then(Value::as_str);
        let verdict = match name("verdict")?.to_utf8()?.as_str() {
            "progressing" => Verdict::Progressing,
            "stuck" => Verdict::Stuck,
            _ => return None,
        };
        let confidence = match name("confidence")?.to_utf8()?.as_str() {
            "high" => Confidence::High,
            "medium" => Confidence::Medium,
            "low" => Confidence::Low,
            _ => return None,
        };
        Some(ProgressAssessment {
            verdict,
            confidence,
            directive: name("directive").map(|d| d.slice(0, Some(500))),
        })
    })
}

/// The reviewer asked.
pub struct AssessmentReviewer {
    pub provider: Rc<dyn IAIProvider>,
    pub provider_name: String,
    pub model_id: Option<String>,
}

/// `recordAuxiliaryUsage(providerName, usage, usageHandler, modelId)`; the handler is the
/// recorder's own.
pub type RecordAuxiliaryUsage =
    Box<dyn Fn(&str, Option<&TokenUsage>, Option<&str>) -> Result<(), AppError>>;

/// `None` when the reviewer, or the record of its usage, fails.
pub async fn run_progress_assessment(
    snapshot: &BehavioralSnapshot,
    reviewer: &AssessmentReviewer,
    record_auxiliary_usage: &RecordAuxiliaryUsage,
) -> Option<ProgressAssessment> {
    let provider = Rc::clone(&reviewer.provider);
    let messages = vec![ConversationMessage::User(UserMessage {
        content: UserContent::Text(build_progress_assessment_request(snapshot)),
    })];
    let response = sb_rt::start(async move {
        provider
            .chat(
                &PROGRESS_ASSESSMENT_SYSTEM_PROMPT.into(),
                messages,
                Vec::new(),
                None,
            )
            .await
    })
    .await
    .ok()?;
    let (billed_provider, billed_model) = resolve_served_identity(
        &reviewer.provider_name,
        reviewer.model_id.as_deref(),
        response.served_by.as_ref(),
    );
    record_auxiliary_usage(
        &billed_provider,
        response.usage.as_ref(),
        billed_model.as_deref(),
    )
    .ok()?;
    parse_progress_assessment(&response.text)
}

pub fn build_directive_gate(assessment: &ProgressAssessment) -> JsString {
    let directive = assessment
        .directive
        .as_ref()
        .map(trim)
        .filter(|d| !d.is_empty());
    let mut lines: Vec<JsString> = vec![
        "[PROGRESS ASSESSMENT] You are stuck in an analysis loop without executing tools.".into(),
        "STOP generating text-only responses.".into(),
    ];
    if let Some(directive) = directive {
        lines.push(js!("Required next action: ", directive));
        lines.push("Execute that required action before any broader repository audit or exploratory inspection.".into());
        lines.push("If the directive names a concrete file, path, artifact, or command target, act on that exact target first and only broaden scope if the direct attempt fails.".into());
    } else {
        lines.push("Use your available tools (file_read, file_write, shell, etc.) to make concrete progress on the task.".into());
    }
    lines.push("Do not produce another text-only analysis response.".into());
    join(&lines, "\n\n")
}

pub fn build_stuck_checkpoint_message(
    prompt: &JsString,
    assessment: &ProgressAssessment,
    touched_files: &[JsString],
) -> Result<JsString, JsError> {
    let task = sanitize_secrets(prompt.slice(0, Some(200)))?;
    let files = if touched_files.is_empty() {
        "(none)".into()
    } else {
        join(touched_files.get(..5).unwrap_or(touched_files), ", ")
    };
    let suggested = assessment
        .directive
        .as_ref()
        .filter(|d| !d.is_empty())
        .map(|d| js!("Suggested action: ", d));
    let lines: Vec<JsString> = [
        Some("Blocked checkpoint: The agent is stuck in a repeated analysis/clarification loop.".into()),
        Some(js!("Task: ", task)),
        Some(js!(
            "Assessment: ",
            assessment.verdict.as_str(),
            " (",
            assessment.confidence.as_str(),
            " confidence)"
        )),
        suggested,
        Some(js!("Files touched: ", files)),
        Some("Reason: The same clarification/internal-analysis loop is repeating, and no implementation work has started despite clear required changes.".into()),
    ]
    .into_iter()
    .flatten()
    .collect();
    Ok(join(&lines, "\n"))
}
