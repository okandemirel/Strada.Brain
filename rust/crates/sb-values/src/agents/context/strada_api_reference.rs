//! `agents/context/strada-api-reference.ts`: the static Strada.Core API reference.
//!
//! `strada_api.json` is `JSON.stringify(STRADA_API, null, 2)` of the original, so groups and
//! names keep their order.

use sb_js::JsError;
use sb_js::json::{self, Value};

const STRADA_API_JSON: &str = include_str!("strada_api.json");

/// `STRADA_API`.
///
/// # Errors
///
/// None for the text above, which the tests parse.
pub fn strada_api() -> Result<Value, JsError> {
    json::parse(STRADA_API_JSON)
}
