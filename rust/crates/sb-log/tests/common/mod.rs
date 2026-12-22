//! What the sb-log tests share: the fixtures' packed text and invented keys built from parts.

#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_replay::{Case, Outcome};

/// An invented key, built from its parts so that no secret scanner sees one.
pub fn fake_key(prefix: &str, body: &str) -> String {
    format!("{prefix}{body}")
}

fn text(value: &Value) -> JsString {
    match value {
        Value::String(s) => s.clone(),
        value => {
            let mut out = JsString::new();
            for piece in value.get("$p").and_then(Value::as_array).unwrap() {
                match piece.as_array() {
                    Some([unit, count]) => {
                        let unit = unit.as_str().unwrap();
                        for _ in 0..count.as_number().unwrap() as usize {
                            out.push(unit);
                        }
                    }
                    _ => out.push(piece.as_str().unwrap()),
                }
            }
            out
        }
    }
}

/// Reads what `fixtures/sb-log/pack.mjs` wrote.
pub fn unpack(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(unpack).collect()),
        Value::Object(o) if o.contains_key("$p") => Value::String(text(value)),
        Value::Object(o) if o.contains_key("$o") => {
            let mut out = Object::new();
            for entry in o.get("$o").and_then(Value::as_array).unwrap() {
                let [k, v] = entry.as_array().unwrap() else {
                    panic!("not an entry: {entry:?}");
                };
                out.insert(text(k), unpack(v));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub fn fixture(unit: &str, name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(unit)
        .join(name)
}

/// The cases of a packed fixture, unpacked.
pub fn packed_cases(name: &str) -> Vec<Case> {
    let mut cases = sb_replay::load(&fixture("sb-log", name)).unwrap();
    for case in &mut cases {
        case.input = unpack(&case.input);
        if let Outcome::Ok(value) = &case.expect {
            case.expect = Outcome::Ok(unpack(value));
        }
    }
    cases
}

pub fn check(cases: &[Case], run: impl FnMut(&Case) -> Outcome) {
    assert!(!cases.is_empty(), "no cases");
    let report = sb_replay::replay(cases, run);
    assert!(report.failed == 0, "{report}");
}

pub fn args(case: &Case) -> &[Value] {
    case.input.as_array().unwrap_or_default()
}

pub fn string(value: &Value) -> JsString {
    value
        .as_str()
        .cloned()
        .unwrap_or_else(|| panic!("not a string: {value:?}"))
}

pub fn utf8(value: &Value) -> String {
    string(value).to_utf8().unwrap()
}

pub fn list<const N: usize>(items: [Value; N]) -> Value {
    Value::Array(items.into_iter().collect())
}
