//! What the providers share: the logger, and the parts of an unchecked JSON answer.

use sb_contracts::AppError;
use sb_js::json::{self, Value};
use sb_log::{Logger, get_logger};
use sb_net::net::Response;

use crate::rag::error::StoreError;

pub(super) fn logger() -> Result<&'static Logger, AppError> {
    get_logger().map_err(|error| AppError::new(error.to_string()))
}

pub(super) fn logged(result: Result<(), sb_js::JsError>) -> Result<(), AppError> {
    result.map_err(|error| AppError::from(StoreError::from(error)))
}

/// `+value`.
pub(super) fn number_of(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::String(s) => sb_js::number::to_number(&s.to_string_lossy()),
        _ => f64::NAN,
    }
}

/// A vector of an answer. What is no list has no elements: the batch type holds numbers only.
pub(super) fn numbers(value: Option<&Value>) -> Vec<f64> {
    match value {
        Some(Value::Array(items)) => items.iter().map(number_of).collect(),
        _ => Vec::new(),
    }
}

/// `await response.json()`.
pub(super) async fn response_json(response: &Response) -> Result<Value, AppError> {
    let text = response.text().await.map_err(AppError::from)?;
    json::parse(&text).map_err(|error| AppError::from(StoreError::from(error)))
}
