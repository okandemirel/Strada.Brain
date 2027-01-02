//! A value of a stored rule as the original computes with it: whatever the row or its JSON holds.

use sb_contracts::learning::types::InstinctStats;
use sb_js::json::Value;
use sb_js::number::to_number;
use sb_js::{DepthGuard, ErrorKind, JsError, template_string};

/// How deep the text of a nested array goes before the stack of the original would be gone.
const MAX_TEXT_DEPTH: usize = 3000;

/// `` `${value}` ``.
pub(super) fn string_of(value: &Value) -> Result<String, JsError> {
    template_string(value, &mut DepthGuard::new(MAX_TEXT_DEPTH))
}

/// `Number(value)`.
pub(super) fn number_of(value: &Value) -> Result<f64, JsError> {
    Ok(match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        other => to_number(&string_of(other)?),
    })
}

/// `instinct.stats?.key ?? 0`.
pub(super) fn counter(stats: &InstinctStats, key: &str) -> Value {
    match stats.read_from.get(key) {
        None | Some(Value::Undefined | Value::Null) => 0.0.into(),
        Some(value) => value.clone(),
    }
}

/// `left + right`.
pub(super) fn plus(left: &Value, right: &Value) -> Result<Value, JsError> {
    let texts = |v: &Value| matches!(v, Value::String(_) | Value::Array(_) | Value::Object(_));
    if texts(left) || texts(right) {
        return Ok(format!("{}{}", string_of(left)?, string_of(right)?).into());
    }
    Ok((number_of(left)? + number_of(right)?).into())
}

/// `Math.max(a, b)`.
pub(super) fn greater(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `new Date(value).getTime()`.
pub(super) fn time_of(value: &Value) -> Result<f64, JsError> {
    match value {
        Value::String(text) => Ok(sb_js::date::parse(&text.to_string_lossy())),
        other => number_of(other),
    }
}

/// `value.length > 0 ? value.join(", ") : none`, of the member `name`.
pub(super) fn joined(value: &Value, name: &str, none: &str) -> Result<String, JsError> {
    let filled = match value {
        Value::Array(items) if !items.is_empty() => {
            let part = |item: &Value| match item {
                Value::Undefined | Value::Null => Ok(String::new()),
                other => string_of(other),
            };
            return Ok(items
                .iter()
                .map(part)
                .collect::<Result<Vec<_>, _>>()?
                .join(", "));
        }
        Value::String(text) => !text.is_empty(),
        Value::Object(o) => match o.get("length") {
            Some(length) => number_of(length)? > 0.0,
            None => false,
        },
        _ => false,
    };
    if filled {
        return Err(JsError {
            kind: ErrorKind::TypeError,
            message: format!("{name}.join is not a function"),
        });
    }
    Ok(none.to_owned())
}

/// `left - right`.
pub(super) fn minus(left: &Value, right: &Value) -> Result<f64, JsError> {
    Ok(number_of(left)? - number_of(right)?)
}

/// `left >= right`: two texts by their UTF-16 units, anything else as numbers.
pub(super) fn at_least(left: &Value, right: &Value) -> Result<bool, JsError> {
    Ok(match (left, right) {
        (Value::String(l), Value::String(r)) => l.units() >= r.units(),
        _ => number_of(left)? >= number_of(right)?,
    })
}

/// Whether `value ? .. : ..` takes the first branch.
pub(super) fn truthy(value: &Value) -> bool {
    match value {
        Value::Undefined | Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}
