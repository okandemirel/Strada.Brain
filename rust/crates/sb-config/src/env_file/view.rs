//! What of the saved configuration is shown to a person.

use sb_js::json::{Object, Value};
use sb_js::number;

const SECRET_SUFFIXES: [&str; 5] = ["API_KEY", "_TOKEN", "_SECRET", "PASSWORD", "AUTH_TOKEN"];

/// The effective configuration, safe to hand back over HTTP: with `shown_keys` it is an
/// allowlist, and every other key is reported as present only.
pub fn redact_effective_config(effective: &Object, shown_keys: Option<&[&str]>) -> Object {
    let mut out = Object::new();
    for (key, value) in effective.iter() {
        let name = key.to_string_lossy();
        if name == "__proto__" {
            continue;
        }
        let set = value.as_str().is_some_and(|v| !v.is_empty());
        let shown = shown_keys.is_none_or(|keys| keys.contains(&name.as_str()));
        let secret = SECRET_SUFFIXES.iter().any(|s| name.ends_with(s));
        let redacted = if !shown {
            Value::from(if set { "<set>" } else { "" })
        } else if secret && set {
            Value::from("<set>")
        } else {
            value.clone()
        };
        out.insert(key.clone(), redacted);
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveBudget {
    /// `None` when no limit is configured.
    pub daily_usd: Option<f64>,
    pub unlimited: bool,
    /// `$0.00` for an explicit zero, `unlimited` only for no limit.
    pub display: String,
}

pub fn describe_effective_budget(effective: &Object) -> EffectiveBudget {
    let unlimited = EffectiveBudget {
        daily_usd: None,
        unlimited: true,
        display: "unlimited".to_owned(),
    };
    let raw = effective
        .get("STRADA_BUDGET_DAILY_USD")
        .and_then(Value::as_str)
        .map(|v| v.to_string_lossy());
    let Some(raw) = raw.as_deref().map(sb_js::trim).filter(|r| !r.is_empty()) else {
        return unlimited;
    };
    let value = number::to_number(raw);
    if !value.is_finite() || value < 0.0 {
        return unlimited;
    }
    // Two digits are always in `toFixed`'s range.
    let Ok(fixed) = number::to_fixed(value, 2) else {
        return unlimited;
    };
    EffectiveBudget {
        daily_usd: Some(value),
        unlimited: false,
        display: format!("${fixed}"),
    }
}
