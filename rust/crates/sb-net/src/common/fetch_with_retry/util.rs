//! What was thrown, in words a log line can carry.

use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_js::number::number_to_string;

use crate::net::Thrown;

/// `describeThrown`: the message, Node's `code`, `errno`, `syscall` and `hostname`, and the
/// cause chain two deep, cut at 300.
pub fn describe_thrown(thrown: &Thrown) -> JsString {
    describe(thrown, 0)
}

fn describe(thrown: &Thrown, depth: u8) -> JsString {
    match thrown {
        Thrown::Undefined | Thrown::Value(Value::Null) => return thrown.to_string().into(),
        Thrown::Value(Value::String(s)) if s.is_empty() => return "(empty string thrown)".into(),
        Thrown::Value(Value::String(s)) => return s.clone(),
        Thrown::Value(Value::Number(_) | Value::Bool(_) | Value::Undefined) => {
            return thrown.to_string().into();
        }
        _ => {}
    }

    let mut parts: Vec<JsString> = Vec::new();
    let mut cause: Option<Thrown> = None;
    let field = |key: &str, value: &Value| -> Option<JsString> {
        let mut said: JsString = format!("{key}=").into();
        match value {
            Value::String(s) => said.push(s),
            Value::Number(n) => said.push_str(&number_to_string(*n)),
            _ => return None,
        }
        Some(said)
    };
    match thrown {
        Thrown::Error(e) => {
            if !e.message.is_empty() {
                parts.push(e.message.clone());
            }
            parts.extend(e.code.as_ref().and_then(|c| field("code", c)));
            parts.extend(e.errno.and_then(|n| field("errno", &Value::Number(n))));
            for (key, value) in [("syscall", &e.syscall), ("hostname", &e.hostname)] {
                parts.extend(value.as_ref().map(|v| {
                    let mut said: JsString = format!("{key}=").into();
                    said.push(v);
                    said
                }));
            }
            cause.clone_from(&e.cause);
        }
        Thrown::Quota(q) => parts.push(q.message.clone()),
        Thrown::Value(Value::Object(object)) => {
            for key in ["code", "errno", "syscall", "hostname"] {
                parts.extend(object.get(key).and_then(|v| field(key, v)));
            }
            cause = object
                .get("cause")
                .map(|value| Thrown::Value(value.clone()));
        }
        Thrown::Value(_) | Thrown::Undefined => {}
    }

    if parts.is_empty() {
        let tag = match thrown {
            Thrown::Error(e) if e.dom => "[object DOMException]",
            Thrown::Value(Value::Array(_)) => "[object Array]",
            Thrown::Value(_) => "[object Object]",
            _ => "[object Error]",
        };
        let json = match thrown {
            Thrown::Value(v) => stringify(v).ok(),
            _ => thrown.json(),
        };
        parts.push(match json {
            Some(json) if json != "{}" => json.into(),
            _ => format!("({tag})").into(),
        });
    }

    let nothing = |c: &Thrown| {
        matches!(
            c,
            Thrown::Undefined | Thrown::Value(Value::Null | Value::Undefined)
        )
    };
    if let Some(cause) = cause.filter(|c| depth < 2 && !nothing(c)) {
        let mut said: JsString = "caused by ".into();
        said.push(&describe(&cause, depth + 1));
        parts.push(said);
    }

    let mut joined = JsString::new();
    for (at, part) in parts.iter().enumerate() {
        if at > 0 {
            joined.push_str(" ");
        }
        joined.push(part);
    }
    joined.slice(0, Some(300))
}
