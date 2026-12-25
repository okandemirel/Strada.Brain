//! Small string calls of the original.

use sb_js::json::Value;
use sb_js::jsre::{self, RegExp};
use sb_js::{JsError, JsString};

/// `text.replace(/pattern/, "")`: the first match only.
pub(crate) fn remove_first(pattern: &str, text: &JsString) -> Result<JsString, JsError> {
    let units = text.units();
    Ok(match RegExp::from_str(pattern, "")?.try_exec(units)? {
        Some(m) => {
            let mut kept = units.get(..m.index).unwrap_or_default().to_vec();
            kept.extend_from_slice(units.get(m.end..).unwrap_or_default());
            JsString::from_units(kept)
        }
        None => text.clone(),
    })
}

/// `text.replace(/pattern/g, "")`.
pub(crate) fn remove_all(pattern: &str, text: &JsString) -> Result<JsString, JsError> {
    let mut re = RegExp::from_str(pattern, "g")?;
    Ok(JsString::from_units(jsre::try_replace(
        text.units(),
        &mut re,
        &[],
    )?))
}

/// JavaScript's truthiness of a value read from outside.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Undefined => false,
        Value::Bool(b) => *b,
        Value::Number(n) => *n != 0.0 && !n.is_nan(),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}
