//! What an instinct's `action` says: a JSON payload, or plain text.

use sb_js::JsString;
use sb_js::json::{self, Value};

use crate::text::{lower, trimmed};

fn trimmed_string(value: Option<&Value>) -> Option<JsString> {
    let text = trimmed(value?.as_str()?);
    (!text.is_empty()).then_some(text)
}

/// The strings of `steps` or `toolSequence` that hold something.
fn non_blank(items: &[Value]) -> impl Iterator<Item = &JsString> {
    items
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !trimmed(s).is_empty())
}

fn join(parts: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}

/// The action's own words. A step that is `null` makes reading it throw, which gives the raw
/// text.
pub(super) fn extract_action_text(raw: &JsString) -> JsString {
    parsed_text(raw).unwrap_or_else(|| trimmed(raw))
}

fn parsed_text(raw: &JsString) -> Option<JsString> {
    let parsed = json::parse_js(raw).ok()?;
    let parsed = parsed.as_object()?;
    for key in ["description", "action", "summary", "instructions"] {
        if let Some(direct) = trimmed_string(parsed.get(key)) {
            return Some(direct);
        }
    }
    if let Some(Value::Array(steps)) = parsed.get("steps") {
        let mut parts = Vec::new();
        for step in steps {
            let part = match step {
                Value::String(s) => Some(s.clone()),
                Value::Null => return None,
                other => trimmed_string(other.as_object().and_then(|o| o.get("description"))),
            };
            parts.extend(part.filter(|p| !p.is_empty()));
        }
        let text = join(&parts, "; ");
        if !text.is_empty() {
            return Some(text);
        }
    }
    if let Some(Value::Array(sequence)) = parsed.get("toolSequence") {
        let parts: Vec<JsString> = non_blank(sequence).cloned().collect();
        let text = join(&parts, " -> ");
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

/// The tools the action names, lower-cased.
pub(super) fn extract_action_tool_names(raw: &JsString) -> Vec<JsString> {
    let Ok(parsed) = json::parse_js(raw) else {
        return Vec::new();
    };
    let Some(parsed) = parsed.as_object() else {
        return Vec::new();
    };
    if let Some(Value::Array(sequence)) = parsed.get("toolSequence") {
        return non_blank(sequence).map(|s| lower(&trimmed(s))).collect();
    }
    let Some(Value::Array(steps)) = parsed.get("steps") else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for step in steps {
        match step {
            Value::Null => return Vec::new(),
            other => {
                let member = |key| trimmed_string(other.as_object().and_then(|o| o.get(key)));
                if let Some(name) = member("tool").or_else(|| member("name")) {
                    names.push(lower(&name));
                }
            }
        }
    }
    names
}
