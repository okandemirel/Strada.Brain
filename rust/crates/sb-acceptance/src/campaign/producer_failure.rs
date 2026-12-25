//! `campaign/producer-failure.ts`: a producer failure that still carries its evidence.

use sb_js::JsString;
use sb_js::json::Value;

/// The failure itself; `name` is "ProducerFailure".
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct ProducerFailure {
    pub message: String,
    /// The producer's receipt, verbatim, when it sent one with its failure.
    pub receipt: Option<JsString>,
}

impl ProducerFailure {
    pub const NAME: &'static str = "ProducerFailure";

    pub fn new(message: impl Into<String>, receipt: Option<JsString>) -> Self {
        Self {
            message: message.into(),
            receipt,
        }
    }

    /// The `receipt` property, where the failure has one.
    pub fn receipt_property(&self) -> Option<Value> {
        self.receipt.clone().map(Value::String)
    }
}

/// The receipt a failure carried, or nothing. `receipt` is the `receipt` property of whatever
/// was thrown, where that is an object that has one.
pub fn receipt_of_failure(receipt: Option<&Value>) -> Option<JsString> {
    let raw = receipt?.as_str()?;
    (!sb_js::trim_units(raw.units()).is_empty()).then(|| raw.clone())
}
