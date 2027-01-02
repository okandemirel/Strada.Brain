//! The `feedback` and `intervention_log` tables.

use sb_js::JsString;
use sb_js::json::{self, Value};

use super::super::{LearningStorage, Result, rows};

#[derive(Clone, Debug, PartialEq)]
pub struct FeedbackRecord {
    pub id: String,
    /// `thumbs_up`, `thumbs_down`, `teaching` or `correction`.
    pub r#type: String,
    pub user_id: Option<String>,
    pub instinct_ids: Option<JsString>,
    pub content: Option<JsString>,
    pub scope_type: Option<String>,
    pub source: Option<String>,
    pub created_at: f64,
}

/// A feedback row as `getFeedbackByInstinct` gives it.
pub type FeedbackByInstinct = FeedbackRecord;

#[derive(Clone, Debug, PartialEq)]
pub struct Intervention {
    pub id: String,
    pub instinct_id: String,
    pub tool_name: String,
    pub tier: String,
    pub action_taken: JsString,
    pub user_id: Option<String>,
    pub created_at: f64,
}

/// A row of the intervention log.
pub type InterventionLog = Intervention;

/// Escapes what `LIKE` reads as a wildcard.
fn escape_wildcards(text: &str) -> String {
    text.replace('%', "\\%").replace('_', "\\_")
}

impl LearningStorage {
    pub fn store_feedback(&self, record: &FeedbackRecord) -> Result<()> {
        self.ensure_connection()?;
        let text = |t: &Option<JsString>| rows::optional(t.clone().map(Value::String));
        self.run(
            "
      INSERT INTO feedback (id, type, user_id, instinct_ids, content, scope_type, source, created_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?)
    ",
            vec![
                record.id.as_str().into(),
                record.r#type.as_str().into(),
                rows::optional(record.user_id.as_deref()),
                text(&record.instinct_ids),
                text(&record.content),
                rows::optional(record.scope_type.as_deref()),
                rows::optional(record.source.as_deref()),
                Value::Number(record.created_at),
            ],
        )?;
        Ok(())
    }

    /// Whether this person gave this reaction to this instinct before.
    pub fn has_reaction_from(
        &self,
        user_id: &str,
        instinct_id: &str,
        r#type: &str,
    ) -> Result<bool> {
        self.ensure_connection()?;
        let escaped = escape_wildcards(&instinct_id.replace('\\', "\\\\"));
        let found = self.all(
            "SELECT instinct_ids FROM feedback WHERE user_id = ? AND type = ? AND instinct_ids LIKE ? ESCAPE '\\'",
            vec![user_id.into(), r#type.into(), format!("%{escaped}%").into()],
        )?;
        let wanted = Value::from(instinct_id);
        Ok(found.iter().any(|row| {
            let ids = rows::optional_jstext(row, "instinct_ids").unwrap_or_else(|| "[]".into());
            json::parse_js(&ids).is_ok_and(|parsed| {
                parsed
                    .as_array()
                    .is_some_and(|items| items.contains(&wanted))
            })
        }))
    }

    /// The newest 100 feedback records that name an instinct.
    pub fn get_feedback_by_instinct(&self, instinct_id: &str) -> Result<Vec<FeedbackByInstinct>> {
        let stored = self.get_stored_feedback_by_instinct(instinct_id)?;
        Ok(stored.into_iter().map(|(record, _)| record).collect())
    }

    /// [`LearningStorage::get_feedback_by_instinct`] with each row's time as the row holds it.
    pub fn get_stored_feedback_by_instinct(
        &self,
        instinct_id: &str,
    ) -> Result<Vec<(FeedbackByInstinct, Value)>> {
        self.ensure_connection()?;
        let escaped = escape_wildcards(instinct_id);
        Ok(self
            .all(
                "SELECT * FROM feedback WHERE instinct_ids LIKE ? ESCAPE '\\' ORDER BY created_at DESC LIMIT 100",
                vec![format!("%{escaped}%").into()],
            )?
            .iter()
            .map(|row| (FeedbackRecord {
                id: rows::text(row, "id"),
                r#type: rows::text(row, "type"),
                user_id: rows::optional_text(row, "user_id"),
                instinct_ids: rows::optional_jstext(row, "instinct_ids"),
                content: rows::optional_jstext(row, "content"),
                scope_type: rows::optional_text(row, "scope_type"),
                source: rows::optional_text(row, "source"),
                created_at: rows::number(row, "created_at"),
            }, row.get("created_at").cloned().unwrap_or_default()))
            .collect())
    }

    pub fn log_intervention(&self, entry: &Intervention) -> Result<()> {
        self.ensure_connection()?;
        self.run(
            "
      INSERT INTO intervention_log (id, instinct_id, tool_name, tier, action_taken, user_id, created_at)
      VALUES (?, ?, ?, ?, ?, ?, ?)
    ",
            vec![
                entry.id.as_str().into(),
                entry.instinct_id.as_str().into(),
                entry.tool_name.as_str().into(),
                entry.tier.as_str().into(),
                Value::String(entry.action_taken.clone()),
                rows::optional(entry.user_id.as_deref()),
                Value::Number(entry.created_at),
            ],
        )?;
        Ok(())
    }

    /// The intervention log, newest first (100 rows when no limit is given).
    pub fn get_intervention_logs(
        &self,
        instinct_id: Option<&str>,
        limit: Option<f64>,
    ) -> Result<Vec<InterventionLog>> {
        self.ensure_connection()?;
        let mut sql = "SELECT * FROM intervention_log".to_owned();
        let mut params: Vec<Value> = Vec::new();
        if let Some(id) = instinct_id.filter(|s| !s.is_empty()) {
            sql.push_str(" WHERE instinct_id = ?");
            params.push(id.into());
        }
        sql.push_str(" ORDER BY created_at DESC LIMIT ?");
        params.push(Value::Number(limit.unwrap_or(100.0)));
        Ok(self
            .all(sql, params)?
            .iter()
            .map(|row| Intervention {
                id: rows::text(row, "id"),
                instinct_id: rows::text(row, "instinct_id"),
                tool_name: rows::text(row, "tool_name"),
                tier: rows::text(row, "tier"),
                action_taken: rows::jstext(row, "action_taken"),
                user_id: rows::optional_text(row, "user_id"),
                created_at: rows::number(row, "created_at"),
            })
            .collect())
    }
}
