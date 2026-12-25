// Helpers of a test file are test code, which may unwrap.
#![allow(clippy::unwrap_used, dead_code)]

use std::path::PathBuf;

use sb_js::json::{Object, Value};
use sb_replay::{Case, to_number};
use sb_sqlite::Db;

pub const START: f64 = 1_790_000_000_000.0;
/// The byte the recording scripts pin `randomUUID` and `randomBytes` to.
pub const BYTE: u8 = 0xab;

/// The fixtures of the unit; `SB_REC1_FIXTURES` points a run at a held-out recording.
pub fn fixtures() -> PathBuf {
    std::env::var_os("SB_REC1_FIXTURES").map_or_else(
        || crate::common::fixture("W4-REC1"),
        PathBuf::from,
    )
}

pub fn committed(name: &str) -> PathBuf {
    crate::common::fixture("W4-REC1").join(name)
}

/// An input as the recording script held it: `{"$js": ...}` back to its value.
pub fn decode(value: &Value) -> Value {
    match value {
        Value::Object(o) if o.get("$js").is_some() => match o.get("$js").and_then(Value::as_str) {
            Some(s) if *s == "undefined" => Value::Undefined,
            _ => Value::Number(to_number(value)),
        },
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), decode(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(decode).collect()),
        other => other.clone(),
    }
}

/// An output as the recording script writes it.
pub fn encode(value: &Value) -> Value {
    match value {
        Value::Undefined => object(vec![("$js", "undefined".into())]),
        Value::Number(n) if n.is_nan() => object(vec![("$js", "NaN".into())]),
        Value::Number(n) if n.is_infinite() => object(vec![(
            "$js",
            if *n > 0.0 { "Infinity" } else { "-Infinity" }.into(),
        )]),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), encode(v))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(encode).collect()),
        other => other.clone(),
    }
}

/// An object of these entries; an `undefined` one is left out, as JSON leaves it.
pub fn object(entries: Vec<(&str, Value)>) -> Value {
    Value::Object(
        entries
            .into_iter()
            .filter(|(k, v)| *k == "$js" || !matches!(v, Value::Undefined))
            .collect(),
    )
}

pub fn arg(args: &[Value], i: usize) -> &Value {
    static UNDEFINED: Value = Value::Undefined;
    match args.get(i) {
        Some(Value::Null) | None => &UNDEFINED,
        Some(value) => value,
    }
}

pub fn opt_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(sb_js::JsString::to_string_lossy)
}

pub fn str_of(value: &Value) -> String {
    opt_str(Some(value)).unwrap_or_default()
}

pub fn opt_num(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_number)
}

pub fn num(value: &Value) -> f64 {
    value.as_number().unwrap_or(f64::NAN)
}

pub fn fields(value: &Value) -> &Object {
    value.as_object().expect("an object argument")
}

pub fn thrown(name: &str, message: &str, root: &str) -> Value {
    object(vec![(
        "err",
        object(vec![
            ("name", name.into()),
            ("message", message.replace(root, "$T").into()),
        ]),
    )])
}

pub fn gave(value: Value) -> Value {
    Value::Object([("ok", value)].into_iter().collect())
}

/// The steps of a session case, and the database it starts from.
pub fn session(case: &Case) -> (Vec<Vec<Value>>, Option<String>) {
    let input = decode(&case.input);
    let steps = input
        .get("steps")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|step| step.as_array().unwrap().to_vec())
        .collect();
    (steps, opt_str(input.get("from")))
}

pub fn db() -> Db {
    Db::spawn().unwrap()
}
