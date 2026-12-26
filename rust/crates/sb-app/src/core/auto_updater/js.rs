//! What the original does with a value it read from JSON and cast to the type it hoped for.

use std::fs;

use sb_js::json::{self, Value};
use sb_js::{DepthGuard, JsString, number, template_string};

/// Arrays inside arrays beyond this read as the empty text.
const TEMPLATE_DEPTH: usize = 10_000;

/// `JSON.parse(fs.readFileSync(file, "utf-8"))`, or nothing when either throws.
pub(crate) fn read_json(file: &str) -> Option<Value> {
    json::parse(&read_text(file).ok()?).ok()
}

/// `fs.readFileSync(file, "utf-8")`.
pub(crate) fn read_text(file: &str) -> std::io::Result<String> {
    fs::read(file).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `value ?? …` keeps it: it is there and not `null`.
pub(crate) fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

/// `${value}`.
pub(crate) fn text(value: &Value) -> JsString {
    match value {
        Value::String(s) => s.clone(),
        other => template_string(other, &mut DepthGuard::new(TEMPLATE_DEPTH))
            .unwrap_or_default()
            .into(),
    }
}

/// `${value}` of a property that may not be there.
pub(crate) fn optional(value: Option<&Value>) -> JsString {
    value.map_or_else(|| "undefined".into(), text)
}

/// `Number(value)`.
pub(crate) fn to_number(value: Option<&Value>) -> f64 {
    match value {
        None | Some(Value::Undefined) => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => *n,
        Some(other) => number::to_number(&text(other).to_string_lossy()),
    }
}

/// `a === b` for values that came from two parses, so two objects are never the same.
pub(crate) fn strict_equals(a: Option<&Value>, b: Option<&Value>) -> bool {
    let missing = Value::Undefined;
    let a = a.unwrap_or(&missing);
    let b = b.unwrap_or(&missing);
    match (a, b) {
        (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        _ => false,
    }
}

/// `text.split("\n", 1)[0]`.
pub(crate) fn first_line(text: &JsString) -> JsString {
    let end = text.units().iter().position(|&u| u == u16::from(b'\n'));
    end.map_or_else(
        || text.clone(),
        |end| text.slice(0, Some(i64::try_from(end).unwrap_or(i64::MAX))),
    )
}

pub(crate) fn join(parts: &[&JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// `string.trim()`.
pub(crate) fn trim(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}
