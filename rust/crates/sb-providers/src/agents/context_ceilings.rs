//! `agents/context-ceilings.ts`: the window a provider actually answers within, learned from a
//! hang and kept beside the health file.
//!
//! The map and the path are module state, kept per thread: one thread owns state.

use std::cell::RefCell;

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, to_lower_case, trim};

use super::providers::provider_identity::canonicalize_provider_name;

pub const CONTEXT_CEILING_MIN_TOKENS: f64 = 8_192.0;
pub const CONTEXT_CEILING_SHRINK: f64 = 0.8;
pub const CONTEXT_CEILINGS_FILE: &str = "context-ceilings.json";
/// A learned ceiling lapses after a week.
pub const CONTEXT_CEILING_TTL_MS: f64 = 7.0 * 24.0 * 60.0 * 60.0 * 1000.0;
/// A hang on a prompt small for the declared window teaches nothing.
pub const CONTEXT_CEILING_MIN_PROMPT_SHARE: f64 = 0.25;

#[derive(Clone, Copy)]
struct CeilingRecord {
    ceiling: f64,
    observed_tokens: f64,
    learned_at: f64,
}

#[derive(Default)]
struct State {
    /// In insertion order, as the original's `Map`.
    ceilings: Vec<(String, CeilingRecord)>,
    store_path: Option<String>,
    loaded: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// Providers whose display name and configured name are the same seat.
fn alias(provider: &str) -> &str {
    match provider {
        "claude" | "anthropic" => "anthropic",
        "gpt" | "codex" => "openai",
        other => other,
    }
}

/// Ceilings are per provider and model; a call without a model uses the provider's key.
pub fn ceiling_key(provider: &str, model: Option<&str>) -> String {
    let canonical =
        canonicalize_provider_name(Some(provider)).unwrap_or_else(|| to_lower_case(trim(provider)));
    let provider_key = alias(&canonical);
    match model
        .map(|m| to_lower_case(trim(m)))
        .filter(|m| !m.is_empty())
    {
        Some(model) => format!("{provider_key}/{model}"),
        None => provider_key.to_owned(),
    }
}

fn norm(stored: &str) -> String {
    match stored.split_once('/') {
        Some((provider, model)) => ceiling_key(provider, Some(model)),
        None => ceiling_key(stored, None),
    }
}

fn set(ceilings: &mut Vec<(String, CeilingRecord)>, key: String, record: CeilingRecord) {
    match ceilings.iter_mut().find(|(k, _)| *k == key) {
        Some((_, held)) => *held = record,
        None => ceilings.push((key, record)),
    }
}

fn record_value(ceiling: Value, observed_tokens: Value, learned_at: Value) -> Value {
    let mut object = Object::new();
    object.insert("ceiling", ceiling);
    object.insert("observedTokens", observed_tokens);
    object.insert("learnedAt", learned_at);
    Value::Object(object)
}

/// `Object.entries(JSON.parse(readFileSync(path, "utf8")))`; `None` where that throws.
fn entries_of(path: &str) -> Option<Vec<(String, Value)>> {
    let bytes = std::fs::read(path).ok()?;
    let text = JsString::from(String::from_utf8_lossy(&bytes).as_ref());
    let parsed = json::parse_js(&text).ok()?;
    let entries = match &parsed {
        Value::Object(object) => object
            .iter()
            .map(|(k, v)| (k.to_string_lossy(), v.clone()))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        // `Object.entries(null)` throws; a text, a number or a boolean has no record in it.
        Value::Null => return None,
        _ => Vec::new(),
    };
    Some(entries)
}

/// The `ceiling` of a stored record that states one as a number.
fn stated_ceiling(record: &Value) -> Option<f64> {
    record.get("ceiling").and_then(Value::as_number)
}

fn load_once(state: &mut State) {
    if state.loaded {
        return;
    }
    state.loaded = true;
    let Some(path) = state.store_path.as_deref().filter(|p| !p.is_empty()) else {
        return;
    };
    for (name, record) in entries_of(path).unwrap_or_default() {
        let Some(ceiling) = stated_ceiling(&record).filter(|c| *c >= CONTEXT_CEILING_MIN_TOKENS)
        else {
            continue;
        };
        let number = |key| record.get(key).and_then(Value::as_number);
        set(
            &mut state.ceilings,
            norm(&name),
            CeilingRecord {
                ceiling,
                observed_tokens: number("observedTokens").unwrap_or(ceiling),
                learned_at: number("learnedAt").unwrap_or(0.0),
            },
        );
    }
}

/// Persistence is best effort: the ceiling in this process still applies.
fn save(state: &State) {
    let Some(path) = state.store_path.as_deref().filter(|p| !p.is_empty()) else {
        return;
    };
    let mut all = Object::new();
    for (key, record) in &state.ceilings {
        all.insert(
            key.as_str(),
            record_value(
                Value::Number(record.ceiling),
                Value::Number(record.observed_tokens),
                Value::Number(record.learned_at),
            ),
        );
    }
    if sb_sqlite::make_dirs(&sb_js::path::dirname(path)).is_err() {
        return;
    }
    let tmp = format!("{path}.{}.tmp", std::process::id());
    let Ok(text) = json::stringify_pretty(&Value::Object(all), "  ") else {
        return;
    };
    if std::fs::write(&tmp, text).is_ok() {
        let _ = sb_log::node_fs::rename(&tmp, path);
    }
}

/// The record in force for `key`, dropping it once it has lapsed.
fn live(state: &mut State, key: &str, now: f64) -> Option<CeilingRecord> {
    let at = state.ceilings.iter().position(|(k, _)| k == key)?;
    let record = state.ceilings.get(at).map(|(_, r)| *r)?;
    if now - record.learned_at <= CONTEXT_CEILING_TTL_MS {
        return Some(record);
    }
    state.ceilings.remove(at);
    save(state);
    None
}

/// Where ceilings persist; set once at boot next to `provider-health.json`.
pub fn configure_context_ceiling_store(path: Option<&str>) {
    STATE.with_borrow_mut(|state| {
        state.store_path = path.map(str::to_owned);
        state.loaded = false;
        state.ceilings.clear();
    });
}

/// The same store, read without touching this process's map (for `strada status`): provider to
/// `{ceiling, observedTokens, learnedAt}`, the last two as the file has them.
pub fn read_context_ceilings(path: &str) -> Object {
    let mut out = Object::new();
    let Some(entries) = entries_of(path) else {
        return out;
    };
    for (name, record) in entries {
        let Some(ceiling) = stated_ceiling(&record) else {
            continue;
        };
        // Assigning `__proto__` sets the prototype and adds no key.
        if name == "__proto__" {
            continue;
        }
        let kept = |key: &str, otherwise: f64| match record.get(key) {
            Some(value) if !matches!(value, Value::Null | Value::Undefined) => value.clone(),
            _ => Value::Number(otherwise),
        };
        out.insert(
            name.as_str(),
            record_value(
                Value::Number(ceiling),
                kept("observedTokens", ceiling),
                kept("learnedAt", 0.0),
            ),
        );
    }
    out
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CeilingScope<'a> {
    /// The model the call was planned for.
    pub model: Option<&'a str>,
    /// The window the provider declares.
    pub declared_window: Option<f64>,
}

/// A turn of `observed_tokens` hung: the ceiling now in force, or `None` when the observation
/// teaches nothing.
pub fn record_context_ceiling(
    provider: &str,
    observed_tokens: f64,
    now: Option<f64>,
    scope: CeilingScope<'_>,
) -> Option<f64> {
    let now = now.unwrap_or_else(sb_rt::date_now);
    STATE.with_borrow_mut(|state| {
        load_once(state);
        if !observed_tokens.is_finite() || observed_tokens <= 0.0 {
            return None;
        }
        if let Some(window) = scope.declared_window.filter(|w| *w != 0.0 && !w.is_nan())
            && observed_tokens < window * CONTEXT_CEILING_MIN_PROMPT_SHARE
        {
            return None;
        }
        let next =
            CONTEXT_CEILING_MIN_TOKENS.max((observed_tokens * CONTEXT_CEILING_SHRINK).floor());
        let key = ceiling_key(provider, scope.model);
        if live(state, &key, now).is_some_and(|prev| prev.ceiling <= next) {
            return None;
        }
        set(
            &mut state.ceilings,
            key,
            CeilingRecord {
                ceiling: next,
                observed_tokens: observed_tokens.floor(),
                learned_at: now,
            },
        );
        save(state);
        Some(next)
    })
}

/// The provider just answered a prompt of `answered_tokens`: a ceiling below that is dropped.
pub fn note_context_answered(
    provider: &str,
    answered_tokens: f64,
    scope: CeilingScope<'_>,
    now: Option<f64>,
) {
    let now = now.unwrap_or_else(sb_rt::date_now);
    STATE.with_borrow_mut(|state| {
        load_once(state);
        let key = ceiling_key(provider, scope.model);
        let Some(record) = live(state, &key, now) else {
            return;
        };
        if !answered_tokens.is_finite() || answered_tokens <= record.ceiling {
            return;
        }
        state.ceilings.retain(|(k, _)| *k != key);
        save(state);
    });
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectiveWindow {
    pub window: f64,
    /// Named when the learned value is the one in force.
    pub learned: Option<f64>,
}

/// min(declared, learned).
pub fn effective_context_window(
    provider: &str,
    declared: f64,
    scope: CeilingScope<'_>,
    now: Option<f64>,
) -> EffectiveWindow {
    let now = now.unwrap_or_else(sb_rt::date_now);
    STATE.with_borrow_mut(|state| {
        load_once(state);
        match live(state, &ceiling_key(provider, scope.model), now) {
            // `ceiling >= declared` is false against a declared window that is no number.
            Some(record) if record.ceiling < declared || declared.is_nan() => EffectiveWindow {
                window: record.ceiling,
                learned: Some(record.ceiling),
            },
            _ => EffectiveWindow {
                window: declared,
                learned: None,
            },
        }
    })
}
