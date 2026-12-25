//! What the bundled tools share: reading an input member and shaping a result.

use sb_contracts::AppError;
use sb_contracts::agents::tools::tool_core_interface::ToolExecutionResult;
use sb_js::json::{Object, Value, parse};
use sb_js::{ErrorKind, JsError, JsString};

use crate::error::SkillError;

/// `typeof input[name] === "string" ? input[name] : ""`.
pub fn string_input(input: &Object, name: &str) -> JsString {
    match input.get(name) {
        Some(Value::String(s)) => s.clone(),
        _ => JsString::new(),
    }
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
pub fn concat(parts: &[&JsString]) -> JsString {
    let mut out = JsString::new();
    for part in parts {
        out.push(part);
    }
    out
}

/// `list.join(separator)`.
pub fn join_with(list: &[JsString], separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, item) in list.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(item);
    }
    out
}

/// A schema literal of the original, from its JSON text.
pub fn schema(text: &str) -> Object {
    match parse(text) {
        Ok(Value::Object(ref object)) => object.clone(),
        // The texts are literals of this crate; a test parses every one.
        _ => Object::new(),
    }
}

/// An error that a tool lets out of `execute`.
pub fn thrown(error: JsError) -> AppError {
    let mut out = AppError::new(error.message);
    out.name = match error.kind {
        ErrorKind::TypeError => "TypeError",
        ErrorKind::RangeError => "RangeError",
        ErrorKind::SyntaxError => "SyntaxError",
    }
    .to_owned();
    out
}

pub fn rejected(error: SkillError) -> AppError {
    let mut out = AppError::new(error.to_string());
    out.name = error.name().to_owned();
    out.code = error.code().map(str::to_owned);
    out
}

/// The declarations of one tool.
macro_rules! tool_declaration {
    ($name:literal, $description:expr, $schema:literal) => {
        fn name(&self) -> String {
            $name.to_owned()
        }

        fn description(&self) -> String {
            $description.to_owned()
        }

        fn input_schema(&self) -> sb_js::json::Object {
            super::common::schema($schema)
        }
    };
}
pub(super) use tool_declaration;
