//! What one call becomes on its way to the sinks: winston's merge of the meta, the redaction
//! format, and the ring buffer's own pass.

use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString, len16};

use super::{Level, LogEntry};
use crate::secret_patterns::{
    apply_secret_patterns, default_secret_patterns, sanitize_secrets_quiet,
};

/// Serialized meta longer than this is kept as a preview.
const MAX_META_BYTES: usize = 2048;
/// A longer message is cut in the ring buffer.
const MAX_MESSAGE_LENGTH: i64 = 4096;
/// Deeper values become `[Depth]`.
const MAX_META_DEPTH: usize = 10;
/// The cap of one redacted string of a log line.
const MAX_LOG_TEXT_LENGTH: f64 = 64.0 * 1024.0;

const SERVICE: &str = "strada-brain";

fn redact_text(text: &JsString) -> Result<JsString, JsError> {
    apply_secret_patterns(text, default_secret_patterns(), MAX_LOG_TEXT_LENGTH).map(|r| r.content)
}

/// JavaScript's truth of a value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `String(value)`, as a template literal shows it.
fn to_js_string(value: &Value, depth: usize) -> JsString {
    match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => (if *b { "true" } else { "false" }).into(),
        Value::Number(n) => sb_js::number::number_to_string(*n).into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut out = JsString::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(",");
                }
                if !matches!(item, Value::Undefined | Value::Null) && depth < MAX_META_DEPTH {
                    out.push(&to_js_string(item, depth + 1));
                }
            }
            out
        }
        Value::Object(_) => "[object Object]".into(),
    }
}

/// winston's `%s`, `%d` and the like, which make it drop the meta.
fn has_format_token(message: &JsString) -> bool {
    message.units().windows(2).any(|pair| {
        pair.first() == Some(&u16::from(b'%'))
            && pair
                .get(1)
                .is_some_and(|u| "scdjifoO%".encode_utf16().any(|t| t == *u))
    })
}

/// The object the formats receive: `logger.info(message)` or `logger.info(message, meta)`.
pub(super) fn info(level: Level, message: JsString, meta: Option<&Object>) -> Object {
    let mut info = Object::new();
    let Some(meta) = meta else {
        info.insert("message", message);
        info.insert("level", level.name());
        info.insert("service", SERVICE);
        return info;
    };
    info.insert("service", SERVICE);
    if has_format_token(&message) {
        info.insert("level", level.name());
        info.insert("message", message);
        return info;
    }
    for (key, value) in meta.iter() {
        // `Object.assign` sets the prototype with this key and adds no property.
        if *key != "__proto__" {
            info.insert(key.clone(), value.clone());
        }
    }
    info.insert("level", level.name());
    let mut message = message;
    if let Some(more) = meta.get("message").filter(|v| truthy(v)) {
        message.push_str(" ");
        message.push(&to_js_string(more, 0));
    }
    info.insert("message", message);
    info
}

/// The `redactSecretsFormat`: the message and every other value, string by string.
pub(super) fn redact(info: &mut Object) -> Result<(), JsError> {
    let keys: Vec<JsString> = info.keys().cloned().collect();
    for key in keys {
        if key == "level" || key == "timestamp" {
            continue;
        }
        let Some(value) = info.get_mut(key.clone()) else {
            continue;
        };
        let redacted = if key == "message" {
            match value {
                Value::String(s) => Value::String(redact_text(s)?),
                _ => continue,
            }
        } else {
            sanitize_value(value, 0)?
        };
        *value = redacted;
    }
    Ok(())
}

/// `sanitizeMetaValue`: string leaves redacted, keys and shape kept. What the original does for
/// an `Error`, a `Date`, a `Map` or a `Set` the caller has done already ([`super::error_value`]
/// and [`super::date_value`]), and an owned value has no cycle.
fn sanitize_value(value: &Value, depth: usize) -> Result<Value, JsError> {
    Ok(match value {
        Value::String(s) => Value::String(redact_text(s)?),
        Value::Array(_) | Value::Object(_) if depth >= MAX_META_DEPTH => "[Depth]".into(),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| sanitize_value(v, depth + 1))
                .collect::<Result<_, _>>()?,
        ),
        Value::Object(object) => {
            let mut out = Object::new();
            for (k, v) in object.iter() {
                let v = sanitize_value(v, depth + 1)?;
                if *k != "__proto__" {
                    out.insert(k.clone(), v);
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    })
}

fn preview(serialized: &str) -> Result<Object, JsError> {
    let head = JsString::from(serialized).slice(0, Some(256));
    let mut meta = Object::new();
    meta.insert("_truncated", true);
    meta.insert("preview", sanitize_secrets_quiet(head)?);
    Ok(meta)
}

/// The meta of the ring entry; whatever fails leaves only the note that it was cut.
fn ring_meta(rest: Object) -> Object {
    let stored = || -> Result<Object, JsError> {
        let serialized = json::stringify(&Value::Object(rest))?;
        if len16(&serialized) > MAX_META_BYTES {
            return preview(&serialized);
        }
        // `JSON.parse` of what was just written, then the leaves once more.
        match sanitize_value(&json::parse(&serialized)?, 0)? {
            Value::Object(meta) => Ok(meta),
            _ => Ok(Object::new()),
        }
    };
    stored().unwrap_or_else(|_| {
        let mut meta = Object::new();
        meta.insert("_truncated", true);
        meta
    })
}

/// The `RingBufferTransport`.
pub(super) fn ring_entry(
    mut info: Object,
    level: Level,
    timestamp: String,
    logged_at: f64,
) -> Result<LogEntry, JsError> {
    let message = info.remove("message");
    for key in ["timestamp", "level", "service"] {
        info.remove(key);
    }
    let message = message
        .as_ref()
        .map_or_else(JsString::new, |m| to_js_string(m, 0));
    let meta = (!info.is_empty()).then(|| ring_meta(info));
    Ok(LogEntry {
        timestamp,
        timestamp_ms: logged_at,
        level,
        message: sanitize_secrets_quiet(message.slice(0, Some(MAX_MESSAGE_LENGTH)))?,
        meta,
    })
}
