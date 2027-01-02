//! The `instincts` table.

use sb_contracts::core::event_bus::LearningEvent;
use sb_contracts::learning::types::{
    Instinct, InstinctAgeExpiredEvent, InstinctStatus, InstinctType, MS_PER_DAY, ScopeFilterMode,
    TrustLevel,
};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_rt::{Emit, date_now};

use super::super::ownership::{NOT_BOOKKEEPING_S, narrowest_scope_subqueries, ownership_clause};
use super::super::{LearningStorage, LearningStorageError, Result, rows};
use crate::learning::storage::json_records as records;

pub(in super::super) const INSERT_INSTINCT: &str = "
        INSERT INTO instincts
        (id, name, type, status, confidence, trigger_pattern, action, context_conditions, stats, embedding, created_at, updated_at, evolved_to, source_trajectory_ids, tags, bayesian_alpha, bayesian_beta, cooling_started_at, cooling_failures, origin_session_id, origin_boot_count, cross_session_hit_count, migrated_at, trust_level, seed)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ";

pub(in super::super) const UPDATE_INSTINCT: &str = "
        UPDATE instincts SET
          name = ?, type = ?, status = ?, confidence = ?, trigger_pattern = ?,
          action = ?, context_conditions = ?, stats = ?, updated_at = ?, evolved_to = ?,
          source_trajectory_ids = ?, tags = ?, bayesian_alpha = ?, bayesian_beta = ?, cooling_started_at = ?, cooling_failures = ?,
          origin_session_id = ?, origin_boot_count = ?, cross_session_hit_count = ?, migrated_at = ?,
          trust_level = ?, seed = ?
        WHERE id = ?
      ";

pub(in super::super) const LIST_INSTINCTS: &str =
    "SELECT * FROM instincts WHERE status = ? ORDER BY confidence DESC";

/// The age of a rule is that of its last use or evidence; seeds and permanent rules are exempt.
const AGE_EXEMPT_OR_RECENT: &str =
    "(MAX(i.created_at, i.updated_at) >= ? OR i.status = 'permanent' OR COALESCE(i.seed, 0) = 1)";

pub(in super::super) fn get_instinct_sql() -> String {
    format!(
        "SELECT i.*, {} FROM instincts i WHERE i.id = ?",
        narrowest_scope_subqueries()
    )
}

pub(super) fn stringified(value: Value) -> Result<Value> {
    Ok(json::stringify(&value)?.into())
}

/// The values an insert and an update share: from `name` to `stats`.
fn head_values(instinct: &Instinct) -> Result<Vec<Value>> {
    Ok(vec![
        Value::String(instinct.name.clone()),
        instinct.r#type.as_str().into(),
        instinct.status.as_str().into(),
        Value::Number(instinct.confidence),
        Value::String(instinct.trigger_pattern.clone()),
        Value::String(instinct.action.clone()),
        stringified(records::context_conditions_value(
            &instinct.context_conditions,
        ))?,
        stringified(records::instinct_stats_value(&instinct.stats))?,
    ])
}

/// The values an insert and an update share: from `evolved_to` to `seed`.
fn tail_values(instinct: &Instinct) -> Result<Vec<Value>> {
    let number = |n: Option<f64>| rows::optional(n);
    Ok(vec![
        rows::optional(instinct.evolved_to.as_deref()),
        stringified(records::string_array(&instinct.source_trajectory_ids))?,
        stringified(records::text_array(&instinct.tags))?,
        number(instinct.bayesian_alpha),
        number(instinct.bayesian_beta),
        number(instinct.cooling_started_at),
        Value::Number(instinct.cooling_failures.unwrap_or(0.0)),
        rows::optional(instinct.origin_session_id.as_deref()),
        number(instinct.origin_boot_count),
        Value::Number(instinct.cross_session_hit_count.unwrap_or(0.0)),
        number(instinct.migrated_at),
        instinct
            .trust_level
            .as_ref()
            .map_or("new", TrustLevel::as_str)
            .into(),
        Value::Number(if instinct.seed == Some(true) {
            1.0
        } else {
            0.0
        }),
    ])
}

/// `rowToInstinct`. The factor columns are not read.
pub(in super::super) fn row_to_instinct(row: &Object) -> Result<Instinct> {
    let context_conditions = records::context_conditions(&rows::parse(row, "context_conditions")?);
    let stats = records::instinct_stats(&rows::parse(row, "stats")?);
    let source_trajectory_ids = rows::parse_filled(row, "source_trajectory_ids")?
        .map(|v| records::strings(Some(&v)))
        .unwrap_or_default();
    let tags = rows::parse_filled(row, "tags")?
        .map(|v| records::texts(Some(&v)))
        .unwrap_or_default();
    let embedding = rows::parse_filled(row, "embedding")?
        .filter(|v| !matches!(v, Value::Null))
        .map(|v| records::numbers(&v));
    Ok(Instinct {
        id: rows::text(row, "id"),
        name: rows::jstext(row, "name"),
        r#type: InstinctType::from(rows::text(row, "type").as_str()),
        status: InstinctStatus::from(rows::text(row, "status").as_str()),
        confidence: rows::number(row, "confidence"),
        trigger_pattern: rows::jstext(row, "trigger_pattern"),
        action: rows::jstext(row, "action"),
        context_conditions,
        stats,
        created_at: rows::number(row, "created_at"),
        updated_at: rows::number(row, "updated_at"),
        evolved_to: rows::filled_text(row, "evolved_to"),
        source_trajectory_ids,
        tags,
        embedding,
        bayesian_alpha: rows::optional_number(row, "bayesian_alpha"),
        bayesian_beta: rows::optional_number(row, "bayesian_beta"),
        cooling_started_at: rows::filled_number(row, "cooling_started_at"),
        cooling_failures: rows::optional_number(row, "cooling_failures"),
        origin_session_id: rows::optional_text(row, "origin_session_id"),
        origin_boot_count: rows::optional_number(row, "origin_boot_count"),
        cross_session_hit_count: Some(
            rows::optional_number(row, "cross_session_hit_count").unwrap_or(0.0),
        ),
        migrated_at: rows::filled_number(row, "migrated_at"),
        factor_recency: None,
        factor_consistency: None,
        factor_scope_breadth: None,
        factor_user_validation: None,
        factor_cross_session: None,
        trust_level: rows::optional_text(row, "trust_level").map(|t| t.as_str().into()),
        seed: rows::filled_number(row, "seed").map(|_| true),
        scope_type: rows::optional_text(row, "scope_type").map(|t| t.as_str().into()),
        user_id: rows::optional_text(row, "user_id"),
    })
}

fn row_instincts(found: &[Object]) -> Result<Vec<Instinct>> {
    found.iter().map(row_to_instinct).collect()
}

/// The identity a retrieval is for; `user_id` `None` is nobody in particular.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Visibility {
    pub user_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InstinctFilter {
    pub status: Option<InstinctStatus>,
    pub r#type: Option<InstinctType>,
    pub min_confidence: Option<f64>,
    pub visible_to: Option<Visibility>,
    pub with_embedding: Option<bool>,
}

/// Where a rule came from, as its row holds it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredOrigin {
    pub created_at: Value,
    pub updated_at: Value,
    pub source_trajectory_ids: Value,
}

/// The options of `getInstinctsForScope`.
pub struct ScopeQuery<'a> {
    pub project_path: String,
    pub scope_filter: ScopeFilterMode,
    pub max_age_days: Option<f64>,
    pub status: Option<Vec<InstinctStatus>>,
    pub min_confidence: Option<f64>,
    pub user_id: Option<String>,
    pub event_bus: Option<&'a dyn Emit<LearningEvent>>,
    pub with_embedding: Option<bool>,
}

impl<'a> ScopeQuery<'a> {
    pub fn new(project_path: impl Into<String>, scope_filter: ScopeFilterMode) -> Self {
        ScopeQuery {
            project_path: project_path.into(),
            scope_filter,
            max_age_days: None,
            status: None,
            min_confidence: None,
            user_id: None,
            event_bus: None,
            with_embedding: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RetireOptions {
    pub reason: JsString,
    pub actor: JsString,
    pub quarantine: Option<bool>,
    pub now: Option<f64>,
}

/// What `retireInstinct` did.
#[derive(Clone, Debug, PartialEq)]
pub struct Retirement {
    pub ok: bool,
    pub detail: String,
    pub from: Option<InstinctStatus>,
    pub to: Option<InstinctStatus>,
    pub retired_artifacts: Vec<String>,
}

/// The `AND s.project_path` part of a scope filter.
fn scope_condition(filter: ScopeFilterMode, project_path: &str) -> (&'static str, Vec<Value>) {
    match filter {
        ScopeFilterMode::ProjectOnly => (" AND s.project_path = ?", vec![project_path.into()]),
        ScopeFilterMode::ProjectAndUniversal => (
            " AND (s.project_path = ? OR s.project_path = '*')",
            vec![project_path.into()],
        ),
        ScopeFilterMode::All => ("", Vec::new()),
    }
}

pub(super) fn placeholders(count: usize) -> String {
    vec!["?"; count].join(",")
}

impl LearningStorage {
    /// Creates an instinct, with a scope row when a project path is given.
    pub fn create_instinct(&self, instinct: &Instinct, project_path: Option<&str>) -> Result<()> {
        self.ensure_connection()?;
        self.get_statement("insertInstinct")?;
        let mut values = vec![instinct.id.as_str().into()];
        values.extend(head_values(instinct)?);
        values.push(match &instinct.embedding {
            Some(embedding) => stringified(records::number_array(embedding))?,
            None => Value::Null,
        });
        values.push(Value::Number(instinct.created_at));
        values.push(Value::Number(instinct.updated_at));
        values.extend(tail_values(instinct)?);
        self.run(INSERT_INSTINCT, values)?;

        if let Some(project_path) = project_path.filter(|p| !p.is_empty()) {
            self.run(
                "INSERT OR IGNORE INTO instinct_scopes (instinct_id, project_path, created_at, scope_type, user_id) VALUES (?, ?, ?, ?, ?)",
                vec![
                    instinct.id.as_str().into(),
                    project_path.into(),
                    Value::Number(date_now()),
                    instinct
                        .scope_type
                        .as_ref()
                        .map_or("project", |s| s.as_str())
                        .into(),
                    rows::optional(instinct.user_id.as_deref()),
                ],
            )?;
        }
        Ok(())
    }

    pub fn get_instinct(&self, id: &str) -> Result<Option<Instinct>> {
        self.ensure_connection()?;
        self.get_statement("getInstinct")?;
        self.get(get_instinct_sql(), vec![id.into()])?
            .map(|row| row_to_instinct(&row))
            .transpose()
    }

    /// What the typed instinct cannot hold where a row holds something else: its times as they are,
    /// and `row.source_trajectory_ids ? JSON.parse(..) : undefined`, `[]` for none.
    pub fn get_stored_origin(&self, id: &str) -> Result<Option<StoredOrigin>> {
        let Some(row) = self.get(get_instinct_sql(), vec![id.into()])? else {
            return Ok(None);
        };
        let listed = rows::parse_filled(&row, "source_trajectory_ids")?;
        Ok(Some(StoredOrigin {
            created_at: row.get("created_at").cloned().unwrap_or_default(),
            updated_at: row.get("updated_at").cloned().unwrap_or_default(),
            source_trajectory_ids: listed
                .filter(|v| !matches!(v, Value::Null))
                .unwrap_or_else(|| Value::Array(Vec::new())),
        }))
    }

    pub fn update_instinct(&self, instinct: &Instinct) -> Result<()> {
        self.ensure_connection()?;
        self.get_statement("updateInstinct")?;
        let mut values = head_values(instinct)?;
        values.push(Value::Number(date_now()));
        values.extend(tail_values(instinct)?);
        values.push(instinct.id.as_str().into());
        self.run(UPDATE_INSTINCT, values)?;
        Ok(())
    }

    /// The instincts matching a filter, the most confident first.
    pub fn get_instincts(&self, options: &InstinctFilter) -> Result<Vec<Instinct>> {
        self.ensure_connection()?;
        let mut sql = format!(
            "SELECT {}, {} FROM instincts i WHERE 1=1",
            self.instinct_columns(options.with_embedding)?,
            narrowest_scope_subqueries()
        );
        let mut params: Vec<Value> = Vec::new();
        if let Some(status) = options.status.as_ref().filter(|s| !s.as_str().is_empty()) {
            sql.push_str(" AND i.status = ?");
            params.push(status.as_str().into());
        }
        if let Some(kind) = options.r#type.as_ref().filter(|t| !t.as_str().is_empty()) {
            sql.push_str(" AND i.type = ?");
            params.push(kind.as_str().into());
        }
        if let Some(min) = options.min_confidence {
            sql.push_str(" AND i.confidence >= ?");
            params.push(Value::Number(min));
        }
        if let Some(visible_to) = &options.visible_to {
            let (clause, owner) = ownership_clause(visible_to.user_id.as_deref());
            sql.push_str(&clause);
            params.extend(owner);
        }
        sql.push_str(" ORDER BY i.confidence DESC");
        row_instincts(&self.all(sql, params)?)
    }

    /// Marks an instinct as seen at `at` (now when `None`).
    pub fn touch_instinct(&self, id: &str, at: Option<f64>) -> Result<()> {
        let at = at.unwrap_or_else(date_now);
        self.ensure_connection()?;
        self.run(
            "UPDATE instincts SET updated_at = MAX(updated_at, ?) WHERE id = ?",
            vec![Value::Number(at), id.into()],
        )?;
        Ok(())
    }

    /// `i.*`, or every column but `embedding`.
    fn instinct_columns(&self, with_embedding: Option<bool>) -> Result<String> {
        if with_embedding.unwrap_or(true) {
            return Ok("i.*".to_owned());
        }
        if let Some(columns) = self.inner.instinct_columns_no_embedding.borrow().as_ref() {
            return Ok(columns.clone());
        }
        let columns = self
            .all("PRAGMA table_info(instincts)", Vec::new())?
            .iter()
            .map(|c| rows::text(c, "name"))
            .filter(|name| name != "embedding")
            .map(|name| format!("i.\"{name}\""))
            .collect::<Vec<_>>()
            .join(", ");
        self.inner
            .instinct_columns_no_embedding
            .replace(Some(columns.clone()));
        Ok(columns)
    }

    pub fn update_instinct_embedding(&self, id: &str, embedding: &[f64]) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "UPDATE instincts SET embedding = ?, updated_at = ? WHERE id = ?",
            vec![
                stringified(records::number_array(embedding))?,
                Value::Number(date_now()),
                id.into(),
            ],
        )?;
        Ok(())
    }

    /// The instincts of a project scope, by age and status.
    pub fn get_instincts_for_scope(&self, options: &ScopeQuery<'_>) -> Result<Vec<Instinct>> {
        self.ensure_connection()?;
        let status: Vec<Value> = match &options.status {
            Some(status) => status.iter().map(|s| s.as_str().into()).collect(),
            None => vec!["active".into(), "proposed".into(), "permanent".into()],
        };
        let (owner_sql, owner_params) = ownership_clause(options.user_id.as_deref());

        if let (Some(max_age_days), Some(event_bus)) = (options.max_age_days, options.event_bus) {
            // Never blocks the retrieval.
            let _ = self.emit_age_expired(
                options,
                max_age_days,
                event_bus,
                &status,
                &owner_sql,
                &owner_params,
            );
        }

        let mut sql = format!(
            "SELECT DISTINCT {}, {} FROM instincts i INNER JOIN instinct_scopes s ON i.id = s.instinct_id WHERE {NOT_BOOKKEEPING_S}",
            self.instinct_columns(options.with_embedding)?,
            narrowest_scope_subqueries()
        );
        let (scope_sql, mut params) = scope_condition(options.scope_filter, &options.project_path);
        sql.push_str(scope_sql);
        sql.push_str(&owner_sql);
        params.extend(owner_params);
        if let Some(max_age_days) = options.max_age_days {
            let cutoff = date_now() - (max_age_days * 24.0 * 60.0 * 60.0 * 1000.0);
            sql.push_str(" AND ");
            sql.push_str(AGE_EXEMPT_OR_RECENT);
            params.push(Value::Number(cutoff));
        }
        sql.push_str(&format!(
            " AND i.status IN ({})",
            placeholders(status.len())
        ));
        params.extend(status);
        if let Some(min) = options.min_confidence {
            sql.push_str(" AND i.confidence >= ?");
            params.push(Value::Number(min));
        }
        sql.push_str(" ORDER BY i.confidence DESC");
        row_instincts(&self.all(sql, params)?)
    }

    fn emit_age_expired(
        &self,
        options: &ScopeQuery<'_>,
        max_age_days: f64,
        event_bus: &dyn Emit<LearningEvent>,
        status: &[Value],
        owner_sql: &str,
        owner_params: &[Value],
    ) -> Result<()> {
        let cutoff = date_now() - (max_age_days * 24.0 * 60.0 * 60.0 * 1000.0);
        let mut sql = format!(
            "SELECT DISTINCT i.* FROM instincts i
          INNER JOIN instinct_scopes s ON i.id = s.instinct_id
          WHERE NOT {AGE_EXEMPT_OR_RECENT} AND {NOT_BOOKKEEPING_S}"
        );
        let mut params = vec![Value::Number(cutoff)];
        let (scope_sql, scope_params) =
            scope_condition(options.scope_filter, &options.project_path);
        sql.push_str(scope_sql);
        params.extend(scope_params);
        sql.push_str(owner_sql);
        params.extend_from_slice(owner_params);
        sql.push_str(&format!(
            " AND i.status IN ({})",
            placeholders(status.len())
        ));
        params.extend_from_slice(status);
        for row in self.all(sql, params)? {
            let last = rows::number(&row, "created_at").max(rows::number(&row, "updated_at"));
            let age_days = ((date_now() - last) / MS_PER_DAY).floor();
            event_bus.emit(&LearningEvent::InstinctAgeExpired(
                InstinctAgeExpiredEvent {
                    instinct_id: rows::text(&row, "id"),
                    age_days,
                    max_age_days,
                    timestamp: date_now(),
                },
            ));
        }
        Ok(())
    }

    /// The winner keeps its data and takes the loser's scopes; the loser is deprecated.
    pub fn merge_instincts(&self, winner_id: &str, loser_id: &str) -> Result<()> {
        self.ensure_connection()?;
        let loser = self.get_instinct(loser_id)?;
        let now = date_now();
        self.transaction(|| {
            self.run(
                "INSERT OR IGNORE INTO instinct_scopes (instinct_id, project_path, created_at, scope_type, user_id) SELECT ?, project_path, created_at, scope_type, user_id FROM instinct_scopes WHERE instinct_id = ?",
                vec![winner_id.into(), loser_id.into()],
            )?;
            self.run(
                "UPDATE instincts SET status = 'deprecated', evolved_to = ?, updated_at = ? WHERE id = ?",
                vec![winner_id.into(), Value::Number(now), loser_id.into()],
            )?;
            if let Some(loser) = &loser {
                self.log_transition(
                    loser_id,
                    loser,
                    "deprecated",
                    format!("Superseded by {winner_id}: merged as a duplicate and soft-retired")
                        .into(),
                    now,
                )?;
            }
            Ok(())
        })
    }

    /// The lifecycle row of a transition out of what `before` holds.
    fn log_transition(
        &self,
        instinct_id: &str,
        before: &Instinct,
        to: &str,
        reason: Value,
        now: f64,
    ) -> Result<()> {
        self.run(
            "
          INSERT INTO instinct_lifecycle_log
          (instinct_id, from_status, to_status, reason, confidence_at_transition, bayesian_alpha, bayesian_beta, observation_count, timestamp)
          VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
        ",
            vec![
                instinct_id.into(),
                before.status.as_str().into(),
                to.into(),
                reason,
                Value::Number(before.confidence),
                Value::Number(before.bayesian_alpha.unwrap_or(1.0)),
                Value::Number(before.bayesian_beta.unwrap_or(1.0)),
                Value::Number(before.stats.times_applied + before.stats.times_failed),
                Value::Number(now),
            ],
        )?;
        Ok(())
    }

    /// Each instinct's applications plus failures; unknown ids are left out.
    pub fn instinct_evidence_counts(&self, instinct_ids: &[String]) -> Result<Object> {
        let mut counts = Object::new();
        for id in instinct_ids {
            if let Some(instinct) = self.get_instinct(id)?
                && id != "__proto__"
            {
                // `counts["__proto__"] = n` sets nothing.
                counts.insert(
                    id.as_str(),
                    Value::Number(instinct.stats.times_applied + instinct.stats.times_failed),
                );
            }
        }
        Ok(counts)
    }

    /// Deprecates or quarantines an instinct, retires its artifacts and logs it, in one
    /// transaction.
    pub fn retire_instinct(
        &self,
        instinct_id: &str,
        options: &RetireOptions,
    ) -> Result<Retirement> {
        self.ensure_connection()?;
        let refused = |detail: String, from, to| Retirement {
            ok: false,
            detail,
            from,
            to,
            retired_artifacts: Vec::new(),
        };
        let Some(instinct) = self.get_instinct(instinct_id)? else {
            return Ok(refused(
                format!("no instinct with id {instinct_id}"),
                None,
                None,
            ));
        };
        let to = if options.quarantine == Some(true) {
            InstinctStatus::Quarantined
        } else {
            InstinctStatus::Deprecated
        };
        if instinct.status == to {
            let detail = format!("{instinct_id} is already {to} — nothing changed");
            return Ok(refused(detail, Some(instinct.status), Some(to)));
        }
        let now = options.now.unwrap_or_else(date_now);
        let mut reason = JsString::from("Retired by ");
        reason.push(&options.actor);
        reason.push_str(": ");
        reason.push(&options.reason);
        let reason = reason.slice(0, Some(500));
        let artifacts: Vec<_> = self
            .get_runtime_artifacts_by_source_instinct(instinct_id)?
            .into_iter()
            .filter(|a| matches!(a.state.as_str(), "active" | "shadow"))
            .collect();
        self.transaction(|| {
            self.run(
                "UPDATE instincts SET status = ?, updated_at = ? WHERE id = ?",
                vec![to.as_str().into(), Value::Number(now), instinct_id.into()],
            )?;
            for artifact in &artifacts {
                let mut last = JsString::from("source instinct retired: ");
                last.push(&reason);
                let counts = self.instinct_evidence_counts(&artifact.source_instinct_ids)?;
                self.run(
                    "UPDATE runtime_artifacts SET state = 'retired', retired_at = ?, last_state_reason = ?, source_evidence_at_close = ?, updated_at = ? WHERE id = ?",
                    vec![
                        Value::Number(now),
                        Value::String(last.slice(0, Some(500))),
                        stringified(Value::Object(counts))?,
                        Value::Number(now),
                        artifact.id.as_str().into(),
                    ],
                )?;
            }
            self.log_transition(
                instinct_id,
                &instinct,
                to.as_str(),
                Value::String(reason.clone()),
                now,
            )
        })?;
        let mut detail = format!("{instinct_id}: {} → {to}", instinct.status);
        if !artifacts.is_empty() {
            detail.push_str(&format!(
                ", and {} generated artifact(s) retired with it",
                artifacts.len()
            ));
        }
        Ok(Retirement {
            ok: true,
            detail,
            from: Some(instinct.status),
            to: Some(to),
            retired_artifacts: artifacts.into_iter().map(|a| a.id).collect(),
        })
    }

    pub fn count_instincts(&self) -> Result<f64> {
        self.ensure_connection()?;
        let row = self.get("SELECT COUNT(*) as cnt FROM instincts", Vec::new())?;
        Ok(row.map_or(0.0, |r| rows::number(&r, "cnt")))
    }

    /// Deletes the least confident instincts of a status, never `keep_id`.
    pub fn delete_lowest_confidence_instincts(
        &self,
        status: &str,
        count: f64,
        keep_id: Option<&str>,
    ) -> Result<()> {
        if !["proposed", "active", "permanent", "deprecated", "evolved"].contains(&status) {
            return Err(LearningStorageError::InvalidStatus(status.to_owned()));
        }
        if count <= 0.0 {
            return Ok(());
        }
        self.ensure_connection()?;
        self.run(
            "
      DELETE FROM instincts WHERE id IN (
        SELECT id FROM instincts WHERE status = ? AND id != ? ORDER BY confidence ASC LIMIT ?
      )
    ",
            vec![
                status.into(),
                keep_id.unwrap_or("").into(),
                Value::Number(count),
            ],
        )?;
        Ok(())
    }

    /// The first instinct with a trigger pattern, optionally of one scope type.
    pub fn get_instinct_by_pattern(
        &self,
        pattern: &JsString,
        scope_type: Option<&str>,
    ) -> Result<Option<Instinct>> {
        self.ensure_connection()?;
        let pattern = Value::String(pattern.clone());
        let row = match scope_type.filter(|s| !s.is_empty()) {
            Some(scope_type) => self.get(
                format!(
                    "
        SELECT DISTINCT i.*, {} FROM instincts i
        INNER JOIN instinct_scopes s ON i.id = s.instinct_id
        WHERE i.trigger_pattern = ? AND s.scope_type = ?
        LIMIT 1
      ",
                    narrowest_scope_subqueries()
                ),
                vec![pattern, scope_type.into()],
            )?,
            None => self.get(
                "SELECT * FROM instincts WHERE trigger_pattern = ? LIMIT 1",
                vec![pattern],
            )?,
        };
        row.map(|row| row_to_instinct(&row)).transpose()
    }
}
