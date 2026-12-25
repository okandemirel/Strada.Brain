//! The buffers of observations and trajectories, written together.

use sb_contracts::learning::types::{Observation, Trajectory};
use sb_js::json::{self, Value};
use sb_log::secret_patterns::{sanitize_secrets, stringify_redacted};

use super::{LearningStorage, Result, rows};
use crate::learning::storage::json_records as records;

const BATCH_SIZE: usize = 100;

const INSERT_OBSERVATION: &str = "
        INSERT INTO observations 
        (id, type, session_id, tool_name, input, output, success, error_details, correction, timestamp, processed)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ";

const INSERT_TRAJECTORY: &str = "
        INSERT INTO trajectories 
        (id, session_id, chat_id, task_run_id, user_id, project_id, task_description, steps, outcome, applied_instinct_ids, created_at, processed)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ";

const INSERT_JUNCTION: &str =
    "INSERT OR IGNORE INTO trajectory_instincts (trajectory_id, instinct_id) VALUES (?, ?)";

pub(super) fn statements() -> [(&'static str, &'static str); 3] {
    [
        ("insertObservation", INSERT_OBSERVATION),
        ("insertTrajectory", INSERT_TRAJECTORY),
        ("insertJunction", INSERT_JUNCTION),
    ]
}

fn redacted(value: &Value) -> Result<Value> {
    Ok(rows::optional(stringify_redacted(value)?))
}

fn observation_values(item: &Observation) -> Result<Vec<Value>> {
    let input = match &item.input {
        Some(input) => redacted(&Value::Object(input.clone()))?,
        None => Value::Null,
    };
    let output = match item.output.as_ref().filter(|s| !s.is_empty()) {
        Some(output) => Value::String(sanitize_secrets(output.clone())?),
        None => Value::Null,
    };
    let error_details = match &item.error_details {
        Some(details) => redacted(&records::error_details_value(details))?,
        None => Value::Null,
    };
    let correction = match item.correction.as_ref().filter(|s| !s.is_empty()) {
        Some(correction) => Value::String(sanitize_secrets(correction.clone())?),
        None => Value::Null,
    };
    Ok(vec![
        item.id.as_str().into(),
        item.r#type.as_str().into(),
        item.session_id.as_str().into(),
        rows::optional(item.tool_name.as_deref()),
        input,
        output,
        rows::optional(item.success.map(|ok| if ok { 1.0 } else { 0.0 })),
        error_details,
        correction,
        Value::Number(item.timestamp),
        Value::Number(if item.processed { 1.0 } else { 0.0 }),
    ])
}

fn trajectory_values(item: &Trajectory) -> Result<Vec<Value>> {
    let description = Value::String(sanitize_secrets(item.task_description.clone())?);
    let steps = redacted(&records::trajectory_steps_value(&item.steps))?;
    let outcome = redacted(&records::trajectory_outcome_value(&item.outcome))?;
    let applied = json::stringify(&records::string_array(&item.applied_instinct_ids))?;
    Ok(vec![
        item.id.as_str().into(),
        item.session_id.as_str().into(),
        rows::optional(item.chat_id.as_deref()),
        rows::optional(item.task_run_id.as_deref()),
        rows::optional(item.user_id.as_deref()),
        rows::optional(item.project_id.as_deref()),
        description,
        steps,
        outcome,
        applied.into(),
        Value::Number(item.created_at),
        Value::Number(if item.processed { 1.0 } else { 0.0 }),
    ])
}

impl LearningStorage {
    pub(super) fn start_batch_flush_timer(&self) {
        let storage = self.clone();
        let timer = sb_rt::set_interval(5000.0, move || {
            // Thrown out of a timer, it is Node's `uncaughtException`.
            if let Err(error) = storage.flush_batches() {
                sb_rt::uncaught(sb_rt::Thrown(error.to_string()));
            }
        });
        self.inner.flush_timer.replace(Some(timer));
    }

    pub(super) fn stop_batch_flush_timer(&self) {
        if let Some(timer) = self.inner.flush_timer.take() {
            timer.clear();
        }
    }

    pub(super) fn flush_batches(&self) -> Result<()> {
        self.flush_observation_batch()?;
        self.flush_trajectory_batch()
    }

    /// Writes what is buffered now.
    pub fn flush(&self) -> Result<()> {
        self.flush_batches()
    }

    fn flush_observation_batch(&self) -> Result<()> {
        if self.inner.observation_buffer.borrow().is_empty() || self.ensure_connection().is_err() {
            return Ok(());
        }
        self.get_statement("insertObservation")?;
        let items = self.inner.observation_buffer.borrow().clone();
        self.transaction(|| {
            for item in &items {
                self.run(INSERT_OBSERVATION, observation_values(item)?)?;
            }
            Ok(())
        })?;
        self.inner.observation_buffer.borrow_mut().clear();
        Ok(())
    }

    fn flush_trajectory_batch(&self) -> Result<()> {
        if self.inner.trajectory_buffer.borrow().is_empty() || self.ensure_connection().is_err() {
            return Ok(());
        }
        self.get_statement("insertTrajectory")?;
        self.get_statement("insertJunction")?;
        let items = self.inner.trajectory_buffer.borrow().clone();
        self.transaction(|| {
            for item in &items {
                self.run(INSERT_TRAJECTORY, trajectory_values(item)?)?;
                for instinct_id in &item.applied_instinct_ids {
                    self.run(
                        INSERT_JUNCTION,
                        vec![item.id.as_str().into(), instinct_id.as_str().into()],
                    )?;
                }
            }
            Ok(())
        })?;
        self.inner.trajectory_buffer.borrow_mut().clear();
        Ok(())
    }

    /// Buffers a trajectory, and writes the buffer once it holds a batch.
    pub fn create_trajectory(&self, trajectory: Trajectory) -> Result<()> {
        self.ensure_connection()?;
        let full = {
            let mut buffer = self.inner.trajectory_buffer.borrow_mut();
            buffer.push(trajectory);
            buffer.len() >= BATCH_SIZE
        };
        if full {
            self.flush_trajectory_batch()?;
        }
        Ok(())
    }

    /// Buffers an observation, and writes the buffer once it holds a batch.
    pub fn record_observation(&self, observation: Observation) -> Result<()> {
        self.ensure_connection()?;
        let full = {
            let mut buffer = self.inner.observation_buffer.borrow_mut();
            buffer.push(observation);
            buffer.len() >= BATCH_SIZE
        };
        if full {
            self.flush_observation_batch()?;
        }
        Ok(())
    }
}
