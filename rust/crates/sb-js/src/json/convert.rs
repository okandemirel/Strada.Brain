//! Between [`Value`] and serde: ports hold structs, and their JSON text must be Node's.

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{Object, Value};

/// A serde value as JavaScript would hold it. Fails only where `serde_json` does (a map with
/// keys that are not strings, for one).
pub fn to_value<T: Serialize + ?Sized>(value: &T) -> Result<Value, serde_json::Error> {
    serde_json::to_value(value).map(Value::from)
}

/// Reads a struct out of a parsed value. A lone surrogate becomes U+FFFD.
pub fn from_value<T: DeserializeOwned>(value: &Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(value.to_serde())
}

impl From<serde_json::Value> for Value {
    fn from(value: serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(b),
            serde_json::Value::Number(n) => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
            serde_json::Value::String(s) => Value::String(s.into()),
            serde_json::Value::Array(a) => a.into(),
            serde_json::Value::Object(o) => Value::Object(o.into_iter().collect::<Object>()),
        }
    }
}

impl Value {
    /// The `serde_json` value: a whole number is an integer, so it reads into integer fields,
    /// a lone surrogate is U+FFFD, and `Undefined` is left out of objects.
    pub fn to_serde(&self) -> serde_json::Value {
        match self {
            Value::Undefined | Value::Null => serde_json::Value::Null,
            Value::Bool(b) => (*b).into(),
            Value::Number(n) => number(*n),
            Value::String(s) => s.to_string_lossy().into(),
            Value::Array(a) => a.iter().map(Value::to_serde).collect(),
            Value::Object(o) => serde_json::Value::Object(
                o.iter()
                    .filter(|(_, v)| **v != Value::Undefined)
                    .map(|(k, v)| (k.to_string_lossy(), v.to_serde()))
                    .collect(),
            ),
        }
    }
}

fn number(n: f64) -> serde_json::Value {
    // 2^63: below it every whole double is an `i64` exactly.
    let whole = n.fract() == 0.0 && n.abs() < 9_223_372_036_854_775_808.0;
    if whole && !(n == 0.0 && n.is_sign_negative()) {
        (n as i64).into()
    } else {
        serde_json::Number::from_f64(n).map_or(serde_json::Value::Null, serde_json::Value::Number)
    }
}
