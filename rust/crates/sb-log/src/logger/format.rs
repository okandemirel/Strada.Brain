//! The bytes of a line: the timestamp, winston's JSON format and its coloured console format.

use sb_js::date::{self, Zone};
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString};

use super::Level;

/// `fecha.format(new Date(), "YYYY-MM-DD HH:mm:ss")`.
pub(super) fn timestamp(now: f64, zone: &Zone) -> String {
    let f = date::local_fields(zone, now);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        f.year as i64,
        f.month as i64 + 1,
        f.date as i64,
        f.hours as i64,
        f.minutes as i64,
        f.seconds as i64
    )
}

fn scalar(out: &mut String, value: &Value) -> Result<(), JsError> {
    out.push_str(&json::stringify(value)?);
    Ok(())
}

/// `safe-stable-stringify`, winston's `format.json()`: the keys of every object sorted by code
/// unit. The values here are redacted, so no deeper than the redaction walks.
fn sorted(out: &mut String, value: &Value) -> Result<(), JsError> {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                match item {
                    Value::Undefined => out.push_str("null"),
                    item => sorted(out, item)?,
                }
            }
            out.push(']');
        }
        Value::Object(object) => sorted_object(out, object)?,
        other => scalar(out, other)?,
    }
    Ok(())
}

fn sorted_object(out: &mut String, object: &Object) -> Result<(), JsError> {
    let mut entries: Vec<(&JsString, &Value)> = object
        .iter()
        .filter(|(_, v)| !matches!(v, Value::Undefined))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    out.push('{');
    for (i, (key, value)) in entries.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        scalar(out, &Value::String(key.clone()))?;
        out.push(':');
        sorted(out, value)?;
    }
    out.push('}');
    Ok(())
}

pub(super) fn file_line(info: &Object) -> Result<String, JsError> {
    let mut out = String::new();
    sorted_object(&mut out, info)?;
    Ok(out)
}

/// The colours `format.colorize()` gives winston's levels, as SGR codes.
fn colour(level: Level) -> u8 {
    match level {
        Level::Error => 31,
        Level::Warn => 33,
        Level::Info => 32,
        Level::Debug => 34,
    }
}

/// `${timestamp} [${level}] ${message}${metaStr}`: the meta in the order it was given.
pub(super) fn console_line(info: &Object, level: Level) -> Result<String, JsError> {
    let text = |key: &str| {
        info.get(key)
            .and_then(Value::as_str)
            .map(JsString::to_string_lossy)
            .unwrap_or_default()
    };
    let mut rest = info.clone();
    for key in ["timestamp", "level", "message"] {
        rest.remove(key);
    }
    // `service` is always there.
    let meta = if rest.len() > 1 {
        format!(" {}", json::stringify(&Value::Object(rest))?)
    } else {
        String::new()
    };
    Ok(format!(
        "{} [\u{1b}[{}m{}\u{1b}[39m] {}{meta}",
        text("timestamp"),
        colour(level),
        level.name(),
        text("message"),
    ))
}
