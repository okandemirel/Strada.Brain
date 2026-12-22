//! What the original makes of the values JSON cannot hold, for the callers that have them.

use sb_js::JsString;
use sb_js::date;
use sb_js::json::{Object, Value};

/// An `Error` as the redaction leaves it: name, message, the stack when there is one, then
/// `code` and `cause` when they are there.
pub fn error_value(
    name: impl Into<JsString>,
    message: impl Into<JsString>,
    stack: Option<JsString>,
    code: Option<Value>,
    cause: Option<Value>,
) -> Value {
    let mut out = Object::new();
    out.insert("name", name.into());
    out.insert("message", message.into());
    if let Some(stack) = stack.filter(|s| !s.is_empty()) {
        out.insert("stack", stack);
    }
    if let Some(code) = code {
        out.insert("code", code);
    }
    if let Some(cause) = cause {
        out.insert("cause", cause);
    }
    Value::Object(out)
}

/// A `Date` as `toJSON` gives it: the ISO text, `null` for an invalid one.
pub fn date_value(ms: f64) -> Value {
    date::to_iso_string(ms).map_or(Value::Null, Value::from)
}
