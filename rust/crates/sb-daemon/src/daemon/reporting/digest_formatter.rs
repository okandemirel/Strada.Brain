//! `daemon/reporting/digest-formatter.ts`: the markdown of a periodic digest.
//!
//! The blocks marked `W9-04` hold the sections nothing fills (owner list).

use sb_js::JsString;
use sb_js::number::{number_to_string, to_fixed};
use sb_js::whatwg_url::parse_url;

#[derive(Clone, Debug, PartialEq)]
pub struct DigestError {
    pub message: JsString,
    pub timestamp: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DigestTrigger {
    pub name: JsString,
    pub fire_count: f64,
    pub last_result: JsString,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GoalProgress {
    pub active: f64,
    pub completed: f64,
    pub failed: f64,
}

/// What the daemon did, gathered when the digest is sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DigestSnapshot {
    // BEGIN W9-04
    pub errors: Vec<DigestError>,
    pub triggers: Vec<DigestTrigger>,
    // END W9-04
    pub tasks_completed: f64,
    pub tasks_failed: f64,
    pub instincts_learned: f64,
    // BEGIN W9-04
    pub instincts_promoted: f64,
    // END W9-04
    pub total_active_instincts: f64,
    pub budget_used: Option<f64>,
    pub budget_limit: Option<f64>,
    // BEGIN W9-04
    pub goal_progress: Option<GoalProgress>,
    // END W9-04
    pub dashboard_url: String,
}

/// The changes since the last digest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DigestDeltas {
    // BEGIN W9-04
    pub trigger_delta: Option<f64>,
    // END W9-04
    pub task_delta: Option<f64>,
    pub instinct_delta: Option<f64>,
    pub budget_delta: Option<f64>,
    // BEGIN W9-04
    pub last_digest_time: Option<f64>,
    // END W9-04
}

const DEFAULT_URL: &str = "http://localhost:3100";

/// An `http` or `https` address as it parses, else the default.
fn sanitize_url(url: &str) -> String {
    match parse_url(url, None) {
        Some(parsed) if parsed.protocol == "http:" || parsed.protocol == "https:" => parsed.href,
        _ => DEFAULT_URL.to_owned(),
    }
}

/// What a plain object answers for a key it inherits from `Object.prototype`.
const INHERITED: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// `CHANNEL_LIMITS[channelType] ?? Infinity`; NaN stands for an inherited member, which
/// compares and subtracts as NaN.
fn channel_limit(channel_type: &str) -> f64 {
    match channel_type {
        "telegram" => 4096.0,
        "discord" => 2000.0,
        "slack" => 40_000.0,
        "cli" | "web" => f64::INFINITY,
        other if INHERITED.contains(&other) => f64::NAN,
        _ => f64::INFINITY,
    }
}

/// `value.toFixed(2)`.
fn money(value: f64) -> String {
    to_fixed(value, 2).unwrap_or_default()
}

/// `Math.round`.
pub(crate) fn math_round(value: f64) -> f64 {
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

fn text(s: impl AsRef<str>) -> JsString {
    JsString::from(s.as_ref())
}

/// `lines.join(separator)`.
fn join(lines: &[JsString], separator: &str) -> JsString {
    sb_js::js_join(lines, separator)
}

fn line(parts: &[&JsString]) -> JsString {
    sb_js::js_concat(parts)
}

/// The digest as markdown: a section for each kind of activity there is.
pub fn format_digest(snapshot: &DigestSnapshot, deltas: &DigestDeltas) -> JsString {
    let has_tasks = snapshot.tasks_completed > 0.0 || snapshot.tasks_failed > 0.0;
    let has_learning = snapshot.instincts_learned > 0.0
        || snapshot.instincts_promoted > 0.0
        || snapshot.total_active_instincts > 0.0;
    let has_budget = snapshot.budget_used.is_some() && snapshot.budget_limit.is_some();
    // BEGIN W9-04
    let has_errors = !snapshot.errors.is_empty();
    let has_triggers = !snapshot.triggers.is_empty();
    // END W9-04

    let mut has_activity = has_tasks || has_learning;
    // BEGIN W9-04
    has_activity |= has_errors || has_triggers;
    // END W9-04
    let url = sanitize_url(&snapshot.dashboard_url);

    if !has_activity && !has_budget {
        return text(format!(
            "**All quiet** -- no activity since last digest\n\n---\nDashboard: {url}"
        ));
    }

    let mut sections: Vec<JsString> = vec![build_tldr(snapshot), text("---")];
    // BEGIN W9-04
    if has_errors {
        sections.push(build_errors_section(&snapshot.errors));
    }
    if has_triggers {
        sections.push(build_trigger_section(&snapshot.triggers));
    }
    // END W9-04
    if has_tasks {
        sections.push(build_tasks_section(snapshot, deltas));
    }
    if has_learning {
        sections.push(build_learning_section(snapshot, deltas));
    }
    if let (Some(used), Some(limit)) = (snapshot.budget_used, snapshot.budget_limit) {
        sections.push(build_budget_section(used, limit, deltas));
    }
    // BEGIN W9-04
    if let Some(goals) = snapshot.goal_progress {
        sections.push(build_goals_section(goals));
    }
    // END W9-04
    sections.push(text("---"));
    sections.push(text(format!("Dashboard: {url}")));
    join(&sections, "\n\n")
}

/// Cuts the markdown to the channel's message limit, at a line where there is one.
pub fn truncate_for_channel(
    markdown: &JsString,
    channel_type: &str,
    dashboard_url: &str,
) -> JsString {
    let limit = channel_limit(channel_type);
    if markdown.len() as f64 <= limit {
        return markdown.clone();
    }

    let suffix = text(format!(
        "\n\n... view full details on dashboard\nDashboard: {}",
        sanitize_url(dashboard_url)
    ));
    let max_content = limit - suffix.len() as f64;

    // `lastIndexOf` reads a NaN position as the end and a negative one as the start.
    let from = (!max_content.is_nan()).then(|| max_content.max(0.0) as usize);
    let mut cut = markdown
        .last_index_of(&text("\n"), from)
        .map_or(-1.0, |at| at as f64);
    if cut <= 0.0 {
        cut = max_content;
    }

    // `slice(0, NaN)` is empty.
    let end = if cut.is_nan() { 0 } else { cut as i64 };
    let mut out = markdown.slice(0, Some(end));
    out.push(&suffix);
    out
}

fn plural(count: f64) -> &'static str {
    if count > 1.0 { "s" } else { "" }
}

fn build_tldr(snapshot: &DigestSnapshot) -> JsString {
    let mut parts: Vec<String> = Vec::new();
    if snapshot.tasks_completed + snapshot.tasks_failed > 0.0 {
        parts.push(format!(
            "{} tasks done",
            number_to_string(snapshot.tasks_completed)
        ));
    }
    // BEGIN W9-04
    if !snapshot.errors.is_empty() {
        let count = snapshot.errors.len() as f64;
        parts.push(format!(
            "{} error{}",
            number_to_string(count),
            plural(count)
        ));
    }
    // END W9-04
    if let Some(used) = snapshot.budget_used {
        parts.push(format!("${} spent", money(used)));
    }
    if parts.is_empty() {
        return text("**All quiet** -- no activity since last digest");
    }
    text(format!("**{}**", parts.join(", ")))
}

fn build_tasks_section(snapshot: &DigestSnapshot, deltas: &DigestDeltas) -> JsString {
    let total = snapshot.tasks_completed + snapshot.tasks_failed;
    let success = if total > 0.0 {
        math_round(snapshot.tasks_completed / total * 100.0)
    } else {
        0.0
    };
    let mut lines = vec![
        text("**Tasks**"),
        text(format!(
            "- {} completed, {} failed ({}% success)",
            number_to_string(snapshot.tasks_completed),
            number_to_string(snapshot.tasks_failed),
            number_to_string(success)
        )),
    ];
    if let Some(delta) = deltas.task_delta.filter(|delta| *delta > 0.0) {
        lines.push(text(format!(
            "- +{} since last digest",
            number_to_string(delta)
        )));
    }
    join(&lines, "\n")
}

fn build_learning_section(snapshot: &DigestSnapshot, deltas: &DigestDeltas) -> JsString {
    let mut lines = vec![text("**Learning**")];
    if snapshot.instincts_learned > 0.0 {
        lines.push(text(format!(
            "- {} new instincts learned",
            number_to_string(snapshot.instincts_learned)
        )));
    }
    // BEGIN W9-04
    if snapshot.instincts_promoted > 0.0 {
        lines.push(text(format!(
            "- {} instinct{} promoted to permanent",
            number_to_string(snapshot.instincts_promoted),
            plural(snapshot.instincts_promoted)
        )));
    }
    // END W9-04
    if snapshot.total_active_instincts > 0.0 {
        let mut active = format!(
            "- {} total active instincts",
            number_to_string(snapshot.total_active_instincts)
        );
        if let Some(delta) = deltas.instinct_delta.filter(|delta| *delta > 0.0) {
            active.push_str(&format!(" (+{})", number_to_string(delta)));
        }
        lines.push(text(active));
    }
    join(&lines, "\n")
}

fn build_budget_section(used: f64, limit: f64, deltas: &DigestDeltas) -> JsString {
    let pct = if limit > 0.0 {
        math_round(used / limit * 100.0)
    } else {
        0.0
    };
    let mut lines = vec![
        text("**Budget**"),
        text(format!(
            "- ${} / ${} ({}%)",
            money(used),
            money(limit),
            number_to_string(pct)
        )),
    ];
    if let Some(delta) = deltas.budget_delta.filter(|delta| *delta > 0.0) {
        lines.push(text(format!("- +${} since last digest", money(delta))));
    }
    join(&lines, "\n")
}

// BEGIN W9-04
fn build_errors_section(errors: &[DigestError]) -> JsString {
    let mut lines = vec![text("**Errors & Failures**")];
    for error in errors {
        lines.push(line(&[&text("- "), &error.message]));
    }
    join(&lines, "\n")
}

fn build_trigger_section(triggers: &[DigestTrigger]) -> JsString {
    let mut lines = vec![text("**Trigger Activity**")];
    for trigger in triggers {
        let times = if trigger.fire_count == 1.0 {
            "time"
        } else {
            "times"
        };
        lines.push(line(&[
            &text("- '"),
            &trigger.name,
            &text(format!(
                "' fired {} {times}",
                number_to_string(trigger.fire_count)
            )),
        ]));
    }
    join(&lines, "\n")
}

fn build_goals_section(goals: GoalProgress) -> JsString {
    let lines = [
        text("**Goals**"),
        text(format!(
            "- {} active, {} completed, {} failed",
            number_to_string(goals.active),
            number_to_string(goals.completed),
            number_to_string(goals.failed)
        )),
    ];
    join(&lines, "\n")
}
// END W9-04
