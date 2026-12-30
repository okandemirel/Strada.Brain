//! `tasks/mission-wake.ts`: whether a mission timer that just fired still speaks for its mission.

use sb_contracts::tasks::types::{ACTIVE_STATUSES, TaskStatus};

use super::lineage_state::{Row, RowReader};

/// Why the woken timer must do nothing, or `None` when it may continue the mission.
pub fn stale_wake_reason(
    manager: Option<&dyn RowReader>,
    task_id: &str,
    tip: Option<&Row>,
) -> Option<String> {
    let row = match manager {
        // An unreadable status: the caller's ordinary guards still apply.
        Some(manager) => manager.row(task_id).ok()?,
        None => None,
    };
    // A scheduled mission waits as `blocked`: anything else means somebody else took the row over.
    if let Some(status) = row.as_ref().and_then(|r| r.status.as_deref())
        && status != TaskStatus::Blocked.as_str()
    {
        return Some(format!("the task is {status} now"));
    }
    let tip = tip.filter(|tip| !tip.id.is_empty() && tip.id != task_id)?;
    // A later attempt that runs, finished or recorded an outcome of its own carries the mission.
    let status = tip.status.as_deref();
    let filled = |text: &Option<sb_js::JsString>| text.as_ref().is_some_and(|t| !t.is_empty());
    let decided = status == Some(TaskStatus::Completed.as_str())
        || ACTIVE_STATUSES.iter().any(|s| Some(s.as_str()) == status)
        || filled(&tip.result)
        || filled(&tip.error);
    decided.then(|| {
        format!(
            "a later attempt carries the mission ({}, {})",
            tip.id,
            status.unwrap_or("undefined")
        )
    })
}
