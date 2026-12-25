//! What the tools of this crate share: JavaScript's coercions of an input member, and the
//! shape of a result.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::{Object, Value, parse};
use sb_js::{DepthGuard, ErrorKind, JsError, JsString};
use sb_rt::start;
use sb_security::security::path_guard::{PathValidationResult, ValidatePathOptions, validate_path};

/// How deep an array may nest before JavaScript's stack gives out in `String()`.
const MAX_DEPTH: usize = 3126;

pub fn type_error(message: impl Into<String>) -> AppError {
    let mut error = AppError::new(message);
    error.name = "TypeError".to_owned();
    error
}

pub fn js_error(error: JsError) -> AppError {
    let mut thrown = AppError::new(error.message);
    thrown.name = match error.kind {
        ErrorKind::TypeError => "TypeError",
        ErrorKind::RangeError => "RangeError",
        ErrorKind::SyntaxError => "SyntaxError",
    }
    .to_owned();
    thrown
}

/// `input[name]` where it is neither `undefined` nor `null`, as `??` reads it.
pub fn member<'a>(input: &'a Object, name: &str) -> Option<&'a Value> {
    match input.get(name) {
        None | Some(Value::Undefined | Value::Null) => None,
        found => found,
    }
}

/// `input[name] !== undefined`.
pub fn defined(input: &Object, name: &str) -> bool {
    !matches!(input.get(name), None | Some(Value::Undefined))
}

/// `Boolean(value)`.
pub fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Undefined | Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `String(value)`, with the lone surrogates of a string kept.
pub fn to_js_string(value: &Value) -> Result<JsString, AppError> {
    fn text(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
        match value {
            Value::String(s) => Ok(s.clone()),
            Value::Array(items) => depth.enter(|depth| {
                let mut out = JsString::from("");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(",");
                    }
                    if !matches!(item, Value::Undefined | Value::Null) {
                        out.push(&text(item, depth)?);
                    }
                }
                Ok::<_, JsError>(out)
            })?,
            other => sb_js::template_string(other, depth).map(|s| JsString::from(s.as_str())),
        }
    }
    text(value, &mut DepthGuard::new(MAX_DEPTH)).map_err(js_error)
}

/// `String(input[name] ?? fallback)`.
pub fn string_member(input: &Object, name: &str, fallback: &str) -> Result<JsString, AppError> {
    match member(input, name) {
        Some(value) => to_js_string(value),
        None => Ok(JsString::from(fallback)),
    }
}

/// `text.trim()`.
pub fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(sb_js::trim_units(text.units()).to_vec())
}

pub fn ok(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        content: content.into(),
        is_error: None,
        metadata: None,
    }
}

pub fn fail(content: impl Into<JsString>) -> ToolExecutionResult {
    ToolExecutionResult {
        content: content.into(),
        is_error: Some(true),
        metadata: None,
    }
}

/// Text made of pieces, some of which hold lone surrogates.
pub fn join(parts: &[&JsString]) -> JsString {
    let mut out = JsString::from("");
    for part in parts {
        out.push(part);
    }
    out
}

/// `list.join(separator)`.
pub fn join_with(list: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::from("");
    for (i, item) in list.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(item);
    }
    out
}

/// A schema literal of the original, as its JSON text.
pub fn schema(text: &str) -> Object {
    match parse(text) {
        Ok(Value::Object(ref object)) => object.clone(),
        // The texts are literals of this crate; a test parses every one.
        _ => Object::new(),
    }
}

/// `process.cwd()`, for `path.resolve`.
pub fn cwd() -> String {
    std::env::current_dir()
        .map(|dir| dir.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn resolve(parts: &[&str]) -> String {
    sb_js::path::resolve(parts, cwd)
}

pub fn relative(from: &str, to: &str) -> String {
    sb_js::path::relative(from, to, cwd)
}

/// `await validatePath(project, path, options)`.
pub async fn validate(
    project: &str,
    path: &str,
    options: ValidatePathOptions,
) -> Result<PathValidationResult, AppError> {
    let (project, path) = (project.to_owned(), path.to_owned());
    start(async move {
        validate_path(&project, &path, options)
            .await
            .map_err(js_error)
    })
    .await
}

/// A refusal of the path guard, in its words.
pub fn refusal(check: &PathValidationResult) -> String {
    check
        .error
        .clone()
        .unwrap_or_else(|| "undefined".to_owned())
}
