//! The private helpers of `config-schema.ts`: how an env string becomes a value.

use sb_js::json::{self, Value};
use sb_js::number::{parse_float, parse_int};
use sb_js::zod::{self, Refinement, Schema};
use sb_js::{JsString, to_lower_case, trim_units};

const TRUE_STRINGS: [&str; 4] = ["true", "1", "yes", "on"];
const FALSE_STRINGS: [&str; 4] = ["false", "0", "no", "off"];

/// The text of a value the schema has already held to a string.
pub(crate) fn units(value: &Value) -> JsString {
    value.as_str().cloned().unwrap_or_default()
}

pub(crate) fn text(value: &Value) -> String {
    units(value).to_string_lossy()
}

pub(crate) fn trimmed(value: &Value) -> String {
    String::from_utf16_lossy(trim_units(units(value).units()))
}

/// `JSON.stringify(s.slice(0, length))`.
pub(crate) fn quoted_head(s: &JsString, length: i64) -> String {
    json::stringify(&Value::String(s.slice(0, Some(length)))).unwrap_or_default()
}

/// `s.split(",").map((x) => x.trim()).filter(Boolean)`.
pub(crate) fn split_list(s: &JsString) -> Vec<JsString> {
    s.units()
        .split(|&u| u == u16::from(b','))
        .map(trim_units)
        .filter(|part| !part.is_empty())
        .map(|part| JsString::from_units(part.to_vec()))
        .collect()
}

pub(crate) fn strings(value: &Value) -> Value {
    Value::Array(
        split_list(&units(value))
            .into_iter()
            .map(Value::String)
            .collect(),
    )
}

/// Strict on purpose: an empty value means "unset" and keeps the default; anything outside the
/// accepted spellings fails validation.
pub(crate) fn bool_from_string(default: bool) -> Schema {
    zod::string()
        .transform(move |value: Value, ctx: &mut Refinement| {
            let s = units(&value);
            let normalized = to_lower_case(&trimmed(&value));
            if normalized.is_empty() {
                return Value::Bool(default);
            }
            if TRUE_STRINGS.contains(&normalized.as_str()) {
                return Value::Bool(true);
            }
            if FALSE_STRINGS.contains(&normalized.as_str()) {
                return Value::Bool(false);
            }
            ctx.add(format!(
                "expected a boolean (true/false, 1/0, yes/no, on/off), got {}",
                quoted_head(&s, 40)
            ));
            Value::Undefined
        })
        .prefault(default.to_string().as_str())
}

/// A boolean read from a JSON file: a JSON boolean, or any spelling [`bool_from_string`] accepts.
pub(crate) fn bool_from_json(default: bool) -> Schema {
    zod::preprocess(
        |v| match v {
            Value::Bool(b) => Value::from(b.to_string().as_str()),
            other => other,
        },
        bool_from_string(default),
    )
}

/// `z.string().transform((s) => parseInt(s, 10))`.
pub(crate) fn int_text() -> Schema {
    zod::string().transform(|v, _| Value::Number(parse_int(&text(&v), 10)))
}

/// `z.string().transform((s) => parseFloat(s))`.
pub(crate) fn float_text() -> Schema {
    zod::string().transform(|v, _| Value::Number(parse_float(&text(&v))))
}

/// `z.number().int().min(min).max(max)`.
pub(crate) fn whole(min: f64, max: f64) -> Schema {
    zod::number().int().min(min).max(max)
}

/// `z.number().min(min).max(max)`.
pub(crate) fn ranged(min: f64, max: f64) -> Schema {
    zod::number().min(min).max(max)
}

/// `parseInt` piped into `.int().min(min).max(max)`.
pub(crate) fn int_in(min: f64, max: f64) -> Schema {
    int_text().pipe(whole(min, max))
}

/// `parseFloat` piped into `.min(min).max(max)`.
pub(crate) fn float_in(min: f64, max: f64) -> Schema {
    float_text().pipe(ranged(min, max))
}

/// The port number schema.
pub(crate) fn port() -> Schema {
    int_in(1024.0, 65535.0)
}

/// A number that stays `undefined` when unset (absent or empty), so the consumer can tell "use
/// the default" apart from an explicit value such as 0.
pub(crate) fn optional_number(parse: fn(&str) -> f64, schema: Schema) -> Schema {
    zod::string()
        .optional()
        .transform(move |v, _| match &v {
            Value::String(s) if !trim_units(s.units()).is_empty() => {
                Value::Number(parse(&s.to_string_lossy()))
            }
            _ => Value::Undefined,
        })
        .pipe(schema.optional())
}

/// A comma-separated list.
pub(crate) fn comma_list() -> Schema {
    zod::string().transform(|v, _| strings(&v)).optional()
}

/// A comma-separated number list; blank tokens are dropped.
pub(crate) fn comma_number_list() -> Schema {
    zod::string()
        .transform(|v, _| {
            Value::Array(
                split_list(&units(&v))
                    .iter()
                    .map(|id| Value::Number(parse_int(&id.to_string_lossy(), 10)))
                    .collect(),
            )
        })
        .pipe(zod::array(zod::number().int()))
        .optional()
}

/// `true` when the runtime's `Intl` knows this time zone name.
pub(crate) fn is_valid_time_zone(name: &str) -> bool {
    sb_js::date::time_zone(name).is_some()
}
