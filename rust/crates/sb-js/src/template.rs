//! A parsed JSON value in a template literal, `` `${value}` ``.

use crate::json::Value;
use crate::number::number_to_string;
use crate::{DepthGuard, ErrorKind, JsError, JsString, js_join};

/// It throws as Node does for an object with a `toString` of its own, which parsed JSON cannot
/// make callable, and for arrays nested deeper than `depth` allows.
pub fn template_string(value: &Value, depth: &mut DepthGuard) -> Result<String, JsError> {
    template_js(value, depth).map(|text| text.to_string_lossy())
}

/// [`template_string`] with its lone surrogates.
pub fn template_js(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    Ok(match value {
        Value::Undefined => "undefined".into(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string().into(),
        Value::Number(n) => number_to_string(*n).into(),
        Value::String(s) => s.clone(),
        Value::Array(items) => depth.enter(|depth| {
            items
                .iter()
                .map(|item| match item {
                    Value::Undefined | Value::Null => Ok(JsString::default()),
                    other => template_js(other, depth),
                })
                .collect::<Result<Vec<_>, _>>()
                .map(|parts| js_join(&parts, ","))
        })??,
        Value::Object(o) if o.contains_key("toString") => {
            return Err(JsError {
                kind: ErrorKind::TypeError,
                message: "Cannot convert object to primitive value".to_owned(),
            });
        }
        Value::Object(_) => "[object Object]".into(),
    })
}
