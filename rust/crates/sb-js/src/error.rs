//! The errors V8 throws. The regex engine already has the type; the rest of the crate shares it.

pub use crate::jsre::{ErrorKind, JsError};

pub(crate) fn range_error(message: &str) -> JsError {
    JsError {
        kind: ErrorKind::RangeError,
        message: message.to_owned(),
    }
}

pub(crate) fn syntax_error(message: String) -> JsError {
    JsError {
        kind: ErrorKind::SyntaxError,
        message,
    }
}
