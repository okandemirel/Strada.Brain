//! One recorded call, made on the port.

mod pure;
mod steps;
mod timed;

use sb_js::JsString;
use sb_js::json::Value;
use sb_replay::Outcome;

pub fn arg(input: &Value, i: usize) -> Value {
    input
        .as_array()
        .and_then(|a| a.get(i))
        .cloned()
        .unwrap_or(Value::Null)
}

/// As the original got it: `{ "$js": "undefined" }` is absent, `{ "$js": "NaN" }` a number.
pub fn given(value: &Value) -> Value {
    let undefined =
        |v: &Value| v.get("$js").and_then(Value::as_str) == Some(&JsString::from("undefined"));
    match value {
        v if undefined(v) => Value::Null,
        v if v.get("$js").is_some() => Value::Number(sb_replay::to_number(v)),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, v)| !undefined(v))
                .map(|(k, v)| (k.clone(), given(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(given).collect()),
        other => other.clone(),
    }
}

pub fn js(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

pub fn text(value: &Value) -> String {
    js(value).to_string_lossy()
}

pub fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap_or_default()
        .iter()
        .map(text)
        .collect()
}

pub fn texts(items: &[String]) -> Value {
    Value::Array(items.iter().map(|s| Value::from(s.as_str())).collect())
}

pub fn js_texts(items: &[JsString]) -> Value {
    Value::Array(items.iter().map(|s| Value::String(s.clone())).collect())
}

pub fn run(op: &str, input: &Value) -> Outcome {
    let input = given(input);
    match op {
        "steps" => Outcome::Ok(steps::run(&arg(&input, 0), false)),
        "checkSteps" => Outcome::Ok(steps::run(&arg(&input, 0), true)),
        "timedQueue" => Outcome::Ok(timed::learning_queue(&input)),
        "embeddingQueue" => Outcome::Ok(timed::embedding_queue(&input)),
        "queue" => Outcome::Ok(pure::queue(&input)),
        "archive" => Outcome::Ok(pure::archive(&arg(&input, 0))),
        _ => Outcome::Ok(pure::run(op, &input)),
    }
}
