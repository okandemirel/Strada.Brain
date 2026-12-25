//! An instinct made into a shadow artifact, or the live one brought up to date.

use std::cell::RefCell;

use sb_contracts::agent_core::routing::routing_types::TaskType;
use sb_contracts::learning::types::{
    ContextConditionType, Instinct, InstinctType, MatchMode, RuntimeArtifact, RuntimeArtifactKind,
    RuntimeArtifactState, RuntimeArtifactStats,
};
use sb_js::JsString;
use sb_js::json::Value;
use sb_js::number::to_number;

use super::super::RuntimeArtifactManager;
use super::action_payload::{extract_action_text, extract_action_tool_names};
use super::matcher::tokenize;
use super::ownership::{merge_ownership, runtime_artifact_ownership_of};
use crate::host::{date_now, random_uuid};
use crate::learning::project_scope::create_project_scope_fingerprint;
use crate::learning::storage::learning_storage::LearningStorageError;
use crate::text::{lower, trimmed};

/// What `materializeShadowArtifact` did.
#[derive(Clone, Debug, PartialEq)]
pub struct Materialized {
    pub artifact: RuntimeArtifact,
    pub proposal_created: bool,
    pub created: bool,
}

/// Each once, in the order first seen.
fn merge_ids<T: Clone + PartialEq>(current: &[T], incoming: &[T]) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for id in current.iter().chain(incoming) {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

impl RuntimeArtifactManager {
    pub fn materialize_shadow_artifact(
        &self,
        instinct: &Instinct,
        project_path: Option<&str>,
    ) -> Result<Materialized, LearningStorageError> {
        let kind = determine_artifact_kind(instinct);
        let existing = self.repository.by_source_instinct(
            instinct.id.as_str(),
            &kind,
            [RuntimeArtifactState::Shadow, RuntimeArtifactState::Active],
        )?;
        // Guidance judged harmful or worn out comes back only on new evidence for its rule.
        if existing.is_none()
            && let Some(closed) = self.closed_without_new_evidence(instinct, &kind)?
        {
            return Ok(Materialized {
                artifact: closed,
                proposal_created: false,
                created: false,
            });
        }
        let ownership = merge_ownership(existing.as_ref(), runtime_artifact_ownership_of(instinct));
        // The column holds text: a half pair left by the cut is replaced, as SQLite would.
        let fingerprint =
            create_project_scope_fingerprint(project_path).map(|f| f.to_string_lossy());
        let now = date_now();
        let guidance = build_guidance(instinct, &kind);
        let description = build_description(instinct, &kind);
        let trajectory_ids = merge_ids(
            existing
                .as_ref()
                .map(|e| e.source_trajectory_ids.as_slice())
                .unwrap_or_default(),
            &instinct.source_trajectory_ids,
        );
        let task_types = infer_task_types(instinct)
            .iter()
            .map(|t| t.as_str().to_owned())
            .collect();
        let task_patterns = build_task_patterns(instinct);
        let tool_names = required_tool_names(instinct);
        let capabilities = required_capabilities(&kind);
        let created = existing.is_none();

        let artifact = match existing {
            Some(existing) => RuntimeArtifact {
                name: if existing.name.is_empty() {
                    instinct.name.clone()
                } else {
                    existing.name
                },
                kind,
                description,
                guidance,
                task_types,
                task_patterns,
                project_world_fingerprint: existing.project_world_fingerprint.or(fingerprint),
                required_tool_names: tool_names,
                required_capabilities: capabilities,
                source_instinct_ids: merge_ids(
                    &existing.source_instinct_ids,
                    std::slice::from_ref(&instinct.id),
                ),
                source_trajectory_ids: trajectory_ids,
                owner_scope: Some(ownership.owner_scope),
                owner_user_id: ownership.owner_user_id.or(existing.owner_user_id),
                updated_at: now,
                ..existing
            },
            None => RuntimeArtifact {
                id: format!("artifact_{}", random_uuid()),
                kind,
                state: RuntimeArtifactState::Shadow,
                name: instinct.name.clone(),
                description,
                guidance,
                task_types,
                task_patterns,
                project_world_fingerprint: fingerprint,
                required_tool_names: tool_names,
                required_capabilities: capabilities,
                source_instinct_ids: vec![instinct.id.clone()],
                source_trajectory_ids: trajectory_ids,
                stats: default_stats(),
                shadow_activated_at: Some(now),
                promoted_at: None,
                rejected_at: None,
                retired_at: None,
                last_state_reason: None,
                owner_scope: Some(ownership.owner_scope),
                owner_user_id: ownership.owner_user_id,
                source_evidence_at_close: None,
                created_at: now,
                updated_at: now,
            },
        };

        self.repository.save(&artifact)?;

        Ok(Materialized {
            artifact,
            proposal_created: created,
            created,
        })
    }

    /// The latest rejected or retired artifact of this kind from this instinct, when the
    /// instinct has no more evidence than it had at the close. A row closed before the count was
    /// recorded gets today's count as its baseline.
    fn closed_without_new_evidence(
        &self,
        instinct: &Instinct,
        kind: &RuntimeArtifactKind,
    ) -> Result<Option<RuntimeArtifact>, LearningStorageError> {
        let Some(mut closed) = self.repository.by_source_instinct(
            instinct.id.as_str(),
            kind,
            [
                RuntimeArtifactState::Rejected,
                RuntimeArtifactState::Retired,
            ],
        )?
        else {
            return Ok(None);
        };
        let evidence = instinct.stats.times_applied + instinct.stats.times_failed;
        let id = instinct.id.as_str();
        let at_close = closed
            .source_evidence_at_close
            .as_ref()
            .and_then(|counts| counts.get(id));
        if let Some(at_close) = at_close {
            let at_close = match at_close {
                Value::Number(n) => *n,
                Value::Null => 0.0,
                Value::Bool(b) => f64::from(u8::from(*b)),
                Value::String(s) => to_number(&s.to_string_lossy()),
                _ => f64::NAN,
            };
            // A count at close that is no number lets nothing new in.
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            let unchanged = !(evidence > at_close);
            return Ok(unchanged.then_some(closed));
        }
        closed
            .source_evidence_at_close
            .get_or_insert_default()
            .insert(id, Value::Number(evidence));
        self.repository.save(&closed)?;
        Ok(Some(closed))
    }
}

fn determine_artifact_kind(instinct: &Instinct) -> RuntimeArtifactKind {
    if matches!(
        instinct.r#type,
        InstinctType::ToolUsage | InstinctType::ToolChain | InstinctType::Verification
    ) {
        RuntimeArtifactKind::Workflow
    } else if looks_like_knowledge_patch(instinct) {
        RuntimeArtifactKind::KnowledgePatch
    } else {
        RuntimeArtifactKind::Skill
    }
}

thread_local! {
    static KNOWLEDGE: RefCell<Option<sb_js::Regex>> = RefCell::new(sb_js::Regex::new(
        r"(provider|model|tool|setup|doctor|config|project|workspace|unity|embedding|rag|memory|channel|routing|portal)",
        "",
    ).ok());
}

/// `name trigger action-text`, the text both the kind and the patterns are read from.
fn searchable(instinct: &Instinct) -> JsString {
    let mut out = instinct.name.clone();
    out.push_str(" ");
    out.push(&instinct.trigger_pattern);
    out.push_str(" ");
    out.push(&extract_action_text(&instinct.action));
    out
}

fn looks_like_knowledge_patch(instinct: &Instinct) -> bool {
    let text = lower(&searchable(instinct));
    let contextual = instinct.context_conditions.iter().any(|c| {
        matches!(
            c.r#type,
            ContextConditionType::ProjectType
                | ContextConditionType::Language
                | ContextConditionType::Custom
                | ContextConditionType::ToolName
        )
    });
    contextual
        && KNOWLEDGE.with_borrow_mut(|re| {
            re.as_mut()
                .is_some_and(|re| re.test_js(&text).unwrap_or(false))
        })
}

fn infer_task_types(instinct: &Instinct) -> [TaskType; 3] {
    use TaskType::{Analysis, CodeGeneration, CodeReview, Debugging, Refactoring};
    match instinct.r#type {
        InstinctType::ToolUsage | InstinctType::ToolChain => {
            [CodeGeneration, Refactoring, Debugging]
        }
        InstinctType::Verification => [CodeReview, Analysis, Debugging],
        InstinctType::Optimization => [Analysis, Refactoring, CodeGeneration],
        InstinctType::Correction => [Analysis, CodeReview, Debugging],
        _ => [Debugging, CodeGeneration, Refactoring],
    }
}

fn build_task_patterns(instinct: &Instinct) -> Vec<JsString> {
    tokenize(&searchable(instinct))
        .into_iter()
        .take(12)
        .map(JsString::from)
        .collect()
}

fn required_tool_names(instinct: &Instinct) -> Vec<String> {
    let from_context = instinct
        .context_conditions
        .iter()
        .filter(|c| c.r#type == ContextConditionType::ToolName && c.r#match == MatchMode::Include)
        .map(|c| lower(&trimmed(&c.value)))
        .filter(|v| !v.is_empty());
    let mut names: Vec<JsString> = Vec::new();
    for name in from_context.chain(extract_action_tool_names(&instinct.action)) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.iter().map(JsString::to_string_lossy).collect()
}

fn required_capabilities(kind: &RuntimeArtifactKind) -> Vec<String> {
    let names: &[&str] = match kind {
        RuntimeArtifactKind::Workflow => &["tool-calling"],
        RuntimeArtifactKind::KnowledgePatch => &["reasoning", "long-context"],
        _ => &["reasoning"],
    };
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn text(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

fn build_description(instinct: &Instinct, kind: &RuntimeArtifactKind) -> JsString {
    let opening = match kind {
        RuntimeArtifactKind::Workflow => "Reusable execution/review workflow for ",
        RuntimeArtifactKind::KnowledgePatch => "Durable operational knowledge patch for ",
        _ => "Reusable tactic derived from ",
    };
    trimmed(&text(&[
        &opening.into(),
        &instinct.name,
        &". ".into(),
        &extract_action_text(&instinct.action),
    ]))
}

fn build_guidance(instinct: &Instinct, kind: &RuntimeArtifactKind) -> JsString {
    let action = extract_action_text(&instinct.action);
    let trigger = trimmed(&instinct.trigger_pattern);
    match kind {
        RuntimeArtifactKind::Workflow => text(&[
            &"Use this ordered workflow when the task resembles \"".into(),
            &trigger,
            &"\": ".into(),
            &action,
        ]),
        RuntimeArtifactKind::KnowledgePatch => text(&[
            &"Apply this factual correction when relevant: ".into(),
            &action,
        ]),
        _ => text(&[
            &"Preferred tactic for tasks resembling \"".into(),
            &trigger,
            &"\": ".into(),
            &action,
        ]),
    }
}

fn default_stats() -> RuntimeArtifactStats {
    RuntimeArtifactStats {
        exposure_count: Some(0.0),
        exposed_clean_count: Some(0.0),
        ..Default::default()
    }
}
