//! What the tests of this crate share.

// Not every test file uses every helper.
#![allow(dead_code, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use sb_js::JsString;
use sb_js::json::{Object, Value};

/// A file of this unit's recordings, or of the folder `SB_FIXTURE_DIR` names: inputs the
/// committed fixtures do not hold.
pub fn fixture(name: &str) -> PathBuf {
    if let Some(held_out) = std::env::var_os("SB_FIXTURE_DIR") {
        return Path::new(&held_out).join(name);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sb-tasks/W8-TSK1")
        .join(name)
}

/// The property, unless it is absent, `null` or `undefined`.
pub fn opt<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined) && v.get("$js").is_none())
}

pub fn text(value: &Value, key: &str) -> JsString {
    opt(value, key)
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default()
}

pub fn num(value: &Value, key: &str) -> f64 {
    // What JSON cannot hold is recorded as `{ "$js": "NaN" }`.
    let named = value.get(key).and_then(|v| v.get("$js"));
    if let Some(n) = named.and_then(Value::as_str) {
        return n.to_string().parse().unwrap_or(0.0);
    }
    opt(value, key).and_then(Value::as_number).unwrap_or(0.0)
}

pub fn flag(value: &Value, key: &str) -> bool {
    opt(value, key).and_then(Value::as_bool).unwrap_or(false)
}

pub fn arr<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    opt(value, key).and_then(Value::as_array).unwrap_or(&[])
}

pub fn strings(values: &[JsString]) -> Value {
    values
        .iter()
        .map(|v| Value::from(v.clone()))
        .collect::<Vec<_>>()
        .into()
}

pub fn obj(properties: Vec<(&str, Value)>) -> Value {
    Value::Object(properties.into_iter().collect::<Object>())
}
