//! What JavaScript does with a value read from a file nobody validated.

use sb_js::JsString;
use sb_js::json::Value;

/// `value.key`; `undefined` on anything that is no object.
pub(crate) fn prop(value: Option<&Value>, key: &str) -> Value {
    value
        .and_then(|v| v.get(key))
        .cloned()
        .unwrap_or(Value::Undefined)
}

pub(crate) fn is_nullish(value: &Value) -> bool {
    matches!(value, Value::Undefined | Value::Null)
}

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `String(value)`.
pub(crate) fn to_text(value: &Value) -> JsString {
    match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string().as_str().into(),
        Value::Number(n) => sb_js::number::number_to_string(*n).as_str().into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut out = JsString::new();
            for (at, item) in items.iter().enumerate() {
                if at > 0 {
                    out.push_str(",");
                }
                if !is_nullish(item) {
                    out.push(&to_text(item));
                }
            }
            out
        }
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `Number(value)`.
pub(crate) fn to_number(value: &Value) -> f64 {
    match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        Value::String(_) | Value::Array(_) | Value::Object(_) => {
            sb_js::number::to_number(&to_text(value).to_string_lossy())
        }
    }
}

/// `value + 1`.
pub(crate) fn plus_one(value: &Value) -> Value {
    match value {
        Value::String(_) | Value::Array(_) | Value::Object(_) => {
            let mut text = to_text(value);
            text.push_str("1");
            Value::String(text)
        }
        other => Value::Number(to_number(other) + 1.0),
    }
}

/// `a > b`: by code unit when both are strings, else as numbers.
pub(crate) fn greater(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.units() > b.units(),
        _ => to_number(a) > to_number(b),
    }
}

/// `a === b`, for what a parsed file or a record holds.
pub(crate) fn strict_equals(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::Array(_) | Value::Object(_), _) => false,
        _ => a == b,
    }
}

/// `Math.max(a, b)`: NaN wins.
pub(crate) fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || (a == 0.0 && b == 0.0 && b.is_sign_negative()) {
        a
    } else {
        b
    }
}

/// `Math.min(a, b)`: NaN wins.
pub(crate) fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a < b || (a == 0.0 && b == 0.0 && a.is_sign_negative()) {
        a
    } else {
        b
    }
}
