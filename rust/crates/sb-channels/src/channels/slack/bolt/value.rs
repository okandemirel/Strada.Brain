//! What JavaScript does with a value of any kind, for payloads that are not of the shape they
//! should be: the libraries read them unchecked, and what they throw is seen.

use sb_js::json::Value;
use sb_js::number::number_to_string;

use super::{SlackError, member};

/// JavaScript's truthiness.
pub fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `typeof value`.
pub fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Undefined => "undefined",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        _ => "object",
    }
}

/// `${value}`.
pub fn to_text(value: &Value) -> String {
    match value {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        Value::Array(items) => {
            let shown = items.iter().map(|item| match item {
                Value::Undefined | Value::Null => String::new(),
                item => to_text(item),
            });
            shown.collect::<Vec<_>>().join(",")
        }
        _ => "[object Object]".to_owned(),
    }
}

/// What reading `key` of `undefined` or `null` throws.
pub fn reading(value: &Value, key: &str) -> SlackError {
    SlackError::new(format!(
        "Cannot read properties of {} (reading '{key}')",
        to_text(value)
    ))
}

/// `value.key`.
pub fn read<'a>(value: &'a Value, key: &str) -> Result<&'a Value, SlackError> {
    match value {
        Value::Undefined | Value::Null => Err(reading(value, key)),
        value => Ok(member(value, key)),
    }
}

/// `key in value`.
pub fn has(value: &Value, key: &str) -> Result<bool, SlackError> {
    match value {
        Value::Object(_) | Value::Array(_) => Ok(value.get(key).is_some()),
        value => Err(SlackError::new(format!(
            "Cannot use 'in' operator to search for '{key}' in {}",
            to_text(value)
        ))),
    }
}
