//! The reflection decision, the evidence that overrides it, and what a run keeps from its
//! own steps.

use sb_contracts::agents::agent_state::{AgentState, StepResult};
use sb_contracts::agents::orchestrator_runtime_utils::StepErrorCategory;
use sb_contracts::agents::providers::provider_core_interface::{ProviderResponse, StopReason};
use sb_js::{JsError, JsString, to_lower_case, to_upper_case, trim_units};
use sb_values::agents::orchestrator_runtime_utils::quota_limit_re;
use sb_verify::agents::autonomy::constants::{MUTATION_TOOLS, is_verification_tool_name};
use sb_verify::agents::autonomy::verifier_pipeline::is_terminal_failure_report;

use crate::agents::orchestrator_runtime_utils::step_error::{
    abort_caused_failure, non_blocking_tool_failure,
};
use crate::re::fixed;

/// `ReflectionDecision`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReflectionDecision {
    Continue,
    Replan,
    Done,
    DoneWithSuggestions,
}

impl ReflectionDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "CONTINUE",
            Self::Replan => "REPLAN",
            Self::Done => "DONE",
            Self::DoneWithSuggestions => "DONE_WITH_SUGGESTIONS",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Continue,
            Self::Replan,
            Self::Done,
            Self::DoneWithSuggestions,
        ]
        .into_iter()
        .find(|d| d.as_str() == text)
    }
}

fixed!(
    REFLECTION_DECISION_RE,
    r"\*\*\s*(DONE_WITH_SUGGESTIONS|DONE|REPLAN|CONTINUE)\s*\*\*",
    ""
);
fixed!(
    BLOCKING_STEP_FAILURE_RE,
    r"\b(?:build|test|check|verify|lint|typecheck|compile|smoke|permission denied|access denied|read-only|validation|security)\b",
    "iu"
);
// Narrow "the tool could not run at all" signals for mutation and verification tools.
fixed!(
    VERIFY_TOOL_CANNOT_RUN_RE,
    r"tool '[^']*' (?:is currently )?unavailable|\bcurrently unavailable\b|\bnot found\b|bridge.*(?:disconnect|unavailable|not connected)|\bECONNREFUSED\b|\bECONNRESET\b",
    "i"
);
fixed!(NOT_ALNUM, r"[^a-z0-9]+", "g");

/// Maximum times DONE is overridden to CONTINUE before escalating to REPLAN.
const MAX_REFLECTION_OVERRIDES: f64 = 2.0;

pub fn parse_reflection_decision(text: Option<&JsString>) -> Result<ReflectionDecision, JsError> {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return Ok(ReflectionDecision::Continue);
    };
    let units = text.units();
    if let Some(found) = REFLECTION_DECISION_RE.clone().try_exec(units)?
        && let Some(word) = found.group(units, 1)
        && let Some(decision) = ReflectionDecision::parse(&String::from_utf16_lossy(word))
    {
        return Ok(decision);
    }
    let last = trim_units(units)
        .split(|&u| u == u16::from(b'\n'))
        .next_back()
        .unwrap_or_default();
    Ok(String::from_utf16(last)
        .ok()
        .and_then(|line| ReflectionDecision::parse(&to_upper_case(&line)))
        .unwrap_or(ReflectionDecision::Continue))
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedDecision {
    pub decision: ReflectionDecision,
    pub override_reason: Option<String>,
}

pub fn validate_reflection_decision(
    decision: ReflectionDecision,
    state: &AgentState,
) -> Result<ValidatedDecision, JsError> {
    let keep = ValidatedDecision {
        decision,
        override_reason: None,
    };
    if decision != ReflectionDecision::Done && decision != ReflectionDecision::DoneWithSuggestions {
        return Ok(keep);
    }
    // When loop detection has already blocked this task, respect the DONE verdict.
    if state.loop_detection_blocked {
        return Ok(keep);
    }
    let recent = &state.step_results[state.step_results.len().saturating_sub(3)..];
    let mut blocking = 0_usize;
    for step in recent {
        blocking += usize::from(is_blocking_step_failure(step)?);
    }
    if blocking == 0 {
        return Ok(keep);
    }
    let count = sb_js::number::number_to_string(state.reflection_override_count);
    if state.reflection_override_count >= MAX_REFLECTION_OVERRIDES {
        return Ok(ValidatedDecision {
            decision: ReflectionDecision::Replan,
            override_reason: Some(format!(
                "DONE overridden→REPLAN: {blocking} blocking failure(s) persist after {count} override(s) — changing strategy"
            )),
        });
    }
    let next = sb_js::number::number_to_string(state.reflection_override_count + 1.0);
    Ok(ValidatedDecision {
        decision: ReflectionDecision::Continue,
        override_reason: Some(format!(
            "DONE overridden: {blocking} blocking recent step(s) failed (override {next}/{MAX_REFLECTION_OVERRIDES})"
        )),
    })
}

fn is_blocking_step_failure(step: &StepResult) -> Result<bool, JsError> {
    if step.success {
        return Ok(false);
    }
    let units = step.summary.units();
    if abort_caused_failure(units)? {
        return Ok(false);
    }
    // Mutation and verification failures are judged before the broad non-blocking expression:
    // only a genuine cannot-run signal exempts these tools.
    if MUTATION_TOOLS.contains(&step.tool_name.as_str())
        || is_verification_tool_name(&step.tool_name)
    {
        return Ok(!VERIFY_TOOL_CANNOT_RUN_RE.clone().try_test(units)?);
    }
    if non_blocking_tool_failure().try_test(units)? {
        return Ok(false);
    }
    use StepErrorCategory as C;
    if matches!(
        step.error_category,
        Some(C::BuildFailure | C::TestFailure | C::Validation | C::Auth | C::PlanRejected)
    ) {
        return Ok(true);
    }
    BLOCKING_STEP_FAILURE_RE.clone().try_test(units)
}

pub fn should_surface_terminal_failure_from_reflection(
    response: &ProviderResponse,
) -> Result<bool, JsError> {
    Ok(response.stop_reason == StopReason::EndTurn
        && response.tool_calls.is_empty()
        && is_terminal_failure_report(Some(&response.text), false)?)
}

pub fn extract_approach_summary(state: &AgentState) -> JsString {
    let recent = &state.step_results[state.step_results.len().saturating_sub(5)..];
    let tools = recent
        .iter()
        .map(|step| {
            format!(
                "{}({})",
                step.tool_name,
                if step.success { "OK" } else { "FAIL" }
            )
        })
        .collect::<Vec<_>>()
        .join(" → ");
    let mut out = match &state.plan {
        Some(plan) => plan.slice(0, Some(100)),
        None => JsString::from("Unknown plan"),
    };
    out.push_str(": ");
    out.push_str(&tools);
    out
}

pub fn merge_learned_insights(
    base: Option<&[JsString]>,
    extra: Option<&[JsString]>,
) -> Vec<JsString> {
    let mut merged: Vec<JsString> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for value in base
        .unwrap_or_default()
        .iter()
        .chain(extra.unwrap_or_default())
    {
        let normalized = JsString::from_units(trim_units(value.units()).to_vec());
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            merged.push(normalized);
        }
    }
    merged.split_off(merged.len().saturating_sub(12))
}

pub fn normalize_failure_fingerprint(text: Option<&JsString>) -> String {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return String::new();
    };
    // A lone surrogate is no letter or digit, as the replacement character is none.
    let lower = to_lower_case(&text.to_string_lossy());
    let spaced = crate::re::replace_all(&NOT_ALNUM, &lower, " ");
    // ASCII from here on, so units, characters and bytes are the same.
    spaced.trim().chars().take(180).collect()
}

/// A health entry as [`is_quota_stop`] needs to see it.
#[derive(Clone, Debug, Default)]
pub struct QuotaHealthView {
    pub status: String,
    pub last_error: Option<JsString>,
}

/// Whether any provider is down because its quota ran out.
pub fn is_quota_stop(entries: impl IntoIterator<Item = QuotaHealthView>) -> Result<bool, JsError> {
    for entry in entries {
        if entry.status == "down" {
            let error = entry.last_error.unwrap_or_default();
            if quota_limit_re().test_js(&error)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
