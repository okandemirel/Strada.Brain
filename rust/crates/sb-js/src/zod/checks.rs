//! The checks a schema holds a value to, once it has been read.

use std::sync::PoisonError;

use crate::JsString;
use crate::json::Value;
use crate::number::to_number;
use crate::uri::can_parse_url;

use super::issue::{Raw, Refinement, template};
use super::run::Payload;
use super::schema::{Check, Checked};

fn text(value: &str) -> Value {
    Value::from(value)
}

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `value.length` as a number, for a value whose `length` is not `undefined`.
pub(super) fn length_of(value: &Value) -> Option<f64> {
    match value {
        Value::String(s) => Some(s.units().len() as f64),
        Value::Array(list) => Some(list.len() as f64),
        Value::Object(object) => object
            .get("length")
            .filter(|length| **length != Value::Undefined)
            .and_then(coerce),
        _ => None,
    }
}

/// `codePointLength`.
fn code_points(s: &JsString) -> f64 {
    char::decode_utf16(s.units().iter().copied()).count() as f64
}

fn lengthable(value: &Value) -> &'static str {
    match value {
        Value::Array(_) => "array",
        Value::String(_) => "string",
        _ => "unknown",
    }
}

/// `Number(value)`; `None` when the conversion throws.
pub(super) fn coerce(value: &Value) -> Option<f64> {
    Some(match value {
        Value::Undefined => f64::NAN,
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        // An array and an object convert through their text.
        other => to_number(&template(other)?),
    })
}

/// `isValidIPv6`.
fn is_ipv6(address: &str) -> bool {
    !address.is_empty()
        && address
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        && url::Host::parse(&format!("[{address}]")).is_ok()
}

/// One check against the value, adding what it finds.
pub(super) fn apply(checked: &Checked, payload: &mut Payload) {
    let value = &payload.value;
    let declared = checked.message.clone();
    let mut push = |mut issue: Raw| {
        issue.declared.clone_from(&declared);
        payload.issues.push(issue);
    };
    let origin = text(lengthable(value));
    let size = |code: &str, bound_key: &str, bound: f64, origin: Value| {
        Raw::new(
            [
                ("origin", origin),
                ("code", text(code)),
                (bound_key, Value::Number(bound)),
                ("inclusive", Value::Bool(true)),
            ],
            value,
        )
        .resume(true)
    };
    match &checked.check {
        Check::Greater { bound, inclusive } | Check::Less { bound, inclusive } => {
            let above = matches!(checked.check, Check::Greater { .. });
            let n = coerce(value).unwrap_or(f64::NAN);
            let passes = match (above, inclusive) {
                (true, true) => n >= *bound,
                (true, false) => n > *bound,
                (false, true) => n <= *bound,
                (false, false) => n < *bound,
            };
            if !passes {
                let (code, key) = if above {
                    ("too_small", "minimum")
                } else {
                    ("too_big", "maximum")
                };
                let fields = [
                    ("origin", text("number")),
                    ("code", text(code)),
                    (key, Value::Number(*bound)),
                    ("inclusive", Value::Bool(*inclusive)),
                ];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::Integer => {
            let Value::Number(n) = value else {
                return;
            };
            if n.fract() != 0.0 || !n.is_finite() {
                let fields = [
                    ("expected", text("int")),
                    ("format", text("safeint")),
                    ("code", text("invalid_type")),
                ];
                push(Raw::new(fields, value).resume(false));
            } else if n.abs() > MAX_SAFE_INTEGER {
                let (code, key, bound) = if *n > 0.0 {
                    ("too_big", "maximum", MAX_SAFE_INTEGER)
                } else {
                    ("too_small", "minimum", -MAX_SAFE_INTEGER)
                };
                let fields = [
                    ("code", text(code)),
                    (key, Value::Number(bound)),
                    (
                        "note",
                        text("Integers must be within the safe integer range."),
                    ),
                    ("origin", text("int")),
                    ("inclusive", Value::Bool(true)),
                ];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::MinLength(minimum) => {
            let units = length_of(value).unwrap_or(f64::NAN);
            let length = match value {
                Value::String(s) if units >= *minimum && units < minimum * 2.0 => code_points(s),
                _ => units,
            };
            if length.is_nan() || length < *minimum {
                push(size("too_small", "minimum", *minimum, origin));
            }
        }
        Check::MaxLength(maximum) => {
            let units = length_of(value).unwrap_or(f64::NAN);
            let length = match value {
                Value::String(s) if units > *maximum => code_points(s),
                _ => units,
            };
            if length.is_nan() || length > *maximum {
                push(size("too_big", "maximum", *maximum, origin));
            }
        }
        Check::ExactLength(exact) => {
            let units = length_of(value).unwrap_or(f64::NAN);
            let length = match value {
                Value::String(s) if units >= *exact && units <= exact * 2.0 => code_points(s),
                _ => units,
            };
            // `===`: an object's `length` that is no number is not the one asked for, though
            // it still says which side of it the value is on.
            let held = match value {
                Value::Object(object) => matches!(object.get("length"), Some(Value::Number(_))),
                _ => true,
            };
            if !held || length != *exact {
                let (code, key) = if length > *exact {
                    ("too_big", "maximum")
                } else {
                    ("too_small", "minimum")
                };
                let fields = [
                    ("origin", origin),
                    ("code", text(code)),
                    (key, Value::Number(*exact)),
                    ("inclusive", Value::Bool(true)),
                    ("exact", Value::Bool(true)),
                ];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::Matches {
            regex,
            printed,
            format,
        } => {
            let Value::String(s) = value else {
                return;
            };
            // An expression the engine gives up on has not matched.
            // Each call sets the engine's state afresh, so a panic elsewhere leaves nothing to mend.
            let mut regex = regex.lock().unwrap_or_else(PoisonError::into_inner);
            regex.set_last_index(0);
            if !regex.test_js(s).unwrap_or(false) {
                let fields = [
                    ("origin", text("string")),
                    ("code", text("invalid_format")),
                    ("format", text(format)),
                    ("pattern", text(printed)),
                ];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::StartsWith(start) => {
            let Value::String(s) = value else {
                return;
            };
            let wanted: Vec<u16> = start.encode_utf16().collect();
            if !s.units().starts_with(&wanted) {
                let fields = [
                    ("origin", text("string")),
                    ("code", text("invalid_format")),
                    ("format", text("starts_with")),
                    ("prefix", text(start)),
                ];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::Url => {
            let Value::String(s) = value else {
                return;
            };
            let trimmed = String::from_utf16_lossy(crate::trim_units(s.units()));
            if can_parse_url(&trimmed) {
                let kept: Vec<u16> = crate::trim_units(s.units())
                    .iter()
                    .copied()
                    .filter(|&u| !matches!(u, 0x09 | 0x0a | 0x0d))
                    .collect();
                payload.value = Value::String(JsString::from_units(kept));
            } else {
                let fields = [("code", text("invalid_format")), ("format", text("url"))];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::Ipv6 => {
            let Value::String(s) = value else {
                return;
            };
            if !is_ipv6(&s.to_string_lossy()) {
                let fields = [("code", text("invalid_format")), ("format", text("ipv6"))];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::Trim => {
            if let Value::String(s) = value {
                let trimmed = crate::trim_units(s.units()).to_vec();
                payload.value = Value::String(JsString::from_units(trimmed));
            }
        }
        Check::Refine(test) => {
            if !test(value) {
                let fields = [("code", text("custom")), ("path", Value::Array(Vec::new()))];
                push(Raw::new(fields, value).resume(true));
            }
        }
        Check::SuperRefine(look) => {
            let mut context = Refinement {
                added: Vec::new(),
                input: value.clone(),
            };
            look(value, &mut context);
            for issue in context.added {
                push(issue.resume(true));
            }
        }
    }
}
