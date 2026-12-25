//! A column of a row, as the original's code reads the property.

use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_js::number::{number_to_string, to_number};

use super::Result;

pub(super) fn text(row: &Object, key: &str) -> String {
    jstext(row, key).to_string_lossy()
}

pub(super) fn jstext(row: &Object, key: &str) -> JsString {
    match row.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => number_to_string(*n).into(),
        _ => JsString::new(),
    }
}

/// `row.key ?? undefined`.
pub(super) fn optional_text(row: &Object, key: &str) -> Option<String> {
    optional_jstext(row, key).map(|s| s.to_string_lossy())
}

pub(super) fn optional_jstext(row: &Object, key: &str) -> Option<JsString> {
    match row.get(key) {
        None | Some(Value::Null) => None,
        Some(_) => Some(jstext(row, key)),
    }
}

/// `row.key ? row.key : undefined` of a text.
pub(super) fn filled_text(row: &Object, key: &str) -> Option<String> {
    optional_text(row, key).filter(|s| !s.is_empty())
}

pub(super) fn optional_number(row: &Object, key: &str) -> Option<f64> {
    match row.get(key) {
        Some(Value::Number(n)) => Some(*n),
        Some(Value::String(s)) => Some(to_number(&s.to_string_lossy())),
        _ => None,
    }
}

pub(super) fn number(row: &Object, key: &str) -> f64 {
    optional_number(row, key).unwrap_or_default()
}

/// `row.key ? row.key : undefined` of a number.
pub(super) fn filled_number(row: &Object, key: &str) -> Option<f64> {
    optional_number(row, key).filter(|n| *n != 0.0 && !n.is_nan())
}

/// `JSON.parse(row.key)`.
pub(super) fn parse(row: &Object, key: &str) -> Result<Value> {
    Ok(match row.get(key) {
        Some(Value::String(s)) => json::parse_js(s)?,
        // `JSON.parse` of what is no text reads its `String(..)`.
        Some(Value::Number(n)) => Value::Number(*n),
        _ => Value::Null,
    })
}

/// `row.key ? JSON.parse(row.key) : undefined`.
pub(super) fn parse_filled(row: &Object, key: &str) -> Result<Option<Value>> {
    match row.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(json::parse_js(s)?)),
        Some(Value::Number(n)) if *n != 0.0 => Ok(Some(Value::Number(*n))),
        _ => Ok(None),
    }
}

/// A value or SQL NULL.
pub(super) fn optional<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}
