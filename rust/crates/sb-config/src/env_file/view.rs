//! What of the saved configuration is shown to a person.

use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, ErrorKind, JsError, number, template_string};

use super::JOIN_DEPTH;

const SECRET_SUFFIXES: [&str; 5] = ["API_KEY", "_TOKEN", "_SECRET", "PASSWORD", "AUTH_TOKEN"];

/// `value.length > 0`, with the coercions of that comparison. Only a text is declared, and only
/// `.env` texts are passed today; anything else is met as the original meets it.
fn has_length(value: &Value) -> Result<bool, JsError> {
    let unreadable = |what: &str| JsError {
        kind: ErrorKind::TypeError,
        message: format!("Cannot read properties of {what} (reading 'length')"),
    };
    Ok(match value {
        Value::Undefined => return Err(unreadable("undefined")),
        Value::Null => return Err(unreadable("null")),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(object) => match object.get("length") {
            None | Some(Value::Undefined) => false,
            Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => *n > 0.0,
            Some(other) => {
                let text = template_string(other, &mut DepthGuard::new(JOIN_DEPTH))?;
                number::to_number(&text) > 0.0
            }
        },
        Value::Bool(_) | Value::Number(_) => false,
    })
}

/// The effective configuration, safe to hand back over HTTP: with `shown_keys` it is an
/// allowlist, and every other key is reported as present only.
pub fn redact_effective_config(
    effective: &Object,
    shown_keys: Option<&[&str]>,
) -> Result<Object, JsError> {
    let mut out = Object::new();
    for (key, value) in effective.iter() {
        let name = key.to_string_lossy();
        let shown = shown_keys.is_none_or(|keys| keys.contains(&name.as_str()));
        let secret = SECRET_SUFFIXES.iter().any(|s| name.ends_with(s));
        let redacted = if !shown {
            Value::from(if has_length(value)? { "<set>" } else { "" })
        } else if secret && has_length(value)? {
            Value::from("<set>")
        } else {
            value.clone()
        };
        // Assigning to `out.__proto__` adds no key.
        if name != "__proto__" {
            out.insert(key.clone(), redacted);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveBudget {
    /// `None` when no limit is configured.
    pub daily_usd: Option<f64>,
    pub unlimited: bool,
    /// `$0.00` for an explicit zero, `unlimited` only for no limit.
    pub display: String,
}

pub fn describe_effective_budget(effective: &Object) -> Result<EffectiveBudget, JsError> {
    let unlimited = EffectiveBudget {
        daily_usd: None,
        unlimited: true,
        display: "unlimited".to_owned(),
    };
    let raw = match effective.get("STRADA_BUDGET_DAILY_USD") {
        None | Some(Value::Undefined | Value::Null) => return Ok(unlimited),
        Some(Value::String(raw)) => raw.to_string_lossy(),
        Some(_) => {
            return Err(JsError {
                kind: ErrorKind::TypeError,
                message: "effective.STRADA_BUDGET_DAILY_USD?.trim is not a function".to_owned(),
            });
        }
    };
    let raw = sb_js::trim(&raw);
    if raw.is_empty() {
        return Ok(unlimited);
    }
    let value = number::to_number(raw);
    if !value.is_finite() || value < 0.0 {
        return Ok(unlimited);
    }
    // Two digits are always in `toFixed`'s range.
    let Ok(fixed) = number::to_fixed(value, 2) else {
        return Ok(unlimited);
    };
    Ok(EffectiveBudget {
        daily_usd: Some(value),
        unlimited: false,
        display: format!("${fixed}"),
    })
}
