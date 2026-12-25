//! What the originals do with values read from outside JSON: property reads that throw on
//! `null` and `undefined`, optional chains, truthiness and coercion to text.

use sb_contracts::AppError;
use sb_js::DepthGuard;
use sb_js::json::{self, Object, Value};
use sb_js::template_string;
use sb_js::{JsError, JsString};

pub(crate) fn js_error(error: JsError) -> AppError {
    AppError {
        name: format!("{:?}", error.kind),
        ..AppError::new(error.message)
    }
}

pub(crate) fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

pub(crate) fn json_parse(text: &str) -> Result<Value, AppError> {
    json::parse(text).map_err(js_error)
}

pub(crate) fn json_stringify(value: &Value) -> Result<String, AppError> {
    json::stringify(value).map_err(js_error)
}

/// `value.key`, which throws when `value` is `null` or `undefined`.
pub(crate) fn prop<'a>(value: Option<&'a Value>, key: &str) -> Result<Option<&'a Value>, AppError> {
    match value {
        None | Some(Value::Undefined) => Err(type_error(format!(
            "Cannot read properties of undefined (reading '{key}')"
        ))),
        Some(Value::Null) => Err(type_error(format!(
            "Cannot read properties of null (reading '{key}')"
        ))),
        Some(value) => Ok(opt(Some(value), key)),
    }
}

/// `value?.key`.
pub(crate) fn opt<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    value
        .and_then(|v| v.get(key))
        .filter(|v| !matches!(v, Value::Undefined))
}

/// `value?.[0]`.
pub(crate) fn first(value: Option<&Value>) -> Option<&Value> {
    match value {
        Some(Value::Array(items)) => items.first(),
        Some(Value::Object(object)) => object.get("0"),
        _ => None,
    }
}

/// Neither `null` nor `undefined`: what `??` keeps.
pub(crate) fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `String(value)` for text built from a value.
pub(crate) fn text_of(value: &Value) -> JsString {
    match value {
        Value::String(s) => s.clone(),
        other => template_string(other, &mut DepthGuard::new(10_000))
            .unwrap_or_default()
            .into(),
    }
}

/// `value ?? fallback` read as text.
pub(crate) fn text_or(value: Option<&Value>, fallback: &str) -> JsString {
    present(value).map_or_else(|| fallback.into(), text_of)
}

/// A token count: `value ?? 0`.
pub(crate) fn count(value: Option<&Value>) -> f64 {
    present(value).map_or(0.0, |v| v.as_number().unwrap_or(f64::NAN))
}

/// An object literal, keys in the order given.
pub(crate) fn object<const N: usize>(entries: [(&str, Value); N]) -> Object {
    let mut o = Object::new();
    for (key, value) in entries {
        o.insert(key, value);
    }
    o
}

pub(crate) fn value<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(object(entries))
}
