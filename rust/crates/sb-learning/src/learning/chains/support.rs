//! What the chain modules share: the logger, `Math.min`/`Math.max` and thrown errors.

use sb_contracts::{AppError, ContractError};
use sb_js::json::Value;
use sb_js::{ErrorKind, JsError, JsString};
use sb_log::Meta;
use sb_log::logger::{Logger, get_logger};

/// `getLogger()`, which throws before there is a logger.
pub(super) fn logger() -> Result<&'static Logger, AppError> {
    get_logger().map_err(|e| AppError::new(e.to_string()))
}

pub(super) fn meta<const N: usize>(fields: [(&str, Value); N]) -> Meta {
    let mut meta = Meta::new();
    for (name, value) in fields {
        meta.insert(name, value);
    }
    meta
}

pub(super) fn text(s: impl Into<JsString>) -> Value {
    Value::String(s.into())
}

pub(super) fn texts<T: AsRef<str>>(items: &[T]) -> Value {
    Value::Array(items.iter().map(|i| text(i.as_ref())).collect())
}

/// `Math.max(a, b)`: NaN when either is.
pub(super) fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `Math.min(a, b)`.
pub(super) fn js_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

pub(super) fn js_error(error: JsError) -> AppError {
    let mut out = AppError::new(error.message);
    out.name = match error.kind {
        ErrorKind::SyntaxError => "SyntaxError",
        ErrorKind::TypeError => "TypeError",
        ErrorKind::RangeError => "RangeError",
    }
    .to_owned();
    out
}

pub(super) fn contract_error(error: ContractError) -> AppError {
    match error {
        ContractError::Js(e) => js_error(e),
        other => AppError::new(other.to_string()),
    }
}

/// The indices `slice(start, end)` takes of `len` items.
pub(super) fn slice_range(start: f64, end: f64, len: usize) -> std::ops::Range<usize> {
    let at = |v: f64| {
        // The cast makes NaN 0, as the original does.
        let v = v.trunc();
        if v < 0.0 {
            (len as f64 + v).max(0.0) as usize
        } else {
            (v as usize).min(len)
        }
    };
    let start = at(start);
    start..at(end).max(start)
}

/// `parts.join(separator)` of JavaScript strings.
pub(super) fn join<'a>(parts: impl IntoIterator<Item = &'a JsString>, separator: &str) -> JsString {
    let mut out = JsString::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        out.push(part);
    }
    out
}
