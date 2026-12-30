//! `tasks/lineage-state.ts`, and the row reading `mission-wake.ts` shares with it.

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskCancelReason};
use sb_js::JsString;

/// What these two modules read of a task row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    pub status: Option<String>,
    pub parent_id: Option<String>,
    pub cancel_reason: Option<String>,
    pub result: Option<JsString>,
    pub error: Option<JsString>,
}

impl From<&Task> for Row {
    fn from(task: &Task) -> Self {
        Row {
            id: task.id.clone(),
            status: Some(task.status.as_str().to_owned()),
            parent_id: task.parent_id.clone(),
            cancel_reason: task.cancel_reason.map(|r| r.as_str().to_owned()),
            result: task.result.clone(),
            error: task.error.clone(),
        }
    }
}

/// `manager.getStatus`; a manager without one reads nothing.
pub trait RowReader {
    fn row(&self, task_id: &str) -> Result<Option<Row>, AppError>;
}

const CANCELLED: &str = "cancelled";

/// True when ANY task in this lineage was cancelled: a deliberate stop that every automatic
/// continuation must respect. `task` is what the caller holds of the task, and `tip_of` reads the
/// newest attempt's status.
pub fn lineage_cancelled(
    manager: Option<&dyn RowReader>,
    task: &Row,
    tip_of: impl FnOnce() -> Result<Option<Row>, AppError>,
) -> bool {
    // The whole walk is guarded: an unreadable lineage is "not cancelled", never a throw.
    walk(manager, task, tip_of).unwrap_or(false)
}

fn walk(
    manager: Option<&dyn RowReader>,
    task: &Row,
    tip_of: impl FnOnce() -> Result<Option<Row>, AppError>,
) -> Result<bool, AppError> {
    if tip_of()?.and_then(|tip| tip.status).as_deref() == Some(CANCELLED) {
        return Ok(true);
    }
    let read = |id: &str| match manager {
        Some(manager) => manager.row(id),
        None => Ok(None),
    };
    // `{ ...read(task.id), ...task }`: what the caller holds wins where it holds anything.
    let first = read(&task.id)?.unwrap_or_default();
    let mut current = Some(Row {
        id: task.id.clone(),
        status: task.status.clone().or(first.status),
        parent_id: task.parent_id.clone().or(first.parent_id),
        cancel_reason: task.cancel_reason.clone().or(first.cancel_reason),
        result: None,
        error: None,
    });
    let mut depth = 0;
    while let Some(node) = current.take() {
        if depth >= 50 {
            break;
        }
        depth += 1;
        let row = read(&node.id)?;
        let row = row.as_ref();
        // An ancestor the campaign cancelled only to resubmit the milestone as this lineage's
        // next attempt is history, not a stop order.
        let reason = node
            .cancel_reason
            .as_deref()
            .or_else(|| row.and_then(|r| r.cancel_reason.as_deref()));
        let superseded =
            reason == Some(TaskCancelReason::Superseded.as_str()) && node.id != task.id;
        let status = node
            .status
            .as_deref()
            .or_else(|| row.and_then(|r| r.status.as_deref()));
        if status == Some(CANCELLED) && !superseded {
            return Ok(true);
        }
        let parent = node
            .parent_id
            .clone()
            .or_else(|| row.and_then(|r| r.parent_id.clone()));
        let Some(parent) = parent.filter(|p| !p.is_empty()) else {
            break;
        };
        current = read(&parent)?;
    }
    Ok(false)
}
