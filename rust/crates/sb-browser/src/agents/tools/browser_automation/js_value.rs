//! A value as `page.evaluate` gives it, and JavaScript's text of a value.

use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, JsString};

use super::error::{BrowserError, thrown};

const MAX_DEPTH: usize = 2_000;

/// What Playwright parses an evaluation result into.
#[derive(Clone, Debug, PartialEq)]
pub enum JsValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    BigInt(String),
    String(JsString),
    /// A `Date`, as the text `toJSON` gives; `None` for an invalid one.
    Date(Option<String>),
    /// A `URL`, as its `href`.
    Url(String),
    RegExp,
    /// An `Error`: the `name` Playwright assigns to it.
    Error(String),
    Array(Vec<JsValue>),
    Object(Vec<(JsString, JsValue)>),
    /// A reference back to a value that holds it, with what `JSON.stringify` says of the circle
    /// after its first line.
    Circular(String),
}

impl JsValue {
    /// The value `JSON.stringify` sees, `toJSON` applied.
    pub fn to_json(&self) -> Result<Value, BrowserError> {
        self.json_of(&mut DepthGuard::new(MAX_DEPTH))
    }

    fn json_of(&self, guard: &mut DepthGuard) -> Result<Value, BrowserError> {
        let mut inner = |value: &JsValue| {
            guard
                .enter(|guard| value.json_of(guard))
                .map_err(|e| thrown(e.to_string()))?
        };
        Ok(match self {
            JsValue::Undefined => Value::Undefined,
            JsValue::Null | JsValue::Date(None) => Value::Null,
            JsValue::Bool(b) => Value::Bool(*b),
            JsValue::Number(n) => Value::Number(*n),
            JsValue::BigInt(_) => return Err(thrown("Do not know how to serialize a BigInt")),
            JsValue::String(s) => Value::String(s.clone()),
            JsValue::Date(Some(text)) | JsValue::Url(text) => Value::String(text.as_str().into()),
            JsValue::RegExp => Value::Object(Object::new()),
            JsValue::Error(name) => {
                let mut object = Object::new();
                object.insert("name", Value::String(name.as_str().into()));
                Value::Object(object)
            }
            JsValue::Array(items) => {
                Value::Array(items.iter().map(&mut inner).collect::<Result<_, _>>()?)
            }
            JsValue::Object(entries) => {
                let mut object = Object::new();
                for (key, value) in entries {
                    object.insert(key.clone(), inner(value)?);
                }
                Value::Object(object)
            }
            JsValue::Circular(path) => {
                return Err(thrown(format!(
                    "Converting circular structure to JSON{path}"
                )));
            }
        })
    }

    /// `typeof result === "object" ? JSON.stringify(result, null, 2) : String(result)`.
    pub fn result_text(&self) -> Result<JsString, BrowserError> {
        Ok(match self {
            JsValue::Undefined => "undefined".into(),
            JsValue::Bool(b) => b.to_string().into(),
            JsValue::Number(n) => number_to_string(*n).into(),
            JsValue::BigInt(digits) => digits.as_str().into(),
            JsValue::String(s) => s.clone(),
            object => {
                let text = sb_js::json::stringify_pretty(&object.to_json()?, "  ")
                    .map_err(|e| thrown(e.to_string()))?;
                text.into()
            }
        })
    }
}

/// `!value` is false.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.units().is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub(crate) fn nullish(value: &Value) -> bool {
    matches!(value, Value::Undefined | Value::Null)
}

/// `value ?? other`.
pub(crate) fn or_else(value: &Value, other: Value) -> Value {
    if nullish(value) { other } else { value.clone() }
}

/// `` `${value}` ``. An object with a `toString` of its own has none that can be called.
pub(crate) fn js_text(value: &Value) -> Result<JsString, BrowserError> {
    text_of(value, &mut DepthGuard::new(MAX_DEPTH))
}

fn text_of(value: &Value, guard: &mut DepthGuard) -> Result<JsString, BrowserError> {
    Ok(match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string().into(),
        Value::Number(n) => number_to_string(*n).into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut units = Vec::new();
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    units.push(u16::from(b','));
                }
                if !nullish(item) {
                    let text = guard
                        .enter(|guard| text_of(item, guard))
                        .map_err(|e| thrown(e.to_string()))??;
                    units.extend_from_slice(text.units());
                }
            }
            JsString::from_units(units)
        }
        Value::Object(object) => {
            if object.contains_key("toString") {
                return Err(thrown("Cannot convert object to primitive value"));
            }
            "[object Object]".into()
        }
    })
}

/// [`js_text`] as UTF-8, for URLs and paths.
pub(crate) fn js_str(value: &Value) -> Result<String, BrowserError> {
    Ok(js_text(value)?.to_string_lossy())
}

/// `Number(value)`.
pub(crate) fn js_number(value: &Value) -> Result<f64, BrowserError> {
    Ok(match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        _ => to_number(&js_str(value)?),
    })
}
