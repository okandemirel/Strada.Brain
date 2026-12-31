//! What the original did in the same scenarios: `rust/fixtures/sb-web/W10-WEBT1/cases.json`,
//! written by `record.ts` beside it.

use serde_json::Value;

/// One scenario of the recording.
pub fn recorded(scenario: &str) -> Value {
    let cases: Value = serde_json::from_str(include_str!(
        "../../../../fixtures/sb-web/W10-WEBT1/cases.json"
    ))
    .unwrap();
    cases[scenario].clone()
}

/// The recording's mask: every number under a time's name.
#[allow(dead_code)] // only the supervisor frames carry times
pub fn mask(value: &Value) -> Value {
    fn under(value: &Value, key: &str) -> Value {
        match value {
            Value::Number(_) if key == "timestamp" || key.ends_with("At") => "<time>".into(),
            Value::Array(items) => items.iter().map(|v| under(v, "")).collect(),
            Value::Object(members) => members
                .iter()
                .map(|(k, v)| (k.clone(), under(v, k)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            other => other.clone(),
        }
    }
    under(value, "")
}
