//! What the providers share: the logger, and the parts of an unchecked JSON answer.

use sb_contracts::AppError;
use sb_contracts::rag::traits::EmbeddingReply;
use sb_contracts::rag::types::{EmbeddingBatch, EmbeddingUsage};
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

/// A vector of an answer; nothing where the answer has none. What is no list has no elements: the
/// batch type holds numbers only.
pub(super) fn numbers(value: Option<&Value>) -> Option<Vec<f64>> {
    match value? {
        Value::Undefined => None,
        Value::Array(items) => Some(items.iter().map(number_of).collect()),
        _ => Some(Vec::new()),
    }
}

pub(super) fn reply(embeddings: Vec<Option<Vec<f64>>>, total_tokens: f64) -> EmbeddingReply {
    EmbeddingReply {
        embeddings: Ok(embeddings),
        usage: EmbeddingUsage {
            total_tokens,
            prompt_tokens: None,
        },
    }
}

/// The reply as a batch, where what is missing is empty.
pub(super) fn batch_of(reply: EmbeddingReply) -> EmbeddingBatch {
    let embeddings = reply.embeddings.unwrap_or_default();
    EmbeddingBatch {
        embeddings: embeddings
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect(),
        usage: reply.usage,
        model: None,
        dimensions: None,
    }
}

/// `value.<key>` of a value that has no members.
pub(super) fn cannot_read(of: &str, key: &str) -> AppError {
    AppError {
        name: "TypeError".to_owned(),
        ..AppError::new(format!("Cannot read properties of {of} (reading '{key}')"))
    }
}

/// `await response.json()`.
pub(super) async fn response_json(response: &Response) -> Result<Value, AppError> {
    let text = response.text().await.map_err(AppError::from)?;
    json::parse(&text).map_err(|error| AppError::from(StoreError::from(error)))
}
