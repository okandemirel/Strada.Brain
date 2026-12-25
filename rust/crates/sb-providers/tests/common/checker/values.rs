//! Reading a recorded case, and writing a result as the recorder did.

use crate::common::chain::logs;
use sb_contracts::agents::providers::provider_core_interface::ProviderServedBy;
use sb_contracts::{AppError, ErrorClass};
use sb_js::JsString;
use sb_js::json::{self, Object, Value};
use sb_providers::agents::providers::provider_health::*;
use sb_replay::to_number;

/// The recorder's `START`.
pub const RECORDED_START: f64 = 1_800_000_000_000.0;

pub fn string(v: &Value) -> Option<String> {
    v.as_str().map(JsString::to_string_lossy)
}

pub fn opt(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(string)
}

pub fn text(v: &Value, key: &str) -> String {
    opt(v, key).unwrap_or_default()
}

pub fn js(v: &Value, key: &str) -> JsString {
    v.get(key)
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default()
}

pub fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).map(to_number)
}

pub fn flag(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).unwrap_or_default()
}

pub fn strings(v: &Value, key: &str) -> Vec<String> {
    list(v, key).iter().filter_map(string).collect()
}

pub fn pairs(v: &Value, key: &str) -> Vec<(String, Value)> {
    v.get(key)
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.to_string_lossy(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}

pub fn obj<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Object(fields.into_iter().collect::<Object>())
}

pub fn or_null<T: Into<Value>>(v: Option<T>) -> Value {
    v.map_or(Value::Null, Into::into)
}

pub fn s(text: impl AsRef<str>) -> Value {
    Value::from(text.as_ref())
}

/// What `JSON.parse(JSON.stringify(value))` leaves, its times on the recorder's clock.
pub fn plain(v: &Value, begun: f64) -> Value {
    match v {
        Value::Number(x) if !x.is_finite() => Value::Null,
        Value::Number(x) if (x - begun).abs() < 3e10 => Value::Number(x - begun + RECORDED_START),
        Value::Number(x) => Value::Number(if *x == 0.0 { 0.0 } else { *x }),
        Value::Undefined => Value::Null,
        Value::Array(items) => Value::Array(items.iter().map(|v| plain(v, begun)).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(_, v)| **v != Value::Undefined)
                .map(|(k, v)| (k.clone(), plain(v, begun)))
                .collect::<Object>(),
        ),
        // A time the health file holds as text, or in a sentence.
        Value::String(text) => Value::String(on_recorded_clock(text, begun)),
        other => other.clone(),
    }
}

pub fn on_recorded_clock(text: &JsString, begun: f64) -> JsString {
    let near = |t: f64| (t - begun).abs() < 3e10;
    let said = text.to_string_lossy();
    if let Ok(t) = said.parse::<f64>()
        && near(t)
    {
        return (t - begun + RECORDED_START).to_string().as_str().into();
    }
    // "kimi (down until <ISO time>)"
    if let Some((before, time)) = said.split_once(" until ")
        && let Some(time) = time.strip_suffix(')')
        && near(sb_js::date::parse(time))
    {
        let time = sb_js::date::parse(time) - begun + RECORDED_START;
        let time = sb_js::date::to_iso_string(time).unwrap();
        return format!("{before} until {time})").as_str().into();
    }
    text.clone()
}

pub fn log_lines() -> Value {
    let line = |l: crate::common::chain::Line| {
        let meta = json::parse(&l.meta).unwrap_or(Value::Null);
        obj([
            ("level", s(l.level)),
            ("message", s(l.message)),
            ("meta", meta),
        ])
    };
    Value::Array(logs().into_iter().map(line).collect())
}

pub fn entries(health: &ProviderHealthRegistry) -> Value {
    let entry = |(name, entry): (String, ProviderHealthEntry)| Value::Array(vec![s(name), entry.0]);
    Value::Array(health.get_all_entries().into_iter().map(entry).collect())
}

pub fn error_of(f: &Value) -> AppError {
    let message = text(f, "message");
    if let Some(retry_after_ms) = num(f, "retryAfterMs") {
        return AppError {
            name: "QuotaExhaustedError".to_owned(),
            class: Some(ErrorClass::QuotaExhausted { retry_after_ms }),
            ..AppError::new(message)
        };
    }
    AppError {
        class: num(f, "status").map(ErrorClass::ApiStatus),
        ..AppError::new(message)
    }
}

pub fn new_health() -> ProviderHealthRegistry {
    ProviderHealthRegistry::new(PartialHealthConfig::default(), Default::default())
}

/// Who answered.
pub fn served_json(by: &ProviderServedBy) -> Value {
    obj([
        ("provider", s(&by.provider)),
        ("model", by.model.as_deref().map_or(Value::Undefined, s)),
    ])
}
