//! Which artifacts fit a task, and how well.

use std::collections::HashSet;

use sb_contracts::agent_core::routing::routing_types::TaskType;
use sb_contracts::learning::types::{RuntimeArtifact, RuntimeArtifactMatch, RuntimeArtifactState};
use sb_js::JsString;

use super::super::RuntimeArtifactManager;
use crate::learning::project_scope::project_scope_matches;
use crate::learning::storage::learning_storage::LearningStorageError;
use crate::text::{lower, slice_end, trimmed};

const MATCH_THRESHOLD: f64 = 0.42;
const GUIDANCE_THRESHOLD: f64 = 0.55;

#[derive(Clone, Debug)]
pub struct MatchForTaskParams {
    pub task_description: JsString,
    pub task_type: TaskType,
    pub project_world_fingerprint: Option<JsString>,
    pub available_tool_names: Vec<String>,
    /// Default 6.
    pub max_matches: Option<f64>,
    /// Whose turn this is; without it only public artifacts.
    pub user_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeArtifactMatches {
    pub active: Vec<RuntimeArtifactMatch>,
    pub shadow: Vec<RuntimeArtifactMatch>,
}

/// The words of three or more characters, each once, in order.
pub(super) fn tokenize(value: &JsString) -> Vec<String> {
    let lower = lower(value).to_string_lossy();
    let mut seen = HashSet::new();
    lower
        .split(|c: char| !matches!(c, 'a'..='z' | '0'..='9' | '_' | '+' | '-'))
        .filter(|token| sb_js::len16(token) >= 3 && seen.insert(*token))
        .map(str::to_owned)
        .collect()
}

fn clamp(value: f64) -> f64 {
    if value.is_nan() {
        value
    } else {
        value.clamp(0.0, 1.0)
    }
}

fn keyword_coverage(task_description: &JsString, artifact: &RuntimeArtifact) -> f64 {
    let task = tokenize(task_description);
    let mut held: HashSet<JsString> = artifact.task_patterns.iter().cloned().collect();
    for text in [&artifact.description, &artifact.guidance] {
        held.extend(tokenize(text).into_iter().map(JsString::from));
    }
    if task.is_empty() || held.is_empty() {
        return 0.0;
    }
    let overlap = task
        .iter()
        .filter(|t| held.contains(&JsString::from(t.as_str())))
        .count();
    clamp(overlap as f64 / task.len().clamp(3, 8) as f64)
}

fn tool_coverage(required: &[String], available: &HashSet<String>) -> f64 {
    if required.is_empty() {
        return 1.0;
    }
    let matched = required
        .iter()
        .filter(|name| available.contains(&sb_js::to_lower_case(sb_js::trim(name))))
        .count();
    clamp(matched as f64 / required.len() as f64)
}

fn match_artifact(
    artifact: RuntimeArtifact,
    params: &MatchForTaskParams,
    available: &HashSet<String>,
) -> Option<RuntimeArtifactMatch> {
    let task_type_matched = artifact
        .task_types
        .iter()
        .any(|t| t == params.task_type.as_str());
    let keyword_coverage = keyword_coverage(&params.task_description, &artifact);
    let recorded = artifact
        .project_world_fingerprint
        .as_deref()
        .filter(|f| !f.is_empty())
        .map(JsString::from);
    let runtime = params.project_world_fingerprint.as_ref();
    let project_world_matched = recorded
        .as_ref()
        .is_some_and(|recorded| project_scope_matches(Some(recorded), runtime));
    // A known scope mismatch is a gate, not a missing bonus.
    let scope_known = recorded.is_some() && runtime.is_some_and(|r| !trimmed(r).is_empty());
    if scope_known && !project_world_matched {
        return None;
    }
    let tool_coverage = tool_coverage(&artifact.required_tool_names, available);
    let needs_tools = !artifact.required_tool_names.is_empty();
    let required_tools_satisfied = !needs_tools || tool_coverage >= 1.0;
    let match_score = clamp(
        (if task_type_matched { 0.45 } else { 0.12 })
            + keyword_coverage * 0.25
            + if project_world_matched { 0.15 } else { 0.0 }
            // An artifact that needs no tools earns no tool credit.
            + if needs_tools { tool_coverage * 0.15 } else { 0.0 },
    );
    if match_score < MATCH_THRESHOLD {
        return None;
    }
    let usable_for_execution_guidance = artifact.state == RuntimeArtifactState::Active
        && required_tools_satisfied
        && match_score >= GUIDANCE_THRESHOLD;
    Some(RuntimeArtifactMatch {
        artifact,
        match_score,
        task_type_matched,
        project_world_matched,
        tool_coverage,
        keyword_coverage,
        required_tools_satisfied,
        usable_for_execution_guidance,
    })
}

impl RuntimeArtifactManager {
    pub fn match_for_task(
        &self,
        params: &MatchForTaskParams,
    ) -> Result<RuntimeArtifactMatches, LearningStorageError> {
        let available: HashSet<String> = params
            .available_tool_names
            .iter()
            .map(|n| sb_js::to_lower_case(sb_js::trim(n)))
            .collect();
        let user_id = params
            .user_id
            .as_deref()
            .map(sb_js::trim)
            .filter(|u| !u.is_empty())
            .map(str::to_owned);
        let mut matches: Vec<RuntimeArtifactMatch> = self
            .repository
            .candidates(user_id)?
            .into_iter()
            .filter_map(|artifact| match_artifact(artifact, params, &available))
            .collect();
        sb_js::sort_by(&mut matches, |a, b| b.match_score - a.match_score);
        matches.truncate(slice_end(params.max_matches.unwrap_or(6.0), matches.len()));

        let mut out = RuntimeArtifactMatches::default();
        for found in matches {
            if found.artifact.state == RuntimeArtifactState::Active {
                out.active.push(found);
            } else if found.artifact.state == RuntimeArtifactState::Shadow {
                out.shadow.push(found);
            }
        }
        Ok(out)
    }
}
