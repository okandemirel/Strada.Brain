//! The `error_patterns` and `observations` tables.

use sb_contracts::learning::types::{ErrorPattern, Observation, ObservationType};
use sb_js::json::{self, Object, Value};

use super::super::{LearningStorage, Result, rows};
use super::experience::parse_rows;
use crate::learning::storage::json_records as records;

const UPSERT_ERROR_PATTERN: &str = "
        INSERT INTO error_patterns 
        (id, name, category, code_pattern, message_pattern, file_patterns, occurrence_count, solution_instinct_id, first_seen, last_seen)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        ON CONFLICT(message_pattern) DO UPDATE SET
          occurrence_count = occurrence_count + 1,
          last_seen = excluded.last_seen
      ";

const GET_UNPROCESSED: &str =
    "SELECT * FROM observations WHERE processed = 0 ORDER BY timestamp ASC LIMIT ?";

pub(in super::super) fn statements() -> [(&'static str, &'static str); 2] {
    [
        ("upsertErrorPattern", UPSERT_ERROR_PATTERN),
        ("getUnprocessedObservations", GET_UNPROCESSED),
    ]
}

fn row_to_observation(row: &Object) -> Result<Observation> {
    let input = rows::parse_filled(row, "input")?.and_then(|v| v.as_object().cloned());
    let error_details = rows::parse_filled(row, "error_details")?
        .filter(|v| !matches!(v, Value::Null | Value::Bool(false)) && *v != Value::Number(0.0))
        .filter(|v| v.as_str().is_none_or(|s| !s.is_empty()))
        .map(|v| records::error_details(&v));
    Ok(Observation {
        id: rows::text(row, "id"),
        r#type: ObservationType::from(rows::text(row, "type").as_str()),
        session_id: rows::text(row, "session_id"),
        chat_id: None,
        tool_name: rows::filled_text(row, "tool_name"),
        input,
        output: rows::optional_jstext(row, "output"),
        success: rows::optional_number(row, "success").map(|n| n == 1.0),
        error_details,
        correction: rows::optional_jstext(row, "correction"),
        feedback: None,
        timestamp: rows::number(row, "timestamp"),
        processed: rows::number(row, "processed") == 1.0,
        trajectory_id: None,
    })
}

impl LearningStorage {
    /// Creates an error pattern, or counts another occurrence of its message.
    pub fn upsert_error_pattern(&self, pattern: &ErrorPattern) -> Result<()> {
        self.ensure_connection()?;
        self.get_statement("upsertErrorPattern")?;
        let file_patterns = json::stringify(&records::text_array(&pattern.file_patterns))?;
        self.run(
            UPSERT_ERROR_PATTERN,
            vec![
                pattern.id.as_str().into(),
                Value::String(pattern.name.clone()),
                pattern.category.as_str().into(),
                rows::optional(pattern.code_pattern.clone().map(Value::String)),
                Value::String(pattern.message_pattern.clone()),
                file_patterns.into(),
                Value::Number(pattern.occurrence_count),
                rows::optional(pattern.solution_instinct_id.as_deref()),
                Value::Number(pattern.first_seen),
                Value::Number(pattern.last_seen),
            ],
        )?;
        Ok(())
    }

    /// The oldest unprocessed observations (100 when no limit is given). An unreadable row is
    /// marked processed.
    pub fn get_unprocessed_observations(&self, limit: Option<f64>) -> Result<Vec<Observation>> {
        self.ensure_connection()?;
        self.get_statement("getUnprocessedObservations")?;
        let found = self.all(GET_UNPROCESSED, vec![Value::Number(limit.unwrap_or(100.0))])?;
        let (items, bad_ids) = parse_rows(&found, row_to_observation, "observation");
        self.mark_processed("observations", bad_ids)?;
        Ok(items)
    }

    pub fn mark_observations_processed(&self, ids: &[String]) -> Result<()> {
        self.mark_processed(
            "observations",
            ids.iter().map(|id| id.as_str().into()).collect(),
        )
    }

    /// Deletes processed observations older than a cutoff; returns how many.
    pub fn prune_processed_observations(&self, older_than_ms: f64) -> Result<f64> {
        self.ensure_connection()?;
        self.flush()?;
        let gone = self.run(
            "DELETE FROM observations WHERE processed = 1 AND timestamp < ?",
            vec![Value::Number(older_than_ms)],
        )?;
        Ok(gone as f64)
    }
}
