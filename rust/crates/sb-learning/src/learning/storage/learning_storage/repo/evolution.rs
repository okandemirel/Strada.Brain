//! The `runtime_artifacts` table.

use sb_contracts::learning::types::{
    RuntimeArtifact, RuntimeArtifactKind, RuntimeArtifactOwnerScope, RuntimeArtifactState,
};
use sb_js::json::{self, Object, Value};

use super::super::ownership::{Ownership, parse_id_list_or_empty};
use super::super::{LearningStorage, Result, rows};
use super::instinct::{placeholders, stringified};
use crate::learning::storage::json_records as records;

const UPSERT: &str = "
      INSERT INTO runtime_artifacts
      (id, kind, state, name, description, guidance, task_types, task_patterns, project_world_fingerprint,
       required_tool_names, required_capabilities, source_instinct_ids, source_trajectory_ids, stats,
       shadow_activated_at, promoted_at, rejected_at, retired_at, last_state_reason, owner_scope, owner_user_id,
       source_evidence_at_close, created_at, updated_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET
        kind = excluded.kind,
        state = excluded.state,
        name = excluded.name,
        description = excluded.description,
        guidance = excluded.guidance,
        task_types = excluded.task_types,
        task_patterns = excluded.task_patterns,
        project_world_fingerprint = excluded.project_world_fingerprint,
        required_tool_names = excluded.required_tool_names,
        required_capabilities = excluded.required_capabilities,
        source_instinct_ids = excluded.source_instinct_ids,
        source_trajectory_ids = excluded.source_trajectory_ids,
        stats = excluded.stats,
        shadow_activated_at = excluded.shadow_activated_at,
        promoted_at = excluded.promoted_at,
        rejected_at = excluded.rejected_at,
        retired_at = excluded.retired_at,
        last_state_reason = excluded.last_state_reason,
        owner_scope = excluded.owner_scope,
        owner_user_id = excluded.owner_user_id,
        source_evidence_at_close = excluded.source_evidence_at_close,
        created_at = excluded.created_at,
        updated_at = excluded.updated_at
    ";

/// Whose prompt a list of artifacts is for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtifactVisibility {
    pub user_id: Option<String>,
}

/// The options of `getRuntimeArtifacts`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtifactFilter {
    pub states: Option<Vec<RuntimeArtifactState>>,
    pub kinds: Option<Vec<RuntimeArtifactKind>>,
    pub limit: Option<f64>,
    /// Present, only public artifacts and the user's own come back.
    pub visibility: Option<ArtifactVisibility>,
}

/// A stored evidence snapshot; anything unreadable reads as none recorded.
fn parse_evidence_counts(raw: Option<&Value>) -> Option<Object> {
    let raw = raw.and_then(Value::as_str).filter(|s| !s.is_empty())?;
    let parsed = json::parse_js(raw).ok()?;
    let mut counts = Object::new();
    for (id, value) in parsed.as_object()?.iter() {
        // `counts["__proto__"] = n` sets nothing.
        if let Some(n) = value.as_number().filter(|n| n.is_finite())
            && *id != "__proto__"
        {
            counts.insert(id.clone(), Value::Number(n));
        }
    }
    Some(counts)
}

fn row_to_runtime_artifact(row: &Object) -> Result<RuntimeArtifact> {
    let task_types = records::strings(Some(&rows::parse(row, "task_types")?));
    let task_patterns = records::texts(Some(&rows::parse(row, "task_patterns")?));
    let required_tool_names = records::strings(Some(&rows::parse(row, "required_tool_names")?));
    let required_capabilities = records::strings(Some(&rows::parse(row, "required_capabilities")?));
    let stats = records::artifact_stats(&rows::parse(row, "stats")?);
    Ok(RuntimeArtifact {
        id: rows::text(row, "id"),
        kind: rows::text(row, "kind").as_str().into(),
        state: rows::text(row, "state").as_str().into(),
        name: rows::jstext(row, "name"),
        description: rows::jstext(row, "description"),
        guidance: rows::jstext(row, "guidance"),
        task_types,
        task_patterns,
        project_world_fingerprint: rows::optional_text(row, "project_world_fingerprint"),
        required_tool_names,
        required_capabilities,
        source_instinct_ids: parse_id_list_or_empty(row.get("source_instinct_ids")),
        source_trajectory_ids: parse_id_list_or_empty(row.get("source_trajectory_ids")),
        stats,
        shadow_activated_at: rows::filled_number(row, "shadow_activated_at"),
        promoted_at: rows::filled_number(row, "promoted_at"),
        rejected_at: rows::filled_number(row, "rejected_at"),
        retired_at: rows::filled_number(row, "retired_at"),
        last_state_reason: rows::optional_jstext(row, "last_state_reason"),
        owner_scope: Some(
            rows::optional_text(row, "owner_scope")
                .as_deref()
                .unwrap_or("unknown")
                .into(),
        ),
        owner_user_id: rows::optional_text(row, "owner_user_id"),
        source_evidence_at_close: parse_evidence_counts(row.get("source_evidence_at_close")),
        created_at: rows::number(row, "created_at"),
        updated_at: rows::number(row, "updated_at"),
    })
}

fn row_artifacts(found: &[Object]) -> Result<Vec<RuntimeArtifact>> {
    found.iter().map(row_to_runtime_artifact).collect()
}

impl LearningStorage {
    pub fn upsert_runtime_artifact(&self, artifact: &RuntimeArtifact) -> Result<()> {
        self.ensure_connection()?;
        // The caller states the ownership, or the source instincts give it.
        let ownership = match &artifact.owner_scope {
            Some(scope) => Ownership {
                scope: scope.clone(),
                owner_user_id: artifact.owner_user_id.clone().filter(|u| !u.is_empty()),
            },
            None => self.derive_runtime_artifact_ownership(&artifact.source_instinct_ids, false)?,
        };
        let values = vec![
            artifact.id.as_str().into(),
            artifact.kind.as_str().into(),
            artifact.state.as_str().into(),
            Value::String(artifact.name.clone()),
            Value::String(artifact.description.clone()),
            Value::String(artifact.guidance.clone()),
            stringified(records::string_array(&artifact.task_types))?,
            stringified(records::text_array(&artifact.task_patterns))?,
            rows::optional(artifact.project_world_fingerprint.as_deref()),
            stringified(records::string_array(&artifact.required_tool_names))?,
            stringified(records::string_array(&artifact.required_capabilities))?,
            stringified(records::string_array(&artifact.source_instinct_ids))?,
            stringified(records::string_array(&artifact.source_trajectory_ids))?,
            stringified(records::artifact_stats_value(&artifact.stats))?,
            rows::optional(artifact.shadow_activated_at),
            rows::optional(artifact.promoted_at),
            rows::optional(artifact.rejected_at),
            rows::optional(artifact.retired_at),
            rows::optional(artifact.last_state_reason.clone().map(Value::String)),
            ownership_scope(&ownership.scope),
            rows::optional(ownership.owner_user_id),
            match &artifact.source_evidence_at_close {
                Some(counts) => stringified(Value::Object(counts.clone()))?,
                None => Value::Null,
            },
            Value::Number(artifact.created_at),
            Value::Number(artifact.updated_at),
        ];
        self.run(UPSERT, values)?;
        Ok(())
    }

    pub fn get_runtime_artifact(&self, id: &str) -> Result<Option<RuntimeArtifact>> {
        self.ensure_connection()?;
        self.get(
            "SELECT * FROM runtime_artifacts WHERE id = ?",
            vec![id.into()],
        )?
        .map(|row| row_to_runtime_artifact(&row))
        .transpose()
    }

    /// The last updated artifact made from an instinct.
    pub fn get_runtime_artifact_by_source_instinct(
        &self,
        instinct_id: &str,
        kind: Option<&RuntimeArtifactKind>,
        states: Option<&[RuntimeArtifactState]>,
    ) -> Result<Option<RuntimeArtifact>> {
        self.ensure_connection()?;
        let mut sql = "
      SELECT * FROM runtime_artifacts
      WHERE EXISTS (
        SELECT 1 FROM json_each(source_instinct_ids)
        WHERE json_each.value = ?
      )
    "
        .to_owned();
        let mut params: Vec<Value> = vec![instinct_id.into()];
        if let Some(kind) = kind.filter(|k| !k.as_str().is_empty()) {
            sql.push_str(" AND kind = ?");
            params.push(kind.as_str().into());
        }
        if let Some(states) = states.filter(|s| !s.is_empty()) {
            sql.push_str(&format!(" AND state IN ({})", placeholders(states.len())));
            params.extend(states.iter().map(|s| Value::from(s.as_str())));
        }
        sql.push_str(" ORDER BY updated_at DESC LIMIT 1");
        self.get(sql, params)?
            .map(|row| row_to_runtime_artifact(&row))
            .transpose()
    }

    /// The artifacts matching a filter, the last updated first.
    pub fn get_runtime_artifacts(&self, options: &ArtifactFilter) -> Result<Vec<RuntimeArtifact>> {
        self.ensure_connection()?;
        let mut sql = "SELECT * FROM runtime_artifacts WHERE 1=1".to_owned();
        let mut params: Vec<Value> = Vec::new();
        if let Some(visibility) = &options.visibility {
            let user_id = visibility.user_id.as_deref().map(sb_js::trim);
            match user_id.filter(|u| !u.is_empty()) {
                Some(user_id) => {
                    sql.push_str(" AND (COALESCE(owner_scope, 'unknown') = 'public' OR (COALESCE(owner_scope, 'unknown') = 'user' AND owner_user_id = ?))");
                    params.push(user_id.into());
                }
                None => sql.push_str(" AND COALESCE(owner_scope, 'unknown') = 'public'"),
            }
        }
        if let Some(states) = options.states.as_ref().filter(|s| !s.is_empty()) {
            sql.push_str(&format!(" AND state IN ({})", placeholders(states.len())));
            params.extend(states.iter().map(|s| Value::from(s.as_str())));
        }
        if let Some(kinds) = options.kinds.as_ref().filter(|k| !k.is_empty()) {
            sql.push_str(&format!(" AND kind IN ({})", placeholders(kinds.len())));
            params.extend(kinds.iter().map(|k| Value::from(k.as_str())));
        }
        sql.push_str(" ORDER BY updated_at DESC");
        if let Some(limit) = options.limit {
            sql.push_str(" LIMIT ?");
            params.push(Value::Number(limit));
        }
        row_artifacts(&self.all(sql, params)?)
    }

    /// Every artifact made from an instinct, whatever its state.
    pub fn get_runtime_artifacts_by_source_instinct(
        &self,
        instinct_id: &str,
    ) -> Result<Vec<RuntimeArtifact>> {
        Ok(self
            .get_stored_artifacts_by_source_instinct(instinct_id)?
            .into_iter()
            .map(|(artifact, _)| artifact)
            .collect())
    }

    /// The same, each with `retired_at`, `rejected_at` and `updated_at` as the row holds them.
    pub fn get_stored_artifacts_by_source_instinct(
        &self,
        instinct_id: &str,
    ) -> Result<Vec<(RuntimeArtifact, [Value; 3])>> {
        self.ensure_connection()?;
        let rows = self.all(
            "
      SELECT * FROM runtime_artifacts
      WHERE EXISTS (SELECT 1 FROM json_each(source_instinct_ids) WHERE json_each.value = ?)
      ORDER BY updated_at DESC
    ",
            vec![instinct_id.into()],
        )?;
        let stored = rows.iter().map(|row| {
            ["retired_at", "rejected_at", "updated_at"]
                .map(|key| row.get(key).cloned().unwrap_or_default())
        });
        Ok(row_artifacts(&rows)?.into_iter().zip(stored).collect())
    }
}

fn ownership_scope(scope: &RuntimeArtifactOwnerScope) -> Value {
    scope.as_str().into()
}
