//! What decides whether one skill may be loaded: the user's configuration, the gates and the
//! workspace trust.

use sb_contracts::skills::types::SkillConfig;
use sb_js::JsString;
use sb_js::json::{Object, Value};

/// `config.entries[name]?.enabled === false`.
pub(crate) fn disabled_by_user(config: &SkillConfig, name: &str) -> bool {
    config
        .entries
        .iter()
        .any(|(n, entry)| n == name && !entry.enabled)
}

/// `config.entries[name]?.env`, when it has keys: the object the injector takes.
pub(crate) fn env_overrides(config: &SkillConfig, name: &str) -> Option<Object> {
    let (_, entry) = config.entries.iter().find(|(n, _)| n == name)?;
    let written = entry.read_from.get("env").cloned();
    let env = written.or_else(|| entry.env.clone().map(Value::Object))?;
    let indexed = |items: Vec<Value>| -> Object {
        items
            .into_iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v))
            .collect()
    };
    let env = match &env {
        Value::Object(o) => o.clone(),
        Value::Array(items) => indexed(items.clone()),
        Value::String(s) => indexed(
            s.units()
                .iter()
                .map(|u| Value::String(JsString::from_units(vec![*u])))
                .collect(),
        ),
        _ => return None,
    };
    (!env.is_empty()).then_some(env)
}
