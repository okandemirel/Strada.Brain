//! The recorded world's JSON, read into the port's types, and the values the trace is made of.

use sb_js::JsString;
use sb_js::json::{Object, Value};

pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => Some(*n),
        _ => None,
    }
}

pub fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .get(key)
        .filter(|v| !matches!(v, Value::Null | Value::Undefined))
}

pub fn has(value: &Value, key: &str) -> bool {
    value.get(key).is_some()
}

pub fn js(value: &Value, key: &str) -> Option<JsString> {
    get(value, key).and_then(Value::as_str).cloned()
}

pub fn text(value: &Value, key: &str) -> Option<String> {
    js(value, key).map(|s| s.to_string_lossy())
}

pub fn string(value: &Value, key: &str) -> String {
    text(value, key).unwrap_or_default()
}

pub fn num(value: &Value, key: &str) -> Option<f64> {
    get(value, key).and_then(number)
}

pub fn flag(value: &Value, key: &str) -> Option<bool> {
    get(value, key).and_then(Value::as_bool)
}

pub fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    get(value, key).and_then(Value::as_array).unwrap_or(&[])
}

pub fn strings(value: &Value, key: &str) -> Vec<String> {
    items(value, key)
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.to_string_lossy())
        .collect()
}

/// [`strings`] with every string as it is, lone surrogates and all.
pub fn js_strings(value: &Value, key: &str) -> Vec<JsString> {
    items(value, key)
        .iter()
        .filter_map(Value::as_str)
        .cloned()
        .collect()
}

pub fn optional(value: Option<impl Into<Value>>) -> Value {
    value.map_or(Value::Null, Into::into)
}

/// An object; an entry without a value is left out, as `JSON.stringify` leaves `undefined` out.
pub fn object(entries: Vec<(&str, Option<Value>)>) -> Value {
    let mut out = Object::new();
    for (key, value) in entries {
        if let Some(value) = value {
            out.insert(key, value);
        }
    }
    Value::Object(out)
}

/// The names ending in `Ago` become that long before `start`, under the name without it.
pub fn placed(value: &Value, start: f64) -> Value {
    if let Some(list) = value.as_array() {
        return list
            .iter()
            .map(|item| placed(item, start))
            .collect::<Vec<_>>()
            .into();
    }
    let Some(map) = value.as_object() else {
        return value.clone();
    };
    let mut out = Object::new();
    for (key, item) in map.iter() {
        let name = key.to_string_lossy();
        match name.strip_suffix("Ago") {
            Some(name) => out.insert(name, start - number(item).unwrap()),
            None => out.insert(key.clone(), placed(item, start)),
        };
    }
    Value::Object(out)
}

/// `YYYY-MM-DDTHH:mm:ss.sssZ` at the head of `text`, as the milliseconds it names.
fn iso_at(text: &[u8]) -> Option<f64> {
    let shape = b"dddd-dd-ddTdd:dd:dd.dddZ";
    if text.len() < shape.len() {
        return None;
    }
    let fits = shape.iter().zip(text).all(|(want, have)| match want {
        b'd' => have.is_ascii_digit(),
        other => have == other,
    });
    if !fits {
        return None;
    }
    let part = |from: usize, to: usize| -> i64 {
        std::str::from_utf8(&text[from..to])
            .unwrap()
            .parse()
            .unwrap()
    };
    let (year, month, day) = (part(0, 4), part(5, 7), part(8, 10));
    // Days since 1970-01-01 of a proleptic Gregorian date.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let month = (month + 9) % 12;
    let of_year = (153 * month + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    let seconds = days * 86_400 + part(11, 13) * 3600 + part(14, 16) * 60 + part(17, 19);
    Some((seconds * 1000 + part(20, 23)) as f64)
}

fn relative_text(text: &str, start: f64) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut at = 0;
    let mut copied = 0;
    while at < bytes.len() {
        match iso_at(&bytes[at..]) {
            Some(ms) if (ms - start).abs() < 1e9 => {
                out.push_str(text.get(copied..at).unwrap());
                out.push_str(&format!(
                    "<{}>",
                    sb_js::number::number_to_string(ms - start)
                ));
                at += 24;
                copied = at;
            }
            _ => at += 1,
        }
    }
    out.push_str(text.get(copied..).unwrap());
    out
}

/// Times near the start of the scenario are counted from it, as numbers and as ISO text.
pub fn normalized(value: &Value, start: f64) -> Value {
    match value {
        Value::Array(list) => list
            .iter()
            .map(|item| normalized(item, start))
            .collect::<Vec<_>>()
            .into(),
        Value::Object(map) => {
            let mut out = Object::new();
            for (key, item) in map.iter() {
                out.insert(key.clone(), normalized(item, start));
            }
            Value::Object(out)
        }
        Value::String(s) => {
            let text = s.to_string_lossy();
            // Text cut inside a surrogate pair holds no time and stays as it is.
            if text.contains('\u{FFFD}') {
                value.clone()
            } else {
                relative_text(&text, start).into()
            }
        }
        _ => match number(value) {
            Some(n) if n > 1.5e12 && (n - start).abs() < 1e9 => (n - start).into(),
            _ => value.clone(),
        },
    }
}

/// What a scripted service raises: `plain:` stands for a thrown value that is no `Error`, which
/// the original words as the value itself.
pub(super) fn thrown(message: String) -> sb_contracts::AppError {
    sb_contracts::AppError::new(message.strip_prefix("plain:").unwrap_or(&message))
}
