//! What JavaScript does with a value read from JSON.

use sb_contracts::AppError;
use sb_js::date;
use sb_js::json::Value;
use sb_js::{DepthGuard, template_string};

use super::unified::memory_store::js_thrown;

pub(crate) fn type_error(message: impl Into<String>) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(message)
    }
}

/// `value.name`. The member of a text or a list that the original could ask for is its
/// `length`.
pub(crate) fn member(value: &Value, name: &str) -> Result<Value, AppError> {
    let nothing = match value {
        Value::Null => Some("null"),
        Value::Undefined => Some("undefined"),
        _ => None,
    };
    if let Some(what) = nothing {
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
pub(crate) fn template(value: &Value) -> Result<String, AppError> {
    template_string(value, &mut DepthGuard::new(1000)).map_err(js_thrown)
}

/// `Date.parse(value)`.
pub(crate) fn date_parse(value: &Value) -> Result<f64, AppError> {
    Ok(date::parse(&template(value)?))
}

/// `new Date(value).getTime()`.
pub(crate) fn date_time(value: &Value) -> Result<f64, AppError> {
    Ok(match value {
        Value::Number(n) => date::time_clip(*n),
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Undefined => f64::NAN,
        Value::String(_) | Value::Array(_) | Value::Object(_) => date_parse(value)?,
    })
}
