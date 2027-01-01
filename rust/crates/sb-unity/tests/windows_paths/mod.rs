//! The recordings are Unix's. Where a tool shows what `path.join` or `path.relative` gave, the
//! original writes `\` on Windows, as the port does: those are compared with `/`.

use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome};

/// What the port gave for a case, with those paths as the recording has them.
pub fn as_recorded(case: &Case, outcome: Outcome) -> Outcome {
    if !cfg!(windows) {
        return outcome;
    }
    match outcome {
        Outcome::Ok(value) => Outcome::Ok(walk(&value, case.op == "cli")),
        thrown => thrown,
    }
}

fn walk(value: &Value, whole: bool) -> Value {
    match value {
        Value::String(text) => match text.to_utf8() {
            Some(text) => Value::from(shown(&text, whole).as_str()),
            None => value.clone(),
        },
        Value::Array(items) => Value::Array(items.iter().map(|v| walk(v, whole)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), walk(v, whole)))
                .collect::<Object>(),
        ),
        _ => value.clone(),
    }
}

fn shown(text: &str, whole: bool) -> String {
    if whole || text.starts_with("Strada Project Analysis") {
        return text.replace('\\', "/");
    }
    // `path.relative` of a refused output path.
    let mut parts = text.split("resolves outside Assets/ (");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.push_str("resolves outside Assets/ (");
        match part.split_once(") — ") {
            Some((relative, rest)) => {
                out.push_str(&relative.replace('\\', "/"));
                out.push_str(") — ");
                out.push_str(rest);
            }
            None => out.push_str(part),
        }
    }
    out
}
