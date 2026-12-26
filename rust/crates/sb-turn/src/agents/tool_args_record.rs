//! `agents/tool-args-record.ts`: the record of a tool call's own arguments, as the run's trace
//! keeps it.

use sb_js::json::{Object, Value, stringify};
use sb_js::number::number_to_string;
use sb_js::{DepthGuard, JsString};

use crate::re::fixed;

/// As long as a declared evidence value may be, so one still compares whole.
const MAX_VALUE_CHARS: usize = 200;

/// How deep a value may nest before JavaScript's stack gives out.
const MAX_DEPTH: usize = 3126;

// Property names that name a credential.
fixed!(
    SECRET_NAME_RE,
    r"(?:key|token|secret|password|credential|auth|bearer|cookie|session_id)",
    "i"
);
// Credentials embedded in a value rather than named by its key.
fixed!(
    SECRET_VALUE_RE,
    r"(?:--?(?:token|key|secret|password|apikey)[= ]\S+|\bbearer\s+[\w.\-]{8,}|\bsk-[A-Za-z0-9_\-]{8,}|\bgh[pousr]_[A-Za-z0-9]{8,}|\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{6,})",
    "gi"
);

/// What a trace row carries for a call. `None` stands for `undefined`. A call made with no
/// arguments is recorded as that, not as nothing.
pub fn record_tool_args(input: Option<&Value>) -> Option<String> {
    if let Some(recorded) = summarize_tool_args(input) {
        return Some(recorded);
    }
    let none = matches!(input, Some(Value::Object(object))
        if object.iter().all(|(_, value)| is_blank(value, 0)));
    none.then(|| "{}".to_owned())
}

/// Nothing was asked for: absent, "", or a list or object holding only such values.
fn is_blank(value: &Value, depth: usize) -> bool {
    match value {
        Value::Undefined | Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => depth <= 3 && items.iter().all(|v| is_blank(v, depth + 1)),
        Value::Object(object) => depth <= 3 && object.iter().all(|(_, v)| is_blank(v, depth + 1)),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

/// A capped, redacted copy of a tool call's arguments for the trace.
pub fn summarize_tool_args(input: Option<&Value>) -> Option<String> {
    let owned;
    let object = match input? {
        Value::Object(object) => object,
        Value::Array(items) => {
            owned = items
                .iter()
                .enumerate()
                .map(|(i, v)| (i.to_string(), v.clone()))
                .collect::<Object>();
            &owned
        }
        _ => return None,
    };
    let mut out = Object::new();
    for (key, value) in object.iter() {
        if is_secret_name(key) {
            put(&mut out, key, JsString::from("<redacted>"));
            continue;
        }
        if is_blank(value, 0) {
            continue;
        }
        let text = match value {
            // Recording an argument must never interrupt a call that already ran.
            Value::Object(_) | Value::Array(_) => stringify_safe(value)?,
            Value::String(s) => s.clone(),
            Value::Bool(b) => JsString::from(if *b { "true" } else { "false" }),
            Value::Number(n) => JsString::from(number_to_string(*n).as_str()),
            Value::Undefined | Value::Null => JsString::new(),
        };
        let mut text = redact_secrets(&text);
        // Each field is capped, never the finished JSON.
        if text.len() > MAX_VALUE_CHARS {
            text = text.slice(0, Some(MAX_VALUE_CHARS as i64));
            text.push_str("…");
        }
        put(&mut out, key, text);
        if out.len() >= 12 {
            break;
        }
    }
    if out.is_empty() {
        return None;
    }
    stringify(&Value::Object(out)).ok()
}

/// `out[key] = text`: on a plain object a `__proto__` key sets no property.
fn put(out: &mut Object, key: &JsString, text: JsString) {
    if !key.units().iter().copied().eq("__proto__".encode_utf16()) {
        out.insert(key.clone(), Value::String(text));
    }
}

fn is_secret_name(key: &JsString) -> bool {
    SECRET_NAME_RE.clone().test(key.units())
}

fn redact_secrets(text: &JsString) -> JsString {
    let mut re = SECRET_VALUE_RE.clone();
    let replacement: Vec<u16> = "<redacted>".encode_utf16().collect();
    sb_js::jsre::replace_all(text.units(), &mut re, &replacement)
        .map_or_else(|_| text.clone(), JsString::from_units)
}

/// JSON for the trace, with nested credentials removed by name at every depth. `None` where
/// the original threw.
fn stringify_safe(value: &Value) -> Option<JsString> {
    let cleaned = clean(value, &mut DepthGuard::new(MAX_DEPTH))?;
    stringify(&cleaned)
        .ok()
        .map(|text| JsString::from(text.as_str()))
}

fn clean(value: &Value, depth: &mut DepthGuard) -> Option<Value> {
    depth
        .enter(|depth| match value {
            Value::Array(items) => items
                .iter()
                .map(|item| clean(item, depth))
                .collect::<Option<Vec<_>>>()
                .map(Value::Array),
            Value::Object(object) => {
                let mut out = Object::new();
                for (key, item) in object.iter() {
                    let item = if is_secret_name(key) {
                        Value::String(JsString::from("<redacted>"))
                    } else {
                        clean(item, depth)?
                    };
                    out.insert(key.clone(), item);
                }
                Some(Value::Object(out))
            }
            other => Some(other.clone()),
        })
        .ok()?
}
