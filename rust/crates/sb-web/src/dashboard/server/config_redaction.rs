//! Masking of secrets in the configuration snapshot the dashboard serves.

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_log::secret_patterns::sanitize_secrets;

use super::super::server_daemon_routes::template;

/// `/key|token|secret|password|credential|auth|uri|dsn/i`.
const SENSITIVE_WORDS: [&str; 8] = [
    "key",
    "token",
    "secret",
    "password",
    "credential",
    "auth",
    "uri",
    "dsn",
];

fn is_sensitive(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    SENSITIVE_WORDS.iter().any(|word| key.contains(word))
}

/// `/(?:^|\.)env(?:\.|$)/i`: an environment map, where per-server credentials live under
/// whatever name the server reads, so every value under it is masked.
fn is_env_map(key: &str) -> bool {
    key.split('.').any(|part| part.eq_ignore_ascii_case("env"))
}

/// Recursively masks the values whose key names a secret.
pub fn mask_sensitive_config(config: &Object) -> Object {
    let mut masked = Object::new();
    for (key, value) in config.iter() {
        let name = key.to_string_lossy();
        // Assigning `masked["__proto__"]` sets the prototype; nothing is stored.
        if name == "__proto__" {
            continue;
        }
        let value = if is_env_map(&name) {
            mask_every_value(value)
        } else if is_sensitive(&name) {
            mask_secret(value)
        } else {
            mask_config_value(value)
        };
        masked.insert(key.clone(), value);
    }
    masked
}

/// Arrays are walked like objects.
pub fn mask_config_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(mask_config_value).collect()),
        Value::Object(object) => Value::Object(mask_sensitive_config(object)),
        Value::String(text) => sanitize_secrets(text.clone())
            .unwrap_or_else(|_| JsString::from("***"))
            .into(),
        other => other.clone(),
    }
}

pub fn mask_every_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(mask_every_value).collect()),
        Value::Object(object) => {
            let mut out = Object::new();
            for (key, value) in object.iter() {
                out.insert(key.clone(), mask_every_value(value));
            }
            Value::Object(out)
        }
        other => mask_secret(other),
    }
}

/// The first and last four UTF-16 units of a text longer than eight, else `***`.
pub fn mask_secret(value: &Value) -> Value {
    let text = match value {
        Value::Null | Value::Undefined => JsString::new(),
        other => template(other).unwrap_or_default(),
    };
    let units = text.units();
    if units.len() <= 8 {
        return "***".into();
    }
    let mut out = units[..4].to_vec();
    out.extend("***".encode_utf16());
    out.extend_from_slice(&units[units.len() - 4..]);
    JsString::from_units(out).into()
}
