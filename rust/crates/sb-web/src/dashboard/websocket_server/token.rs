//! `Buffer.from(payload?.token ?? "")` on a value that `JSON.parse` made, and `String(value)`
//! on one.

use sb_js::json::{Object, Value};
use sb_js::number::{number_to_string, to_number};
use sb_js::{DepthGuard, JsString};

/// The conversion threw.
#[derive(Debug)]
pub(super) struct Threw;

/// From this length on the buffer is taken not to be had, as Node's allocation fails; where
/// that starts for Node is the machine's memory.
const MAX_LENGTH: f64 = 4_294_967_296.0;
/// How deep `String(array)` goes before Node's stack is out, measured on this server.
const JOIN_DEPTH: usize = 4_564;

/// `String(value)`, or the message of what it throws. An object with its own `toString`, which parsed JSON never makes callable,
/// cannot be converted.
pub(super) fn js_string_of(value: &Value) -> Result<JsString, String> {
    string_at(value, &mut DepthGuard::new(JOIN_DEPTH))
}

fn string_at(value: &Value, depth: &mut DepthGuard) -> Result<JsString, String> {
    Ok(match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => if *b { "true" } else { "false" }.into(),
        Value::Number(n) => number_to_string(*n).into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => depth
            .enter(|deeper| {
                let mut out = JsString::new();
                for (at, item) in items.iter().enumerate() {
                    if at > 0 {
                        out.push_str(",");
                    }
                    if !matches!(item, Value::Null | Value::Undefined) {
                        out.push(&string_at(item, deeper)?);
                    }
                }
                Ok::<_, String>(out)
            })
            .map_err(|error| error.message)??,
        Value::Object(object) if object.contains_key("toString") => {
            return Err("Cannot convert object to primitive value".to_owned());
        }
        Value::Object(_) => "[object Object]".into(),
    })
}

/// `ToUint8(element)`.
fn byte(element: &Value) -> Result<u8, Threw> {
    let number = match element {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        other => to_number(&js_string_of(other).map_err(|_| Threw)?.to_string_lossy()),
    };
    if !number.is_finite() {
        return Ok(0);
    }
    Ok(number.trunc().rem_euclid(256.0) as u8)
}

/// The bytes, or `None` for a buffer longer than `limit`: it matches no token.
type Bytes = Result<Option<Vec<u8>>, Threw>;

/// `fromArrayLike` of an array.
fn from_array(items: &[Value], limit: usize) -> Bytes {
    let mut out = Vec::new();
    for item in items {
        out.push(byte(item)?);
    }
    Ok((out.len() <= limit).then_some(out))
}

/// `fromArrayLike` of an object with a numeric `length`.
fn from_array_like(object: &Object, length: f64, limit: usize) -> Bytes {
    if length <= 0.0 {
        return Ok(Some(Vec::new()));
    }
    if length >= MAX_LENGTH {
        return Err(Threw);
    }
    let length = length.trunc();
    // Every element is converted, and only those the object names can throw.
    for (key, value) in object.iter() {
        let index = key.to_utf8().and_then(|key| {
            let index: u32 = key.parse().ok()?;
            (index.to_string() == key).then_some(index)
        });
        if index.is_some_and(|index| f64::from(index) < length) {
            byte(value)?;
        }
    }
    if length > limit as f64 {
        return Ok(None);
    }
    let mut out = Vec::new();
    for at in 0..length as usize {
        let element = object.get(at.to_string().as_str());
        out.push(byte(element.unwrap_or(&Value::Undefined))?);
    }
    Ok(Some(out))
}

/// `Buffer.from(value)`, where `value` is the token or, for a missing one, `""`.
pub(super) fn buffer_from(value: &Value, limit: usize) -> Bytes {
    match value {
        Value::String(s) => {
            let bytes = s.to_string_lossy().into_bytes();
            Ok(Some(bytes).filter(|b| b.len() <= limit))
        }
        Value::Array(items) => from_array(items, limit),
        Value::Object(object) => {
            // `value.valueOf && value.valueOf()`: an own `valueOf` is no function, so a truthy
            // one cannot be called and a falsy one is the result.
            match object.get("valueOf") {
                Some(Value::String(s)) if s.is_empty() => return Ok(Some(Vec::new())),
                Some(own) if sb_js::json::truthy(own) => return Err(Threw),
                _ => {}
            }
            match object.get("length") {
                Some(Value::Number(length)) => from_array_like(object, *length, limit),
                Some(_) => Ok(Some(Vec::new())),
                None => match (object.get("type"), object.get("data")) {
                    (Some(Value::String(kind)), Some(Value::Array(data))) if *kind == "Buffer" => {
                        from_array(data, limit)
                    }
                    _ => Err(Threw),
                },
            }
        }
        _ => Err(Threw),
    }
}
