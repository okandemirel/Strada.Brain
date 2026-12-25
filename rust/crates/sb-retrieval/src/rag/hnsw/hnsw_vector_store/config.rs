//! `HNSWConfig` as an object: its member order is what `metadata.json` keeps, with whatever
//! other members a caller or a stored index gave it.

use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};

use crate::rag::hnsw::quantization::QuantizationType;

/// `DEFAULT_HNSW_CONFIG`.
pub fn default_hnsw_config() -> Object {
    let mut config = Object::new();
    config.insert("dimensions", Value::Number(1536.0));
    config.insert("maxElements", Value::Number(100_000.0));
    config.insert("M", Value::Number(16.0));
    config.insert("efConstruction", Value::Number(200.0));
    config.insert("efSearch", Value::Number(128.0));
    config.insert("metric", Value::String("cosine".into()));
    config.insert("quantization", Value::String("none".into()));
    config.insert("seed", Value::Number(42.0));
    config
}

/// `{ ...base, ...over }`: a member `over` holds as undefined still takes the place.
pub(super) fn spread(base: &mut Object, over: &Object) {
    for (key, value) in over.iter() {
        base.insert(key.clone(), value.clone());
    }
}

/// `Number(value)` for what a JSON text or a caller can hold.
pub(super) fn js_number(value: Option<&Value>) -> f64 {
    match value {
        None | Some(Value::Undefined) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => *n,
        Some(Value::String(s)) => to_number(&s.to_string_lossy()),
        Some(Value::Array(items)) => match items.as_slice() {
            [] => 0.0,
            [one @ (Value::Number(_) | Value::String(_) | Value::Null)] => match one {
                Value::Null => 0.0,
                other => js_number(Some(other)),
            },
            _ => f64::NAN,
        },
        Some(Value::Object(_)) => f64::NAN,
    }
}

/// `Math.max`: NaN wins.
pub(super) fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

pub(super) fn number(config: &Object, key: &str) -> f64 {
    js_number(config.get(key))
}

/// The member as a template string writes it.
pub(super) fn shown(config: &Object, key: &str) -> String {
    match config.get(key) {
        None | Some(Value::Undefined) => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Number(n)) => number_to_string(*n),
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(other) => number_to_string(js_number(Some(other))),
    }
}

pub(super) fn text_is(config: &Object, key: &str, text: &str) -> bool {
    matches!(config.get(key), Some(Value::String(s)) if s.to_utf8().is_some_and(|s| s == text))
}

/// The quantization asked for, when the member is truthy.
pub(super) fn quantization(config: &Object) -> Option<QuantizationType> {
    match config.get("quantization") {
        Some(Value::String(s)) if !s.is_empty() => {
            Some(QuantizationType::from(s.to_string_lossy().as_str()))
        }
        _ => None,
    }
}

/// The space the index is made for: cosine is the inner product of unit vectors.
pub(super) fn space_name(config: &Object) -> String {
    if text_is(config, "metric", "cosine") {
        "ip".to_owned()
    } else {
        shown(config, "metric")
    }
}
