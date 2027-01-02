//! `agents/orchestrator-loop-utils.ts`: the steps both PAOR loops share.

use sb_contracts::ContractError;
use sb_contracts::agents::agent_state::{
    AgentPhase, AgentState, StepResult, step_input_signature, step_target_path, transition_phase,
};
use sb_contracts::agents::orchestrator_runtime_utils::StepErrorCategory;
use sb_contracts::agents::providers::provider_core_interface::{
    MessageContent, ToolCall, ToolResult, input_fields,
};
use sb_js::json::Value;
use sb_js::{JsError, JsString};
use sb_kernel::agents::failure_classifier::should_force_replan;
use sb_log::{Meta, NotInitialized, get_logger};
use sb_prompt::agents::paor_prompts::{
    build_execution_context, build_planning_prompt, build_reflection_prompt,
    build_replanning_prompt,
};
use sb_records::learning::learning_metrics::LearningMetrics;
use sb_verify::agents::autonomy::constants::{MUTATION_TOOLS, is_verification_tool_name};
use sb_verify::agents::autonomy::execution_journal::ExecutionJournal;

use super::orchestrator_phase_telemetry::transition_to_verifier_replan;
use super::orchestrator_runtime_utils::{
    ReflectionDecision, classify_step_error_category, extract_approach_summary,
    merge_learned_insights, parse_reflection_decision, validate_reflection_decision,
};

/// What `import()` of a module that is already loaded takes in Node 26 (RECORD-W4-RET1).
const IMPORT_TICKS: usize = 7;

/// Failures worth a reflection round-trip on their first occurrence.
fn is_blocking_category(category: StepErrorCategory) -> bool {
    use StepErrorCategory as C;
    matches!(
        category,
        C::BuildFailure | C::TestFailure | C::Validation | C::Auth | C::PlanRejected
    )
}

#[derive(Debug, thiserror::Error)]
pub enum LoopError {
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error(transparent)]
    Js(#[from] JsError),
    /// `getLogger()` before a logger was created.
    #[error(transparent)]
    Logger(#[from] NotInitialized),
    /// `toolResults[i]` past the end of the results.
    #[error("Cannot read properties of undefined (reading 'isError')")]
    MissingToolResult,
}

/// Records the plan, updates state and, unless the caller does it (`auto_transition` false),
/// moves to EXECUTING.
pub fn handle_plan_phase_transition(
    agent_state: &AgentState,
    execution_journal: &mut ExecutionJournal,
    response_text: Option<&JsString>,
    auto_transition: bool,
) -> Result<AgentState, ContractError> {
    execution_journal.record_plan(response_text);
    let mut state = agent_state.clone();
    state.plan = response_text.cloned();
    if auto_transition {
        state = transition_phase(&state, AgentPhase::Executing)?;
    }
    Ok(state)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReflectionPreambleResult {
    pub decision: ReflectionDecision,
    /// The original decision was overridden.
    pub was_override: bool,
}

/// Parses and validates the reflection decision, records learning metrics and writes the
/// reflection into the journal.
pub async fn process_reflection_preamble(
    agent_state: &AgentState,
    execution_journal: &mut ExecutionJournal,
    response_text: Option<&JsString>,
    log_label: Option<&str>,
) -> Result<ReflectionPreambleResult, LoopError> {
    let validated =
        validate_reflection_decision(parse_reflection_decision(response_text)?, agent_state)?;
    let decision = validated.decision;

    if let Some(reason) = &validated.override_reason {
        let label = match log_label.filter(|l| !l.is_empty()) {
            Some(label) => format!("PAOR reflection override ({label})"),
            None => "PAOR reflection override".to_owned(),
        };
        let mut meta = Meta::new();
        meta.insert("overrideReason", reason.as_str());
        get_logger()?.warn(label.as_str(), Some(meta))?;
    }

    // `await import("../learning/learning-metrics.js")`.
    for _ in 0..IMPORT_TICKS {
        sb_rt::yield_now().await;
    }
    let metrics = LearningMetrics::get_instance();
    metrics.record_reflection_done();
    if validated.override_reason.is_some() {
        metrics.record_reflection_override();
    }

    execution_journal.record_reflection(decision.as_str(), response_text);

    Ok(ReflectionPreambleResult {
        decision,
        was_override: validated.override_reason.is_some(),
    })
}

/// The state after a reflection that continues execution. `skip_last_reflection` keeps the
/// existing `lastReflection`.
pub fn apply_reflection_continuation(
    agent_state: &AgentState,
    response_text: Option<&JsString>,
    skip_last_reflection: bool,
) -> Result<AgentState, ContractError> {
    let mut state = agent_state.clone();
    if !skip_last_reflection && let Some(text) = response_text {
        state.last_reflection = Some(text.clone());
    }
    state.reflection_count += 1.0;
    if agent_state.step_results.last().is_some_and(|s| s.success) {
        state.consecutive_errors = 0.0;
    }
    transition_phase(&state, AgentPhase::Executing)
}

/// The REPLAN reflection decision: a replan cycle in the journal, the failed approach archived.
pub fn handle_replan_decision(
    agent_state: &AgentState,
    execution_journal: &mut ExecutionJournal,
    response_text: Option<&JsString>,
    auto_transition: bool,
) -> Result<AgentState, ContractError> {
    let reason = response_text
        .cloned()
        .unwrap_or_else(|| JsString::from("reflection requested a new plan"));
    execution_journal.begin_replan(agent_state, &reason);

    let mut state = agent_state.clone();
    state
        .failed_approaches
        .push(extract_approach_summary(agent_state));
    state.last_reflection = response_text.cloned();
    state.reflection_count += 1.0;
    // The new plan gets its own retry budget.
    state.reflection_override_count = 0.0;

    if auto_transition {
        state = transition_phase(&state, AgentPhase::Replanning)?;
    }
    Ok(state)
}

/// The verifier and loop-recovery replan path. `on_before_transition` runs after the journal
/// records and before the state moves.
pub fn handle_verifier_replan(
    agent_state: &AgentState,
    execution_journal: &mut ExecutionJournal,
    response_text: Option<&JsString>,
    reason: &JsString,
    on_before_transition: Option<&mut dyn FnMut(&AgentState)>,
) -> Result<AgentState, ContractError> {
    execution_journal.begin_replan(agent_state, reason);
    if let Some(hook) = on_before_transition {
        hook(agent_state);
    }
    transition_to_verifier_replan(agent_state, response_text)
}

/// The phase-aware prompt section appended to the system prompt.
pub fn build_phase_prompt_section(
    agent_state: &AgentState,
    execution_journal: &ExecutionJournal,
    enable_goal_detection: bool,
) -> Result<JsString, JsError> {
    let mut section = JsString::new();
    match agent_state.phase {
        AgentPhase::Planning => {
            section.push_str("\n\n");
            let insights = merge_learned_insights(
                Some(&agent_state.learned_insights),
                Some(&execution_journal.get_learned_insights()),
            );
            section.push(&build_planning_prompt(
                &agent_state.task_description,
                Some(&insights),
                enable_goal_detection,
            )?);
        }
        AgentPhase::Executing => section.push(&build_execution_context(agent_state)),
        AgentPhase::Replanning => {
            section.push_str("\n\n");
            section.push(&build_replanning_prompt(agent_state));
        }
        AgentPhase::Reflecting | AgentPhase::Complete | AgentPhase::Failed => {}
    }
    section.push(&execution_journal.build_prompt_section(&agent_state.phase));
    Ok(section)
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordStepResultsResult {
    pub agent_state: AgentState,
    pub should_reflect: bool,
}

const MAX_STEP_RESULTS: usize = 50;

fn is_consequential(step: &StepResult) -> bool {
    MUTATION_TOOLS.contains(&step.tool_name.as_str()) || is_verification_tool_name(&step.tool_name)
}

/// Records tool results into the state and moves it to REFLECTING when it should reflect.
pub fn record_step_results_and_check_reflection(
    agent_state: &AgentState,
    tool_calls: &[ToolCall],
    tool_results: &[ToolResult],
    reflect_interval: f64,
) -> Result<RecordStepResultsResult, LoopError> {
    let mut new_steps = Vec::with_capacity(tool_calls.len());
    let mut consecutive_errors = agent_state.consecutive_errors;
    for (i, call) in tool_calls.iter().enumerate() {
        let result = tool_results.get(i).ok_or(LoopError::MissingToolResult)?;
        let is_error = result.is_error.unwrap_or(false);
        let summary = result.content.slice(0, Some(200));
        let command = (call.name == "shell_exec")
            .then(|| call.input.get("command").and_then(Value::as_str).cloned())
            .flatten();
        let timestamp = sb_rt::date_now();
        let input_signature = step_input_signature(Some(&call.input))?;
        let error_category = if is_error {
            Some(classify_step_error_category(&summary)?)
        } else {
            None
        };
        new_steps.push(StepResult {
            tool_name: call.name.to_string(),
            success: !is_error,
            summary,
            timestamp,
            error_category,
            input_signature: Some(input_signature),
            target_path: step_target_path(Some(&input_fields(&call.input))),
            command,
        });
        consecutive_errors = if is_error {
            consecutive_errors + 1.0
        } else {
            0.0
        };
    }
    // The cadence runs on a monotonic counter: `stepResults` is a window of 50.
    let prior = agent_state.consequential_step_count.unwrap_or_else(|| {
        agent_state
            .step_results
            .iter()
            .filter(|s| is_consequential(s))
            .count() as f64
    });
    let added = new_steps.iter().filter(|s| is_consequential(s)).count() as f64;
    let blocking_failure = new_steps
        .iter()
        .any(|s| !s.success && s.error_category.is_some_and(is_blocking_category));

    let mut state = agent_state.clone();
    state.step_results.extend(new_steps);
    let over = state.step_results.len().saturating_sub(MAX_STEP_RESULTS);
    state.step_results.drain(..over);
    state.iteration += tool_calls.len() as f64;
    state.consequential_step_count = Some(prior + added);
    state.consecutive_errors = consecutive_errors;

    let failed: Vec<StepResult> = state
        .step_results
        .iter()
        .filter(|s| !s.success)
        .cloned()
        .collect();
    let consequential = prior + added;
    let should_reflect = consecutive_errors >= 2.0
        || blocking_failure
        || (consequential > 0.0 && consequential % reflect_interval == 0.0)
        || should_force_replan(&failed);

    if should_reflect && state.phase == AgentPhase::Executing {
        state = transition_phase(&state, AgentPhase::Reflecting)?;
    }

    Ok(RecordStepResultsResult {
        agent_state: state,
        should_reflect,
    })
}

/// The content blocks of the user message after tool execution: the tool results first, then
/// any gate notes, the state context and the reflection prompt.
pub fn build_tool_result_content_blocks(
    state_context: Option<&JsString>,
    agent_state: &AgentState,
    tool_results: &[ToolResult],
    provider_health_context: Option<&JsString>,
    notes: &[JsString],
) -> Vec<MessageContent> {
    let mut blocks: Vec<MessageContent> = tool_results
        .iter()
        .map(|r| MessageContent::ToolResult {
            tool_use_id: r.tool_call_id.clone(),
            content: r.content.clone(),
            is_error: r.is_error,
        })
        .collect();
    blocks.extend(
        notes
            .iter()
            .map(|note| MessageContent::Text { text: note.clone() }),
    );
    if let Some(context) = state_context.filter(|c| !c.is_empty()) {
        blocks.push(MessageContent::Text {
            text: context.clone(),
        });
    }
    if agent_state.phase == AgentPhase::Reflecting {
        blocks.push(MessageContent::Text {
            text: build_reflection_prompt(agent_state, provider_health_context),
        });
    }
    blocks
}
