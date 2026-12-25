//! Takes what is not ported out of what the original gave.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome};

/// The tables of the original that nothing reads and the port does not make.
fn left_out(name: &str) -> bool {
    [
        "solutions",
        "evolution_proposals",
        "error_patterns_fts",
        "idx_solutions_pattern",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

/// A dump without the left-out objects, and the factor columns' values aside.
pub fn without_left_out(dump: &Value) -> Value {
    let mut out = dump.as_object().cloned().unwrap_or_default();
    let master: Vec<Value> = dump
        .get("master")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|entry| {
            let is = |key| {
                entry
                    .get(key)
                    .and_then(Value::as_str)
                    .map(JsString::to_string_lossy)
                    .unwrap_or_default()
            };
            !left_out(&is("name"))
                && !left_out(&is("tbl_name"))
                && !is("sql").contains("error_patterns_fts")
        })
        .cloned()
        .collect();
    out.insert("master", Value::Array(master));
    if let Some(tables) = dump.get("tables").and_then(Value::as_object) {
        let kept: Object = tables
            .iter()
            .filter(|(name, _)| !left_out(&name.to_string_lossy()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        out.insert("tables", Value::Object(kept));
    }
    Value::Object(out)
}

/// The factor members, which are not ported.
fn without_factors(value: &Value) -> Value {
    match value {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| {
                    let k = k.to_string_lossy();
                    !(k.starts_with("factor") && k.chars().nth(6).is_some_and(char::is_uppercase))
                })
                .map(|(k, v)| (k.clone(), without_factors(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_factors).collect()),
        other => other.clone(),
    }
}

/// The database that the original itself wrote has every table, and the port changes none.
fn keeps_all(case: &Case) -> bool {
    case.input
        .get("db")
        .and_then(Value::as_str)
        .is_some_and(|db| db.to_string_lossy().ends_with("written.db"))
}

/// Takes what is not ported out of an expectation.
pub fn expected(case: &mut Case) {
    if case.op != "steps" {
        return;
    }
    let keep = keeps_all(case);
    let steps = case
        .input
        .get("steps")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .to_vec();
    let Outcome::Ok(Value::Array(results)) = &case.expect else {
        return;
    };
    let results = results
        .iter()
        .zip(steps)
        .map(|(result, step)| {
            let op = step.as_array().and_then(|s| s[0].as_str()).cloned();
            match op.map(|op| op.to_string_lossy()).as_deref() {
                Some("dump") if !keep => match (result.as_object(), result.get("ok")) {
                    (Some(o), Some(dump)) => {
                        let mut o = o.clone();
                        o.insert("ok", without_left_out(dump));
                        Value::Object(o)
                    }
                    _ => result.clone(),
                },
                Some("dump") => result.clone(),
                _ => without_factors(result),
            }
        })
        .collect();
    case.expect = Outcome::Ok(Value::Array(results));
}
