//! How a task is shown.

use sb_contracts::AppError;
use sb_contracts::tasks::types::{Task, TaskStatus};
use sb_js::JsString;
use sb_js::date::{system_zone, to_iso_string, to_locale_time_string};
use sb_js::number::{number_to_string, round};

fn status_icon(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "⏳",
        TaskStatus::Planning => "📋",
        TaskStatus::Executing => "⚙️",
        TaskStatus::Completed => "✅",
        TaskStatus::Failed => "❌",
        TaskStatus::Blocked => "🛑",
        TaskStatus::Cancelled => "🚫",
        TaskStatus::Paused => "⏸️",
        TaskStatus::WaitingForInput => "❓",
    }
}

fn format_elapsed(start_ms: f64) -> String {
    let elapsed = sb_rt::date_now() - start_ms;
    let (unit, mark) = if elapsed < 60_000.0 {
        (1000.0, "s")
    } else if elapsed < 3_600_000.0 {
        (60_000.0, "m")
    } else {
        (3_600_000.0, "h")
    };
    format!("{}{mark} ago", number_to_string(round(elapsed / unit)))
}

/// A template literal: text and `JsString` parts in order.
pub(super) fn cat(parts: &[&[u16]]) -> JsString {
    JsString::from_units(parts.concat())
}

pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `lines.join(separator)`.
pub(super) fn join(lines: &[JsString], separator: &str) -> JsString {
    let separator = units(separator);
    let mut out: Vec<u16> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.extend_from_slice(&separator);
        }
        out.extend_from_slice(line.units());
    }
    JsString::from_units(out)
}

pub(super) fn format_task_brief(task: &Task) -> JsString {
    let head = format!("{} `{}` ", status_icon(task.status), task.id);
    let tail = format!(" ({})", format_elapsed(task.created_at));
    cat(&[&units(&head), task.title.units(), &units(&tail)])
}

fn title_line(task: &Task) -> JsString {
    cat(&[
        &units(&format!("{} *", status_icon(task.status))),
        task.title.units(),
        &units("*"),
    ])
}

fn labelled(label: &str, text: &JsString) -> JsString {
    cat(&[&units(label), text.units()])
}

pub(super) fn format_task_status(task: &Task) -> JsString {
    let mut lines: Vec<JsString> = vec![
        title_line(task),
        format!("ID: `{}`", task.id).into(),
        format!("Status: {}", task.status.as_str()).into(),
        format!("Started: {}", format_elapsed(task.created_at)).into(),
    ];
    if let Some(last) = task.progress.last() {
        lines.push(labelled("Last update: ", &last.message));
    }
    if let Some(result) = task.result.as_ref().filter(|r| !r.is_empty()) {
        lines.push(labelled("Result: ", &result.slice(0, Some(200))));
    }
    if let Some(error) = task.error.as_ref().filter(|e| !e.is_empty()) {
        lines.push(labelled("Error: ", &error.slice(0, Some(200))));
    }
    join(&lines, "\n")
}

/// `new Date(at).toISOString()`.
fn iso(at: f64) -> Result<String, AppError> {
    to_iso_string(at).ok_or_else(|| AppError {
        name: "RangeError".to_owned(),
        ..AppError::new("Invalid time value".to_owned())
    })
}

pub(super) fn format_task_detail(task: &Task) -> Result<JsString, AppError> {
    let mut lines: Vec<JsString> = vec![
        title_line(task),
        format!("ID: `{}`", task.id).into(),
        format!("Status: {}", task.status.as_str()).into(),
        format!("Channel: {}", task.channel_type).into(),
        format!("Created: {}", iso(task.created_at)?).into(),
        format!("Updated: {}", iso(task.updated_at)?).into(),
    ];
    if let Some(at) = task.completed_at.filter(|at| *at != 0.0 && !at.is_nan()) {
        lines.push(format!("Completed: {}", iso(at)?).into());
    }
    lines.push(JsString::new());
    lines.push(labelled("*Prompt:* ", &task.prompt.slice(0, Some(300))));
    if !task.progress.is_empty() {
        lines.push(JsString::new());
        lines.push("*Progress:*".into());
        let from = task.progress.len().saturating_sub(10);
        for entry in &task.progress[from..] {
            let time = to_locale_time_string(entry.timestamp, system_zone().1);
            lines.push(labelled(&format!("  {time} - "), &entry.message));
        }
    }
    if let Some(result) = task.result.as_ref().filter(|r| !r.is_empty()) {
        lines.push(JsString::new());
        lines.push(labelled("*Result:*\n", &result.slice(0, Some(500))));
    }
    if let Some(error) = task.error.as_ref().filter(|e| !e.is_empty()) {
        lines.push(JsString::new());
        lines.push(labelled("*Error:*\n", &error.slice(0, Some(500))));
    }
    Ok(join(&lines, "\n"))
}
