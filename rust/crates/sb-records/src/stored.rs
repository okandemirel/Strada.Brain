//! What JavaScript makes of a stored value whose type is not the one the column was given.

use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};

/// The bytes of `{ type: "Buffer", data: [...] }`, which is also what a blob column reads as.
fn buffer_data(object: &Object) -> Option<Vec<u8>> {
    let is_buffer = object.get("type")?.as_str().is_some_and(|t| *t == "Buffer");
    is_buffer.then(|| bytes(object.get("data").and_then(Value::as_array)))?
}

fn bytes(items: Option<&[Value]>) -> Option<Vec<u8>> {
    Some(items?.iter().map(byte).collect())
}

/// One element written to a `Uint8Array`.
fn byte(value: &Value) -> u8 {
    // An array is the number of its text: one element stands for itself (of the elements only
    // numbers and strings read as a number that way), none or several give 0.
    let mut value = value;
    if let Value::Array(_) = value {
        while let Value::Array(items) = value {
            match items.as_slice() {
                [only] => value = only,
                _ => return 0,
            }
        }
        if matches!(value, Value::Bool(_)) {
            return 0;
        }
    }
    let number = match value {
        Value::Number(n) => *n,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => to_number(&s.to_string_lossy()),
        _ => 0.0,
    };
    if number.is_finite() {
        number.trunc().rem_euclid(256.0) as u8
    } else {
        0
    }
}

/// `Boolean(value)`.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// The text `JSON.parse` reads of a column.
pub(crate) fn json_source(column: Option<&Value>) -> String {
    match column {
        Some(Value::String(s)) => s.to_string_lossy(),
        Some(Value::Number(n)) => number_to_string(*n),
        Some(Value::Object(blob)) => {
            String::from_utf8_lossy(&buffer_data(blob).unwrap_or_default()).into_owned()
        }
        _ => "null".to_owned(),
    }
}

/// [`json_source`] of a column that is only parsed when it is truthy.
pub(crate) fn filled_json(row: &Object, key: &str) -> Option<String> {
    let column = row.get(key).filter(|v| truthy(v));
    column.map(|v| json_source(Some(v)))
}

/// `Buffer.from(value, "base64")` of parsed JSON that is no string; `None` is its `TypeError`.
pub(crate) fn buffer_from(value: &Value) -> Option<Vec<u8>> {
    match value {
        Value::Array(items) => bytes(Some(items)),
        Value::Object(object) => buffer_data(object),
        _ => None,
    }
}
