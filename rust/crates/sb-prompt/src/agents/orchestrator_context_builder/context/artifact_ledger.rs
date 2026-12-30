//! Runtime self-improvement artifacts: the layer, and the record of what a run was shown.

use sb_contracts::agent_core::routing::routing_types::TaskClassification;
use sb_js::number::to_fixed;
use sb_js::{JsString, trim};
use sb_learning::learning::runtime_artifact_manager::MatchForTaskParams;
use sb_security::security::prompt_injection::sanitize_prompt_injection;

use super::layers::Layer;
use crate::agents::orchestrator_context_builder::collaborators::ContextBuilderDeps;
use crate::error::PromptError;
use crate::js;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MatchedArtifactIds {
    pub active_guidance_ids: Vec<String>,
    pub shadow_ids: Vec<String>,
    pub exposed_ids: Vec<String>,
}

/// `runtimeArtifactMatches`: a map from a run to what it was shown, in insertion order.
#[derive(Clone, Debug, Default)]
pub struct ArtifactLedger {
    entries: Vec<(String, MatchedArtifactIds)>,
}

impl ArtifactLedger {
    /// A key that is there keeps its place.
    pub fn set(&mut self, key: String, ids: MatchedArtifactIds) {
        match self.entries.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = ids,
            None => self.entries.push((key, ids)),
        }
    }

    pub fn delete(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }

    pub fn get(&self, key: &str) -> Option<&MatchedArtifactIds> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn entries(&self) -> &[(String, MatchedArtifactIds)] {
        &self.entries
    }
}

/// `getRuntimeArtifactMatchKey`: the run id, else the chat.
pub fn match_key(task_run_id: Option<&str>, chat_id: Option<&str>) -> Option<String> {
    if let Some(run) = task_run_id.map(trim).filter(|r| !r.is_empty()) {
        return Some(run.to_owned());
    }
    chat_id
        .map(trim)
        .filter(|c| !c.is_empty())
        .map(|c| format!("chat:{c}"))
}

pub(super) struct ArtifactQuery<'a> {
    pub user_message: &'a JsString,
    pub classified_task: TaskClassification,
    pub project_world_fingerprint: Option<&'a JsString>,
    pub tool_names: Vec<String>,
    pub chat_id: Option<&'a str>,
    pub task_run_id: Option<&'a str>,
    /// The turn's identity reaches artifact matching too: a private artifact reaches its
    /// owner only.
    pub user_id: Option<&'a str>,
}

/// The layer of the active artifacts; what the matcher or the sanitizer throws leaves it out.
pub(super) fn build_runtime_artifact_memory_layer(
    ctx: &ContextBuilderDeps,
    query: ArtifactQuery<'_>,
) -> Option<Layer> {
    let manager = ctx.runtime_artifact_manager.as_ref()?;
    if js::trim(query.user_message).is_empty() {
        return None;
    }
    let build = || -> Result<Option<Layer>, PromptError> {
        let matches = manager.match_for_task(&MatchForTaskParams {
            task_description: query.user_message.clone(),
            task_type: query.classified_task.r#type,
            project_world_fingerprint: query.project_world_fingerprint.cloned(),
            available_tool_names: query.tool_names.clone(),
            max_matches: Some(6.0),
            user_id: query
                .user_id
                .map(trim)
                .filter(|u| !u.is_empty())
                .map(str::to_owned),
        })?;
        let active: Vec<_> = matches
            .active
            .iter()
            .filter(|m| m.usable_for_execution_guidance)
            .take(3)
            .collect();

        if let Some(key) = match_key(query.task_run_id, query.chat_id)
            && let Some(ledger) = &ctx.runtime_artifact_matches
        {
            let ids: Vec<String> = active.iter().map(|m| m.artifact.id.to_string()).collect();
            let matched = MatchedArtifactIds {
                active_guidance_ids: ids.clone(),
                shadow_ids: matches
                    .shadow
                    .iter()
                    .map(|m| m.artifact.id.to_string())
                    .collect(),
                // What this prompt shows: shadow matches are observations only.
                exposed_ids: ids,
            };
            if !matched.active_guidance_ids.is_empty() || !matched.shadow_ids.is_empty() {
                ledger.borrow_mut().set(key, matched);
            } else {
                ledger.borrow_mut().delete(&key);
            }
        }

        if active.is_empty() {
            return Ok(None);
        }

        let mut lines: Vec<JsString> = vec![
            "## Runtime Self-Improvement".into(),
            "These active runtime artifacts were learned from prior verified work. Treat them as internal guidance, not user-visible output.".into(),
        ];
        let mut content_hashes = Vec::new();
        for m in active {
            let scope = if m.project_world_matched {
                "same-world"
            } else {
                "general"
            };
            let guidance = sanitize_prompt_injection(m.artifact.guidance.clone())?;
            lines.push(js::concat(&[
                &js::units(&format!("- [{}] ", m.artifact.kind.as_str())),
                guidance.units(),
                &js::units(&format!(
                    " (score {}, {scope})",
                    to_fixed(m.match_score, 2)?
                )),
            ]));
            content_hashes.push(m.artifact.guidance.clone());
        }
        Ok(Some(Layer {
            content: js::join(&lines, "\n"),
            content_hashes,
        }))
    };
    build().unwrap_or(None)
}
