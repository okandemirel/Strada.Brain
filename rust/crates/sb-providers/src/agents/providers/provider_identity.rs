//! `agents/providers/provider-identity.ts`: the names a provider goes by.

use sb_js::{to_lower_case, trim};

use crate::agents::providers::provider_registry::PROVIDER_PRESETS;

const DIRECT_PROVIDER_ALIASES: [(&str, &str); 8] = [
    ("anthropic claude", "claude"),
    ("ollama local", "ollama"),
    ("qwen alibaba", "qwen"),
    ("kimi moonshot", "kimi"),
    ("google gemini", "gemini"),
    ("together ai", "together"),
    ("fireworks ai", "fireworks"),
    ("moonshot", "kimi"),
];

fn canonical_provider_names() -> impl Iterator<Item = &'static str> {
    ["claude", "anthropic", "ollama"]
        .into_iter()
        .chain(PROVIDER_PRESETS.iter().map(|p| p.name))
}

/// A fallback chain names itself `chain(a→b)`: that is no seat and no model.
pub fn is_chain_name(name: Option<&str>) -> bool {
    name.is_some_and(|name| to_lower_case(trim(name)).starts_with("chain("))
}

fn normalize_provider_key(value: &str) -> String {
    to_lower_case(trim(value))
}

/// Parentheticals out, then everything but `[a-z0-9]` to single spaces.
fn simplify_provider_key(value: &str) -> String {
    let normalized = normalize_provider_key(value);
    let mut bare = String::new();
    let mut rest = normalized.as_str();
    while let Some(open) = rest.find('(') {
        let (before, after) = rest.split_at(open);
        bare.push_str(before);
        match after.split_once(')') {
            Some((_, tail)) => {
                bare.push(' ');
                rest = tail;
            }
            None => {
                rest = after;
                break;
            }
        }
    }
    bare.push_str(rest);
    bare.split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A model id without its leading `provider/` namespace.
pub fn to_bare_model_id(model: Option<&str>) -> &str {
    let model = model.unwrap_or_default();
    model.split_once('/').map_or(model, |(_, bare)| bare)
}

pub fn canonicalize_provider_name(value: Option<&str>) -> Option<String> {
    let value = value.filter(|v| !v.is_empty())?;
    let normalized = normalize_provider_key(value);
    if normalized.is_empty() {
        return None;
    }
    if canonical_provider_names().any(|name| name == normalized) {
        return Some(normalized);
    }
    let simplified = simplify_provider_key(value);
    if let Some((_, to)) = DIRECT_PROVIDER_ALIASES
        .iter()
        .find(|(from, _)| *from == simplified)
    {
        return Some((*to).to_owned());
    }
    if let Some(name) =
        canonical_provider_names().find(|name| simplify_provider_key(name) == simplified)
    {
        return Some(name.to_owned());
    }
    if let Some(preset) = PROVIDER_PRESETS
        .iter()
        .find(|p| simplify_provider_key(p.label) == simplified)
    {
        return Some(preset.name.to_owned());
    }
    Some(normalized)
}

/// The key a provider's own records (health, catalog rows) live under.
pub fn provider_record_key(name: &str) -> String {
    let canonical = canonicalize_provider_name(Some(name))
        .unwrap_or_else(|| trim(&to_lower_case(name)).to_owned());
    if canonical == "anthropic" {
        "claude".to_owned()
    } else {
        canonical
    }
}
