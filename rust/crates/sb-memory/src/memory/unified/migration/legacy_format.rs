//! The legacy files, and what JavaScript does with the values in them.

use sb_contracts::AppError;
use sb_js::date;
use sb_js::json::{self, Value};
use sb_js::{DepthGuard, template_string};

use super::super::memory_store::js_thrown;
use crate::memory::node_files;

/// Written to the source directory after a clean run, to prevent duplicate runs.
pub const MIGRATION_MARKER: &str = "migration-complete.json";

/// The ids already stored by a run that had failures: the retry does not import them twice.
pub const MIGRATION_PROGRESS: &str = "migration-progress.json";

/// `JSON.parse(readFileSync(path, "utf-8"))`.
pub(super) fn read_json(path: &str) -> Result<Value, AppError> {
    let text = node_files::read_text(path).map_err(node_files::fs_error)?;
    json::parse(&text).map_err(js_thrown)
}

pub(super) fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

fn nothing(value: &Value) -> Option<&'static str> {
    match value {
        Value::Null => Some("null"),
        Value::Undefined => Some("undefined"),
        _ => None,
    }
}

/// `value.name`. The member of a text or a list that the original could ask for is its
/// `length`.
pub(super) fn member(value: &Value, name: &str) -> Result<Value, AppError> {
    if let Some(what) = nothing(value) {
        return Err(type_error(format!(
            "Cannot read properties of {what} (reading '{name}')"
        )));
    }
    Ok(match value {
        Value::Object(object) => object.get(name).cloned().unwrap_or(Value::Undefined),
        Value::Array(items) if name == "length" => Value::Number(items.len() as f64),
        Value::String(text) if name == "length" => Value::Number(text.len() as f64),
        _ => Value::Undefined,
    })
}

/// `` `${value}` ``.
pub(super) fn template(value: &Value) -> Result<String, AppError> {
    template_string(value, &mut DepthGuard::new(1000)).map_err(js_thrown)
}

/// `Date.parse(value)`.
pub(super) fn date_parse(value: &Value) -> Result<f64, AppError> {
    Ok(date::parse(&template(value)?))
}

/// `new Date(value).getTime()`.
pub(super) fn date_time(value: &Value) -> Result<f64, AppError> {
    Ok(match value {
        Value::Number(n) => date::time_clip(*n),
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Undefined => f64::NAN,
        Value::String(_) | Value::Array(_) | Value::Object(_) => date_parse(value)?,
    })
}
