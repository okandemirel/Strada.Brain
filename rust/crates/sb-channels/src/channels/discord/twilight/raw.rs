//! Reading Discord's JSON as `discord.js` reads it: a member that is not there is not an error.

use sb_js::json::{Object, Value};

/// The text of a member.
pub(super) fn text(value: &Value, key: &str) -> Option<String> {
    let found = value.get(key)?.as_str()?;
    Some(found.to_string_lossy())
}

pub(super) fn number(value: &Value, key: &str) -> Option<f64> {
    match value.get(key) {
        Some(Value::Number(n)) => Some(*n),
        _ => None,
    }
}

pub(super) fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub(super) fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or(&[])
}

pub(super) fn texts(value: &Value, key: &str) -> Vec<String> {
    let strings = list(value, key).iter().filter_map(Value::as_str);
    strings.map(|s| s.to_string_lossy()).collect()
}

/// An object of the members, in this order.
pub(super) fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    let mut object = Object::new();
    for (key, value) in members {
        object.insert(key, value);
    }
    Value::Object(object)
}

pub(super) fn string(text: &str) -> Value {
    Value::String(text.into())
}
