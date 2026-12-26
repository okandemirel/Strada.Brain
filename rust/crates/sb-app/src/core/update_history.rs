//! `core/update-history.ts`: what the updater did, and what a failed update holds back.
//!
//! The files are read back as whatever JSON they hold, as the original casts them, so an event
//! or a hold is an object of [`Value`] and a field of the wrong type behaves as it does there.

use std::fs;
use std::path::Path;

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, number, path};

use crate::core::auto_updater::{UpdateError, js};

/// What became of the checkout (or install) after an update failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackOutcome {
    RolledBack,
    Refused,
    Incomplete,
    None,
}

impl RollbackOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RolledBack => "rolled-back",
            Self::Refused => "refused",
            Self::Incomplete => "incomplete",
            Self::None => "none",
        }
    }
}

/// `ROLLBACK_NOTES[outcome]`, members of `Object.prototype` included.
fn rollback_note(outcome: &str) -> String {
    match outcome {
        "rolled-back" => "and was rolled back".to_owned(),
        "refused" => "and was NOT rolled back: the rollback was refused, so the checkout still \
                      holds it"
            .to_owned(),
        "incomplete" => "and the rollback did not complete".to_owned(),
        "none" => "and nothing was rolled back".to_owned(),
        "constructor" => "function Object() { [native code] }".to_owned(),
        "__proto__" => "[object Object]".to_owned(),
        "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__"
        | "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toString"
        | "valueOf"
        | "toLocaleString" => format!("function {outcome}() {{ [native code] }}"),
        _ => "undefined".to_owned(),
    }
}

/// " and was rolled back", or what happened instead; "" for a hold that does not say.
pub fn describe_rollback(outcome: Option<&Value>) -> String {
    match outcome {
        Some(outcome) if js::truthy(Some(outcome)) => {
            let key = js::text(outcome).to_string_lossy();
            format!(" {}", rollback_note(&key))
        }
        _ => String::new(),
    }
}

pub const UPDATE_HISTORY_FILE: &str = "auto-update.json";
pub const HISTORY_LIMIT: usize = 20;
pub const UPDATE_HOLD_FILE: &str = "auto-update-hold.json";

pub fn update_history_path(root: &str) -> String {
    path::join(&[root, ".strada", UPDATE_HISTORY_FILE])
}

fn update_hold_path(root: &str) -> String {
    path::join(&[root, ".strada", UPDATE_HOLD_FILE])
}

/// The events of the history file that have a number `at` and a text `kind`.
pub fn read_update_history(root: &str) -> Vec<Value> {
    let parsed = js::read_json(&update_history_path(root));
    let Some(events) = parsed.as_ref().and_then(Value::as_array) else {
        return Vec::new();
    };
    events
        .iter()
        .filter(|e| {
            e.get("at").and_then(Value::as_number).is_some()
                && e.get("kind").and_then(Value::as_str).is_some()
        })
        .cloned()
        .collect()
}

/// Writes `value` beside `file` and renames it into place.
fn write_atomically(file: &str, value: &Value) -> Option<()> {
    fs::create_dir_all(Path::new(&path::dirname(file))).ok()?;
    let text = json::stringify_pretty(value, "  ").ok()?;
    let tmp = format!("{file}.{}.tmp", std::process::id());
    crate::core::crash::point("write", &tmp);
    fs::write(&tmp, text).ok()?;
    crate::core::crash::point("rename", file);
    fs::rename(&tmp, file).ok()
}

/// Appends one event. A history write never fails an update.
pub fn record_update_event(root: &str, event: Object) {
    let file = update_history_path(root);
    let mut events = read_update_history(root);
    events.push(Value::Object(event));
    let start = events.len().saturating_sub(HISTORY_LIMIT);
    let _ = write_atomically(&file, &Value::Array(events.split_off(start)));
}

/// An event in the order its properties are set.
pub fn update_event(
    at: f64,
    kind: &str,
    from: Option<Value>,
    to: Option<Value>,
    reason: Option<JsString>,
) -> Object {
    let mut event = Object::new();
    event.insert("at", Value::Number(at));
    event.insert("kind", Value::from(kind));
    if let Some(from) = from {
        event.insert("from", from);
    }
    if let Some(to) = to {
        event.insert("to", to);
    }
    if let Some(reason) = reason {
        event.insert("reason", Value::String(reason));
    }
    event
}

/// The hold file, when it has a text `target` and a number `retryAfter`.
pub fn read_update_hold(root: &str) -> Option<Value> {
    js::read_json(&update_hold_path(root)).filter(|hold| {
        hold.get("target").and_then(Value::as_str).is_some()
            && hold.get("retryAfter").and_then(Value::as_number).is_some()
    })
}

/// Whether the hold was written; a hold that cannot be written must not mask the failure.
pub fn write_update_hold(root: &str, hold: Object) -> bool {
    write_atomically(&update_hold_path(root), &Value::Object(hold)).is_some()
}

pub fn clear_update_hold(root: &str) {
    // `rmSync(file, { force: true })`: a directory there stays.
    crate::core::crash::point("unlink", &update_hold_path(root));
    let _ = fs::remove_file(update_hold_path(root));
}

pub fn describe_update_hold(hold: &Value, now: f64) -> Result<JsString, UpdateError> {
    let cause = hold.get("cause").and_then(Value::as_str);
    let Some(cause) = cause else {
        return Err(UpdateError::type_error(match hold.get("cause") {
            None => "Cannot read properties of undefined (reading 'split')",
            Some(Value::Null) => "Cannot read properties of null (reading 'split')",
            Some(_) => "hold.cause.split is not a function",
        }));
    };
    let cause = js::first_line(cause).slice(0, Some(160));
    let failures = hold.get("failures");
    let failures = if failures.and_then(Value::as_number) == Some(1.0) {
        JsString::from("1 failure")
    } else {
        js::join(&[&js::optional(failures), &"failures in a row".into()], " ")
    };
    let retry_after = js::to_number(hold.get("retryAfter"));
    let next = if retry_after > now {
        format!("a newer one not before {}", describe_when(retry_after, now))
    } else {
        "a newer one at the next check".to_owned()
    };
    let rollback = hold.get("rollback");
    let rollback = if rollback
        .and_then(Value::as_str)
        .is_some_and(|r| *r == "rolled-back")
    {
        String::new()
    } else {
        describe_rollback(rollback)
    };
    let Some(target) = hold.get("target").and_then(Value::as_str) else {
        return Err(UpdateError::type_error(
            "hold.target.slice is not a function",
        ));
    };
    let ago = describe_ago(now - js::to_number(hold.get("at")));
    let mut out = JsString::from("Auto-update held back: ");
    out.push(&target.slice(0, Some(8)));
    out.push_str(" failed at ");
    out.push(&js::optional(hold.get("step")));
    out.push_str(&format!(" {ago}{rollback} — "));
    out.push(&cause);
    out.push_str(" (");
    out.push(&failures);
    out.push_str(&format!(
        "; never retrying it automatically, {next}; `strada update` retries now)"
    ));
    Ok(out)
}

pub fn describe_update_event(event: Option<&Value>, now: f64) -> Result<JsString, UpdateError> {
    let Some(event) = event.filter(|e| js::truthy(Some(e))) else {
        return Ok("Last auto-update: none recorded".into());
    };
    let ago = describe_ago(now - js::to_number(event.get("at")));
    let (from, to) = (event.get("from"), event.get("to"));
    let mut out = JsString::from("Last auto-update: ");
    out.push(&js::optional(event.get("kind")));
    if js::truthy(from) && js::truthy(to) {
        let short = |v: Option<&Value>, name: &str| match v {
            Some(Value::String(s)) => Ok(s.slice(0, Some(8))),
            // An array has a `slice` of its own, whose result reads as its items do.
            Some(Value::Array(items)) => Ok(js::text(&Value::Array(
                items.iter().take(8).cloned().collect(),
            ))),
            _ => Err(UpdateError::type_error(&format!(
                "event.{name}.slice is not a function"
            ))),
        };
        out.push_str(" ");
        out.push(&short(from, "from")?);
        out.push_str(" → ");
        out.push(&short(to, "to")?);
    }
    out.push_str(&format!(" {ago}"));
    if let Some(reason) = event.get("reason").filter(|r| js::truthy(Some(r))) {
        out.push_str(" (");
        out.push(&js::text(reason));
        out.push_str(")");
    }
    Ok(out)
}

/// "in 15 min" for a future instant, "3 min ago" for a past one.
pub fn describe_when(target: f64, now: f64) -> String {
    describe_ago(now - target)
}

pub fn describe_ago(ms: f64) -> String {
    if !ms.is_finite() {
        return "at an unknown time".to_owned();
    }
    if ms < 0.0 {
        return format!("in {}", describe_span(-ms));
    }
    format!("{} ago", describe_span(ms))
}

pub fn describe_span(ms: f64) -> String {
    let text = number::number_to_string;
    let s = number::round(ms / 1000.0);
    let s = if s.is_nan() { s } else { s.max(0.0) };
    if s < 60.0 {
        return format!("{} s", text(s));
    }
    let m = number::round(s / 60.0);
    if m < 60.0 {
        return format!("{} min", text(m));
    }
    let h = (m / 60.0).floor();
    let rem = m % 60.0;
    if h < 24.0 {
        return if rem != 0.0 && !rem.is_nan() {
            format!("{} h {} min", text(h), text(rem))
        } else {
            format!("{} h", text(h))
        };
    }
    let d = (h / 24.0).floor();
    format!("{} d {} h", text(d), text(h % 24.0))
}
