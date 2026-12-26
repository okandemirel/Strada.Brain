//! The bodies `@slack/web-api` sends and the ones Bolt reads: Node's `querystring`, and a
//! `form-data` of one Buffer.

use sb_js::JsString;
use sb_js::json::{Value, stringify};
use sb_js::number::number_to_string;

use super::SlackError;

/// `querystring.escape`: a lone trailing high surrogate is a `URIError`; any other surrogate
/// takes the unit after it.
fn escape(units: &[u16], out: &mut String) -> Result<(), SlackError> {
    let mut rest = units.iter().copied();
    while let Some(unit) = rest.next() {
        let code = match unit {
            0xd800..=0xdfff => {
                let low = rest
                    .next()
                    .ok_or_else(|| SlackError::new("URI malformed"))?;
                0x10000 + ((u32::from(unit & 0x3ff) << 10) | u32::from(low & 0x3ff))
            }
            _ => u32::from(unit),
        };
        let Some(c) = char::from_u32(code) else {
            continue;
        };
        if c.is_ascii_alphanumeric() || "!'()*-._~".contains(c) {
            out.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    Ok(())
}

/// What a member of the arguments is sent as; `None` for `undefined` and `null`.
pub fn serialized(value: &Value) -> Result<Option<JsString>, SlackError> {
    Ok(Some(match value {
        Value::Undefined | Value::Null => return Ok(None),
        Value::String(s) => s.clone(),
        Value::Number(n) => number_to_string(*n).into(),
        Value::Bool(b) => b.to_string().into(),
        other => stringify(other)
            .map_err(|e| SlackError::new(e.message.to_string()))?
            .into(),
    }))
}

/// `serializeApiCallData` without binary data: `application/x-www-form-urlencoded`.
pub fn form_body(args: &Value) -> Result<String, SlackError> {
    let mut out = String::new();
    let Some(members) = args.as_object() else {
        return Ok(out);
    };
    for (key, value) in members.iter() {
        let Some(value) = serialized(value)? else {
            continue;
        };
        if !out.is_empty() {
            out.push('&');
        }
        escape(key.units(), &mut out)?;
        out.push('=');
        escape(value.units(), &mut out)?;
    }
    Ok(out)
}

/// The `multipart/form-data` body of `{ body: <Buffer> }`, as `form-data` writes it.
pub fn file_form(boundary: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"body\"; filename=\"Untitled\"\r\nContent-Type: application/octet-stream\r\n\r\n"
    )
    .into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    out
}

fn unescape(text: &str) -> String {
    // Bytes are what is decoded here.
    #[allow(clippy::disallowed_methods)]
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    let hex = |b: u8| char::from(b).to_digit(16);
    while let Some(byte) = rest.next() {
        match byte {
            b'+' => bytes.push(b' '),
            b'%' => {
                let mut ahead = rest.clone();
                let (high, low) = (ahead.next(), ahead.next());
                match (high.and_then(hex), low.and_then(hex)) {
                    (Some(high), Some(low)) => {
                        bytes.push((high * 16 + low) as u8);
                        rest = ahead;
                    }
                    // A `%` that starts no escape stays.
                    _ => bytes.push(b'%'),
                }
            }
            other => bytes.push(other),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `querystring.parse`: a key that comes again gives an array.
pub fn parse_form(body: &str) -> Value {
    let mut out = sb_js::json::Object::new();
    for pair in body.split('&').filter(|p| !p.is_empty()).take(1000) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (key, value) = (unescape(key), Value::from(unescape(value)));
        let merged = match out.get(key.as_str()) {
            None => value,
            Some(Value::Array(items)) => {
                let mut items = items.clone();
                items.push(value);
                Value::Array(items)
            }
            Some(first) => Value::Array(vec![first.clone(), value]),
        };
        out.insert(key, merged);
    }
    Value::Object(out)
}
