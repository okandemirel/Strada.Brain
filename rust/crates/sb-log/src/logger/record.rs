//! What one call becomes on its way to the sinks: winston's merge of the meta, the redaction
//! format, and the ring buffer's own pass.

use sb_js::date::{self, Zone};
use sb_js::json::{self, Object, Value};
use sb_js::{JsError, JsString, len16};

use super::meta::{to_js_string, truthy};
use super::{Level, LogEntry, Meta, MetaValue};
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

/// winston's `%s`, `%d` and the like, which make it drop the meta.
fn has_format_token(message: &JsString) -> bool {
    message.units().windows(2).any(|pair| {
        pair.first() == Some(&u16::from(b'%'))
            && pair
                .get(1)
                .is_some_and(|u| "scdjifoO%".encode_utf16().any(|t| t == *u))
    })
}

/// The message with `meta.message` after it, when winston joins the two. It does so before it
/// looks at any level, and the joining can throw.
pub(super) fn joined(
    message: &JsString,
    meta: &Meta,
    zone: &Zone,
) -> Result<Option<JsString>, JsError> {
    let Some(more) = meta.get("message").filter(|v| truthy(v)) else {
        return Ok(None);
    };
    if has_format_token(message) {
        return Ok(None);
    }
    let mut out = message.clone();
    out.push_str(" ");
    out.push(&to_js_string(more, zone)?);
    Ok(Some(out))
}

/// The object the sinks receive, redacted: `logger.info(message)` or
/// `logger.info(message, meta)`, without its timestamp.
pub(super) fn info(
    level: Level,
    message: JsString,
    meta: Option<&Meta>,
    zone: &Zone,
) -> Result<Object, JsError> {
    let mut info = Object::new();
    let Some(meta) = meta else {
        info.insert("message", redact_text(&message)?);
        info.insert("level", level.name());
        info.insert("service", SERVICE);
        return Ok(info);
    };
    info.insert("service", SERVICE);
    if has_format_token(&message) {
        info.insert("level", level.name());
        info.insert("message", redact_text(&message)?);
        return Ok(info);
    }
    let message = joined(&message, meta, zone)?.unwrap_or(message);
    for (key, value) in meta.iter() {
        // `Object.assign` sets the prototype with this key and adds no property.
        if *key == "__proto__" {
            continue;
        }
        // These are the logger's own and are written over; here they only take their place.
        let value = if *key == "level" || *key == "message" || *key == "timestamp" {
            Value::Null
        } else {
            sanitize_meta(value, 0)?
        };
        info.insert(key.clone(), value);
    }
    info.insert("level", level.name());
    info.insert("message", redact_text(&message)?);
    Ok(info)
}

/// `sanitizeMetaValue` of what a caller gave: an `Error`, `Date`, `Map` or `Set` is converted
/// here, after the depth is looked at. An owned value has no cycle.
fn sanitize_meta(value: &MetaValue, depth: usize) -> Result<Value, JsError> {
    Ok(match value {
        MetaValue::Data(value) => sanitize_value(value, depth)?,
        _ if depth >= MAX_META_DEPTH => "[Depth]".into(),
        // `toJSON`, then the walk of its result, which is a string or `null`.
        MetaValue::Date(ms) => match date::to_iso_string(*ms) {
            Some(text) => Value::String(redact_text(&text.into())?),
            None => Value::Null,
        },
        MetaValue::Error(e) => {
            let mut out = Object::new();
            // The name is not redacted here, unlike in the ring entry's second pass.
            out.insert("name", e.name.clone());
            out.insert("message", redact_text(&e.message)?);
            if let Some(stack) = e.stack.as_ref().filter(|s| !s.is_empty()) {
                out.insert("stack", redact_text(stack)?);
            }
            for (key, value) in [("code", &e.code), ("cause", &e.cause)] {
                match value {
                    None | Some(MetaValue::Data(Value::Undefined)) => {}
                    Some(value) => {
                        out.insert(key, sanitize_meta(value, depth + 1)?);
                    }
                }
            }
            Value::Object(out)
        }
        // A `Map` or a `Set` is made into an object or an array, which is walked a level down.
        MetaValue::Map(entries) => sanitize_object(entries.iter().map(|(k, v)| (k, v)), depth + 1)?,
        MetaValue::Set(items) => sanitize_array(items, depth + 1)?,
        MetaValue::Array(items) => sanitize_array(items, depth)?,
        MetaValue::Object(meta) => sanitize_object(meta.iter(), depth)?,
    })
}

fn sanitize_array(items: &[MetaValue], depth: usize) -> Result<Value, JsError> {
    if depth >= MAX_META_DEPTH {
        return Ok("[Depth]".into());
    }
    items
        .iter()
        .map(|v| sanitize_meta(v, depth + 1))
        .collect::<Result<_, _>>()
        .map(Value::Array)
}

fn sanitize_object<'a>(
    entries: impl Iterator<Item = (&'a JsString, &'a MetaValue)>,
    depth: usize,
) -> Result<Value, JsError> {
    if depth >= MAX_META_DEPTH {
        return Ok("[Depth]".into());
    }
    let mut out = Object::new();
    for (key, value) in entries {
        let value = sanitize_meta(value, depth + 1)?;
        if *key != "__proto__" {
            out.insert(key.clone(), value);
        }
    }
    Ok(Value::Object(out))
}

/// The same walk over plain data.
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
        match &mut sanitize_value(&json::parse(&serialized)?, 0)? {
            Value::Object(meta) => Ok(std::mem::take(meta)),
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
        .and_then(Value::as_str)
        .cloned()
        .unwrap_or_default();
    let meta = (!info.is_empty()).then(|| ring_meta(info));
    Ok(LogEntry {
        timestamp,
        timestamp_ms: logged_at,
        level,
        message: sanitize_secrets_quiet(message.slice(0, Some(MAX_MESSAGE_LENGTH)))?,
        meta,
    })
}
