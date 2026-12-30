//! What the shell reviewer is told the task is.

use sb_js::JsString;

/// The run's request, else the task description: a worker's session holds no user turn.
pub fn review_task_prompt(
    last_user_message: Option<&JsString>,
    task_description: Option<&JsString>,
) -> JsString {
    last_user_message
        .filter(|m| !m.is_empty())
        .or(task_description.filter(|d| !d.is_empty()))
        .cloned()
        .unwrap_or_default()
}
