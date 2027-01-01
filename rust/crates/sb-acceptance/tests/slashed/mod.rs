//! The recorded paths are those of the original on Unix. On Windows `path.join` writes `\`, as
//! the original's does there, so what a case says of its own paths is compared with `/` written.

// Each replay uses one of the two.
#![allow(dead_code)]

use sb_js::JsString;
use sb_js::json::{Object, Value};

/// A path with Unix's separator, on Windows; as it is elsewhere.
pub fn path(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_owned()
    }
}

/// On Windows, `value` with Unix's separator in each path that starts at `placeholder`, up to a
/// quote or the end of the line; the rest of every string, and every other system's, as it is.
pub fn under(value: &Value, placeholder: &str) -> Value {
    if !cfg!(windows) {
        return value.clone();
    }
    match value {
        Value::String(text) => Value::String(under_text(text, placeholder)),
        Value::Array(items) => Value::Array(items.iter().map(|v| under(v, placeholder)).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (k.clone(), under(v, placeholder)))
                .collect::<Object>(),
        ),
        other => other.clone(),
    }
}

fn under_text(text: &JsString, placeholder: &str) -> JsString {
    let mark: Vec<u16> = placeholder.encode_utf16().collect();
    let mut units = text.units().to_vec();
    let mut i = 0;
    let mut in_path = false;
    while i < units.len() {
        if units[i..].starts_with(&mark) {
            in_path = true;
            i += mark.len();
            continue;
        }
        let unit = units[i];
        if b"\"'\n".iter().any(|&end| unit == u16::from(end)) {
            in_path = false;
        }
        // `\x00` is a zero byte written out, not a separator.
        let written_out = units.get(i + 1) == Some(&u16::from(b'x'));
        if in_path && unit == u16::from(b'\\') && !written_out {
            units[i] = u16::from(b'/');
        }
        i += 1;
    }
    JsString::from_units(units)
}
