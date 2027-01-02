//! A parsed JSON value in a template literal, `` `${value}` ``.

use crate::json::Value;
use crate::number::number_to_string;
use crate::{DepthGuard, ErrorKind, JsError, JsString, js_join};

/// It throws as Node does for an object with a `toString` of its own, which parsed JSON cannot
/// make callable, and for arrays nested deeper than `depth` allows.
pub fn template_string(value: &Value, depth: &mut DepthGuard) -> Result<String, JsError> {
    Ok(match value {
        Value::Undefined => "undefined".to_owned(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number_to_string(*n),
        Value::String(s) => s.to_string_lossy(),
        Value::Array(items) => depth.enter(|depth| {
            items
                .iter()
                .map(|item| match item {
                    Value::Undefined | Value::Null => Ok(String::new()),
                    other => template_string(other, depth),
                })
                .collect::<Result<Vec<_>, _>>()
                .map(|parts| parts.join(","))
        })??,
        Value::Object(o) if o.contains_key("toString") => {
            return Err(JsError {
                kind: ErrorKind::TypeError,
                message: "Cannot convert object to primitive value".to_owned(),
            });
        }
        Value::Object(_) => "[object Object]".to_owned(),
    })
}

/// [`template_string`] keeping the units: a string, alone or in an array, is as it was.
pub fn template_units(value: &Value, depth: &mut DepthGuard) -> Result<JsString, JsError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Array(items) => depth.enter(|depth| {
            let parts = items.iter().map(|item| match item {
                Value::Undefined | Value::Null => Ok(JsString::new()),
                other => template_units(other, depth),
            });
            Ok(js_join(&parts.collect::<Result<Vec<_>, _>>()?, ","))
        })?,
        other => template_string(other, depth).map(JsString::from),
    }
}
