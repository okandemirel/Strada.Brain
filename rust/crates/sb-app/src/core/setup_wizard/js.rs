//! What JavaScript does with the members of a request body, which is parsed JSON of any shape.

use sb_js::json::{Object, Value};
use sb_js::number::to_number;
use sb_js::{DepthGuard, template_string, trim};

/// Nesting at which Node gives up on an array it joins into a text.
const JOIN_DEPTH: usize = 4_400;

/// What a member of the body can throw, in V8's words.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{0}")]
pub struct Thrown(pub String);

/// `config[key]`; `None` stands for `undefined`.
pub(super) fn member<'a>(config: &'a Object, key: &str) -> Option<&'a Value> {
    config.get(key).filter(|v| !matches!(v, Value::Undefined))
}

/// `if (value)`.
pub(super) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `String(value)`.
pub(super) fn string_of(value: Option<&Value>) -> Result<String, Thrown> {
    match value {
        None => Ok("undefined".to_owned()),
        Some(value) => {
            template_string(value, &mut DepthGuard::new(JOIN_DEPTH)).map_err(|e| Thrown(e.message))
        }
    }
}

/// `Number(value)`.
pub(super) fn number_of(value: Option<&Value>) -> Result<f64, Thrown> {
    Ok(match value {
        None | Some(Value::Undefined) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => *n,
        other => to_number(&string_of(other)?),
    })
}

/// `typeof value === "string"`, as its text.
pub(super) fn text(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(|s| s.to_string_lossy())
}

/// `value === expected` of a text.
pub(super) fn is(value: Option<&Value>, expected: &str) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|s| *s == *expected)
}

/// `value?.trim()`: `spelled` is how V8 names the callee when the value has no `trim`.
pub(super) fn trimmed(value: Option<&Value>, spelled: &str) -> Result<Option<String>, Thrown> {
    match value {
        None | Some(Value::Null | Value::Undefined) => Ok(None),
        Some(Value::String(s)) => Ok(Some(trim(&s.to_string_lossy()).to_owned())),
        Some(_) => Err(Thrown(format!("{spelled} is not a function"))),
    }
}
