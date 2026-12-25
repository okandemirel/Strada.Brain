//! What JavaScript makes of the unchecked input of the tools: the casts of the original check
//! nothing, so a value of another kind is coerced or throws.

use std::sync::LazyLock;

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::{self, Object, Value};
use sb_js::jsre::RegExp;
use sb_js::{DepthGuard, JsError, JsString, template_string};

const DEPTH: usize = 3000;

pub(super) fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

pub(super) fn thrown(error: JsError) -> AppError {
    AppError {
        name: format!("{:?}", error.kind),
        ..AppError::new(error.message)
    }
}

/// `String(value)`, and `${value}`.
pub(super) fn string_of(value: &Value) -> Result<JsString, AppError> {
    match value {
        Value::String(s) => Ok(s.clone()),
        other => template_string(other, &mut DepthGuard::new(DEPTH))
            .map(|s| JsString::from(s.as_str()))
            .map_err(thrown),
    }
}

/// `input[key] ?? fallback`, `None` where that is the fallback.
pub(super) fn given<'a>(input: &'a Object, key: &str) -> Option<&'a Value> {
    input
        .get(key)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

/// `String(input[key] ?? "")`.
pub(super) fn string_or_empty(input: &Object, key: &str) -> Result<JsString, AppError> {
    given(input, key).map_or_else(|| Ok(JsString::new()), string_of)
}

pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Undefined => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `value.length`, where it has one.
pub(super) fn length_of(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(o) => o.get("length"),
        _ => None,
    }
}

pub(super) enum Length {
    /// An array's or a string's.
    Own(usize),
    /// Whatever an object holds under `length`, or `undefined`.
    Other(Value),
}

pub(super) fn length(value: &Value) -> Length {
    match value {
        Value::Array(items) => Length::Own(items.len()),
        Value::String(s) => Length::Own(s.len()),
        other => Length::Other(length_of(other).cloned().unwrap_or(Value::Undefined)),
    }
}

impl Length {
    /// `length === n`.
    pub(super) fn is(&self, n: f64) -> bool {
        match self {
            Length::Own(len) => *len as f64 == n,
            Length::Other(v) => matches!(v, Value::Number(m) if *m == n),
        }
    }

    /// `length > n`.
    pub(super) fn exceeds(&self, n: f64) -> Result<bool, AppError> {
        Ok(match self {
            Length::Own(len) => *len as f64 > n,
            Length::Other(Value::Undefined) => false,
            Length::Other(Value::Null) => 0.0 > n,
            Length::Other(Value::Number(m)) => *m > n,
            Length::Other(Value::Bool(b)) => f64::from(u8::from(*b)) > n,
            Length::Other(v) => sb_js::number::to_number(&string_of(v)?.to_string_lossy()) > n,
        })
    }
}

/// `for (const item of value)`, the value being the variable `name`.
pub(super) fn iterate(value: &Value, name: &str) -> Result<Vec<Value>, AppError> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(s) => Ok(char::decode_utf16(s.units().iter().copied())
            .map(|c| {
                let mut units = [0; 2];
                let part = match c {
                    Ok(c) => c.encode_utf16(&mut units).to_vec(),
                    Err(e) => vec![e.unpaired_surrogate()],
                };
                Value::String(JsString::from_units(part))
            })
            .collect()),
        _ => Err(type_error(format!("{name} is not iterable"))),
    }
}

/// `value.map`, `value.some`: only an array has them.
pub(super) fn array<'a>(
    value: &'a Value,
    name: &str,
    method: &str,
) -> Result<&'a [Value], AppError> {
    match value {
        Value::Array(items) => Ok(items),
        _ => Err(type_error(format!("{name}.{method} is not a function"))),
    }
}

/// `item.key` of a list element.
pub(super) fn property(item: &Value, key: &str) -> Result<Value, AppError> {
    match item {
        Value::Null | Value::Undefined => Err(type_error(format!(
            "Cannot read properties of {} (reading '{key}')",
            if matches!(item, Value::Null) {
                "null"
            } else {
                "undefined"
            }
        ))),
        Value::Object(o) => Ok(o.get(key).cloned().unwrap_or(Value::Undefined)),
        _ => Ok(Value::Undefined),
    }
}

fn fixed(source: &str, flags: &str) -> RegExp {
    match RegExp::from_str(source, flags) {
        Ok(re) => re,
        Err(e) => panic!(
            "a fixed expression does not compile: {source}: {}",
            e.message
        ),
    }
}

pub(super) fn matches(re: &RegExp, text: &JsString) -> Result<bool, AppError> {
    re.clone().try_test(text.units()).map_err(thrown)
}

macro_rules! regex {
    ($name:ident, $source:expr) => {
        static $name: LazyLock<RegExp> = LazyLock::new(|| fixed($source, ""));
    };
}

regex!(IDENTIFIER, r"^[A-Za-z_][A-Za-z0-9_]*$");
regex!(
    DOTTED,
    r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*$"
);
regex!(INJECTING, r"[;{}()=]");
regex!(LINE_BREAK, r"[\n\r]");
regex!(TYPE_NAME, r"^[A-Za-z_][A-Za-z0-9_<>, \[\].?]*$");

/// `!value || value.length > 256`.
fn refused_outright(value: &Value) -> Result<bool, AppError> {
    Ok(!truthy(value) || length(value).exceeds(256.0)?)
}

/// `isValidCSharpIdentifier(value, allowDots)` of a value of any kind.
pub(super) fn is_identifier(value: &Value, allow_dots: bool) -> Result<bool, AppError> {
    if refused_outright(value)? {
        return Ok(false);
    }
    let re = if allow_dots { &DOTTED } else { &IDENTIFIER };
    matches(re, &string_of(value)?)
}

/// `isValidCSharpType(value)` of a value of any kind.
pub(super) fn is_type(value: &Value) -> Result<bool, AppError> {
    if refused_outright(value)? {
        return Ok(false);
    }
    let text = string_of(value)?;
    if matches(&INJECTING, &text)? || matches(&LINE_BREAK, &text)? {
        return Ok(false);
    }
    matches(&TYPE_NAME, &text)
}

/// A value that is a name already checked.
pub(super) fn name_value(name: &JsString) -> Value {
    Value::String(name.clone())
}

/// Text made of pieces, some of which may hold a lone surrogate.
pub(super) fn text(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

pub(super) fn js(s: impl AsRef<str>) -> JsString {
    JsString::from(s.as_ref())
}

/// `parts.join(separator)`.
pub(super) fn join(parts: &[JsString], separator: &str) -> JsString {
    let separator = js(separator);
    JsString::from_units(
        parts
            .iter()
            .map(|p| p.units().to_vec())
            .collect::<Vec<_>>()
            .join(separator.units()),
    )
}

pub(super) fn succeeded(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        content: content.into(),
        ..ToolExecutionResult::default()
    }
}

pub(super) fn failed(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        content: content.into(),
        is_error: Some(true),
        metadata: None,
    }
}

/// A tool's `inputSchema`, held as the text `JSON.stringify` makes of the original's.
pub(super) fn schema(text: &str) -> Object {
    match json::parse(text) {
        Ok(Value::Object(ref o)) => o.clone(),
        _ => Object::new(),
    }
}
