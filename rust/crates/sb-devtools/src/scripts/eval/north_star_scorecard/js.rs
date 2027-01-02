//! What the script leans on JavaScript for: template literals, `Number()`, `===`, property
//! reads of parsed JSON and the errors that end a run.

use sb_js::json::{Object, Value};
use sb_js::jsre::{self, Match, RegExp};
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, JsError, JsString};

/// How a run ends early: `usageError`, an unknown `--campaign`, or a value the script threw.
#[derive(Clone, Debug, thiserror::Error)]
pub enum ScoreError {
    /// `err.usage`: the message alone is printed.
    #[error("{0}")]
    Usage(String),
    /// Any other thrown error. The stack the original prints after it is not ported.
    #[error("{name}: {message}")]
    Thrown { name: String, message: String },
}

impl ScoreError {
    pub fn thrown(name: &str, message: impl Into<String>) -> Self {
        ScoreError::Thrown {
            name: name.to_owned(),
            message: message.into(),
        }
    }

    /// `err.message`.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            ScoreError::Usage(m) => m,
            ScoreError::Thrown { message, .. } => message,
        }
    }
}

impl From<JsError> for ScoreError {
    fn from(e: JsError) -> Self {
        ScoreError::Thrown {
            name: format!("{:?}", e.kind),
            message: e.message,
        }
    }
}

impl From<sb_sqlite::DbError> for ScoreError {
    fn from(e: sb_sqlite::DbError) -> Self {
        ScoreError::thrown(e.name(), e.message())
    }
}

/// A piece of a template literal that needs no coercion that can throw.
pub trait Piece {
    fn push(&self, out: &mut Vec<u16>);
}

impl Piece for &str {
    fn push(&self, out: &mut Vec<u16>) {
        out.extend(self.encode_utf16());
    }
}
impl Piece for String {
    fn push(&self, out: &mut Vec<u16>) {
        out.extend(self.encode_utf16());
    }
}
impl Piece for JsString {
    fn push(&self, out: &mut Vec<u16>) {
        out.extend_from_slice(self.units());
    }
}
impl Piece for f64 {
    fn push(&self, out: &mut Vec<u16>) {
        out.extend(number_to_string(*self).encode_utf16());
    }
}
impl Piece for usize {
    fn push(&self, out: &mut Vec<u16>) {
        out.extend(self.to_string().encode_utf16());
    }
}
impl<T: Piece> Piece for &T
where
    T: ?Sized,
{
    fn push(&self, out: &mut Vec<u16>) {
        (**self).push(out);
    }
}

/// A template literal: the pieces one after the other.
macro_rules! js {
    ($($piece:expr),* $(,)?) => {{
        let mut out: Vec<u16> = Vec::new();
        $( $crate::scripts::eval::north_star_scorecard::js::Piece::push(&$piece, &mut out); )*
        sb_js::JsString::from_units(out)
    }};
}
pub(crate) use js;

/// `array.join(separator)` of strings.
#[must_use]
pub fn join(parts: &[JsString], separator: &str) -> JsString {
    sb_js::js_join(parts, separator)
}

/// A property of a parsed value; `Undefined` when there is none.
#[must_use]
pub fn prop<'a>(value: &'a Value, key: &str) -> &'a Value {
    const NONE: &Value = &Value::Undefined;
    value.get(key).unwrap_or(NONE)
}

/// `value === null || value === undefined`.
#[must_use]
pub fn nullish(value: &Value) -> bool {
    matches!(value, Value::Null | Value::Undefined)
}

#[must_use]
pub fn as_string(value: &Value) -> Option<&JsString> {
    match value {
        Value::String(s) => Some(s),
        _ => None,
    }
}

/// `value === "text"`.
#[must_use]
pub fn is_str(value: &Value, text: &str) -> bool {
    as_string(value).is_some_and(|s| s.units().iter().copied().eq(text.encode_utf16()))
}

#[must_use]
pub fn is_record(value: &Value) -> bool {
    matches!(value, Value::Object(_))
}

/// `a === b` for two values read apart: objects and arrays are then never the same one.
#[must_use]
pub fn strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        _ => false,
    }
}

/// The bytes of a blob column, which `sb-sqlite` hands over as `JSON.stringify` shows a Buffer.
pub fn blob_bytes(value: &Value) -> Option<Vec<u8>> {
    if !is_str(prop(value, "type"), "Buffer") {
        return None;
    }
    let data = prop(value, "data").as_array()?;
    Some(
        data.iter()
            .map(|b| b.as_number().map_or(0, |n| n as u8))
            .collect(),
    )
}

fn blob_text(value: &Value) -> Option<String> {
    blob_bytes(value).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// `` `${value}` ``.
pub fn template(value: &Value) -> Result<JsString, ScoreError> {
    Ok(match value {
        Value::String(s) => s.clone(),
        other => {
            JsString::from(sb_js::template_string(other, &mut DepthGuard::new(3000))?.as_str())
        }
    })
}

/// `` `${row.column}` ``: a blob prints its bytes.
pub fn column_template(value: &Value) -> Result<JsString, ScoreError> {
    match blob_text(value) {
        Some(text) => Ok(JsString::from(text.as_str())),
        None => template(value),
    }
}

/// `Number(value)` of a parsed value.
pub fn number(value: &Value) -> Result<f64, ScoreError> {
    Ok(match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        Value::String(s) => to_number(&s.to_string_lossy()),
        Value::Array(_) => to_number(&template(value)?.to_string_lossy()),
        Value::Object(o) if o.contains_key("toString") => {
            return Err(ScoreError::thrown(
                "TypeError",
                "Cannot convert object to primitive value",
            ));
        }
        Value::Object(_) => f64::NAN,
    })
}

/// `Number(row.column)`.
pub fn column_number(value: &Value) -> Result<f64, ScoreError> {
    match blob_text(value) {
        Some(text) => Ok(to_number(&text)),
        None => number(value),
    }
}

/// What an ordinary object already answers under `key` before anything is stored there.
fn inherited(key: &str) -> Option<String> {
    let name = match key {
        "constructor" => "Object",
        "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__"
        | "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toString"
        | "valueOf"
        | "toLocaleString" => key,
        _ => return None,
    };
    Some(format!("function {name}() {{ [native code] }}"))
}

/// `counts[key] = (counts[key] ?? 0) + 1` on a plain object.
pub fn bump(counts: &mut Object, key: &JsString) -> Result<(), ScoreError> {
    // Assigning a number or a string to `__proto__` does nothing.
    if key.to_utf8().as_deref() == Some("__proto__") {
        return Ok(());
    }
    let next = match counts.get(key.clone()) {
        Some(Value::Number(n)) => Value::Number(n + 1.0),
        Some(other) => Value::String(js![template(other)?, 1.0]),
        None => match key.to_utf8().as_deref().and_then(inherited) {
            Some(text) => Value::String(js![text, 1.0]),
            None => Value::Number(1.0),
        },
    };
    counts.insert(key.clone(), next);
    Ok(())
}

/// `new RegExp(source, flags)` of a source written in the script.
pub fn regex(source: &str, flags: &str) -> Result<RegExp, ScoreError> {
    Ok(RegExp::from_str(source, flags)?)
}

/// `[...text.matchAll(re)]`.
pub fn match_all(re: &RegExp, text: &[u16]) -> Result<Vec<Match>, ScoreError> {
    Ok(jsre::match_all(text, re)?)
}

/// `re.exec(text)`, or `re.test(text)` by whether there is a match.
pub fn exec(re: &mut RegExp, text: &[u16]) -> Result<Option<Match>, ScoreError> {
    re.last_index = 0;
    Ok(re.try_exec(text)?)
}

/// A group of a match as a string; empty when it took no part.
#[must_use]
pub fn group(m: &Match, text: &[u16], i: usize) -> JsString {
    JsString::from_units(m.group(text, i).map(<[u16]>::to_vec).unwrap_or_default())
}

#[must_use]
pub fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[must_use]
pub fn lossy(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `[...strings].sort()`.
pub fn sort_strings(strings: &mut [JsString]) {
    strings.sort_by(|a, b| a.units().cmp(b.units()));
}
