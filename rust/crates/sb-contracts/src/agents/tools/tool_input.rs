//! `agents/tools/tool-input.ts`.

// The source hands back the whole tool result.
#![allow(clippy::result_large_err)]

use sb_js::JsString;
use sb_js::json::{Object, Value, stringify};

use super::tool_core_interface::ToolExecutionResult;

/// `input[name]`, which reaches `Object.prototype` when the object has no such key.
enum Member<'a> {
    Own(&'a Value),
    /// A method of `Object.prototype`.
    Function,
    /// `__proto__`: the prototype itself.
    Prototype,
    Absent,
}

const PROTOTYPE_METHODS: [&str; 11] = [
    "constructor",
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "toLocaleString",
];

fn member<'a>(input: &'a Object, name: &str) -> Member<'a> {
    match input.get(name) {
        Some(Value::Undefined | Value::Null) => Member::Absent,
        Some(value) => Member::Own(value),
        None if name == "__proto__" => Member::Prototype,
        None if PROTOTYPE_METHODS.contains(&name) => Member::Function,
        None => Member::Absent,
    }
}

/// `^\s*-?\d+\s*$`, with JavaScript's whitespace.
fn is_integer_text(text: &str) -> bool {
    let body = sb_js::trim(text);
    let digits = body.strip_prefix('-').unwrap_or(body);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// An integer tool argument: a number, or a string of digits. Anything else is refused by name.
/// Range clamping stays with the caller.
pub fn integer_arg(input: &Object, name: &str) -> Result<Option<f64>, String> {
    let shown = |raw: &Value| stringify(raw).unwrap_or_default();
    let (value, shown) = match member(input, name) {
        Member::Absent => return Ok(None),
        // `JSON.stringify` of a function is `undefined`.
        Member::Function => (f64::NAN, "undefined".to_owned()),
        Member::Prototype => (f64::NAN, "{}".to_owned()),
        Member::Own(raw) => {
            let value = match raw {
                Value::Number(n) => *n,
                Value::String(s) => s
                    .to_utf8()
                    .filter(|text| is_integer_text(text))
                    .map_or(f64::NAN, |text| sb_js::number::to_number(&text)),
                _ => f64::NAN,
            };
            (value, shown(raw))
        }
    };
    if value.is_finite() && value.trunc() == value {
        Ok(Some(value))
    } else {
        Err(format!("Error: '{name}' must be an integer, got {shown}"))
    }
}

/// UTF-16 units of the input an error message shows.
const INPUT_PREVIEW_MAX: usize = 200;

/// The input as an error message shows it.
pub fn summarize_input(input: &Object) -> JsString {
    summarize_input_value(&Value::Object(input.clone()))
}

/// The same over a value that is no object.
pub fn summarize_input_value(input: &Value) -> JsString {
    let Ok(text) = stringify(input) else {
        return JsString::from("[unserializable input]");
    };
    let text = JsString::from(text.as_str());
    if text.len() <= INPUT_PREVIEW_MAX {
        return text;
    }
    let mut cut = text.slice(0, Some(INPUT_PREVIEW_MAX as i64));
    cut.push_str("…(truncated)");
    cut
}

/// A field, or the tool result that refuses the input.
pub type FieldResult<T> = Result<T, ToolExecutionResult>;

fn refused(said: &str, preview: &JsString) -> ToolExecutionResult {
    let mut content = JsString::from(said);
    content.push_str(" Received input: ");
    content.push(preview);
    ToolExecutionResult {
        content,
        is_error: Some(true),
        metadata: None,
    }
}

/// The field must be present and a string (may be empty).
pub fn require_string(input: &Object, field: &str, preview: &JsString) -> FieldResult<JsString> {
    let kind = match member(input, field) {
        Member::Absent => {
            return Err(refused(&format!("Error: '{field}' is required."), preview));
        }
        Member::Own(Value::String(s)) => return Ok(s.clone()),
        Member::Own(Value::Number(_)) => "number",
        Member::Own(Value::Bool(_)) => "boolean",
        Member::Function => "function",
        Member::Own(_) | Member::Prototype => "object",
    };
    Err(refused(
        &format!("Error: '{field}' must be a string, got {kind}."),
        preview,
    ))
}

/// Like [`require_string`] but also refuses the empty string.
pub fn require_non_empty_string(
    input: &Object,
    field: &str,
    preview: &JsString,
) -> FieldResult<JsString> {
    let value = require_string(input, field, preview)?;
    if value.is_empty() {
        return Err(refused(
            &format!("Error: '{field}' is required (must be a non-empty string)."),
            preview,
        ));
    }
    Ok(value)
}
