//! The first place two values differ, key order included.

use std::fmt;

use sb_js::json::{self, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    /// Where, as `$.ok.items[2].name`.
    pub path: String,
    pub expected: String,
    pub actual: String,
}

impl Difference {
    /// Two outcomes of different kinds, at the root.
    pub(crate) fn whole(expected: &Value, actual: &Value) -> Self {
        Difference {
            path: "$".to_owned(),
            expected: show(Some(expected)),
            actual: show(Some(actual)),
        }
    }
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "at {}: the original gave {}, Rust gave {}",
            self.path, self.expected, self.actual
        )
    }
}

fn show(value: Option<&Value>) -> String {
    let text = value.map_or_else(
        || "nothing".to_owned(),
        |v| json::stringify(v).unwrap_or_else(|e| e.message),
    );
    if sb_js::len16(&text) > 200 {
        format!("{}...", sb_js::slice16(&text, 0, Some(200)))
    } else {
        text
    }
}

pub fn first_difference(expected: &Value, actual: &Value) -> Option<Difference> {
    walk("$".to_owned(), expected, actual)
}

fn differ(path: String, expected: Option<&Value>, actual: Option<&Value>) -> Option<Difference> {
    Some(Difference {
        path,
        expected: show(expected),
        actual: show(actual),
    })
}

fn walk(path: String, expected: &Value, actual: &Value) -> Option<Difference> {
    match (expected, actual) {
        (Value::Array(a), Value::Array(b)) => {
            for i in 0..a.len().max(b.len()) {
                let at = format!("{path}[{i}]");
                let found = match (a.get(i), b.get(i)) {
                    (Some(a), Some(b)) => walk(at, a, b),
                    (a, b) => differ(at, a, b),
                };
                if found.is_some() {
                    return found;
                }
            }
            None
        }
        (Value::Object(a), Value::Object(b)) => {
            let (mut left, mut right) = (a.iter(), b.iter());
            loop {
                match (left.next(), right.next()) {
                    (None, None) => return None,
                    (Some((k, a)), Some((other, b))) if k == other => {
                        if let Some(found) = walk(format!("{path}.{k}"), a, b) {
                            return Some(found);
                        }
                    }
                    (a, b) => {
                        let key = |entry: Option<(&sb_js::JsString, &Value)>| {
                            entry.map(|(k, _)| Value::from(k.clone()))
                        };
                        return differ(format!("{path} (key)"), key(a).as_ref(), key(b).as_ref());
                    }
                }
            }
        }
        // By bits, so that `-0` is not `0`.
        (Value::Number(a), Value::Number(b)) if a.to_bits() == b.to_bits() => None,
        (Value::Number(_), Value::Number(_)) => differ(path, Some(expected), Some(actual)),
        _ if expected == actual => None,
        _ => differ(path, Some(expected), Some(actual)),
    }
}
