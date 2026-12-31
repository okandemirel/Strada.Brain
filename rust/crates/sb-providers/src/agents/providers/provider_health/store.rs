//! The health file: what survives a restart.

use std::path::Path;

use sb_js::json::{self, Object, Value};
use sb_js::{JsString, to_lower_case, trim};
use sb_log::{Meta, get_logger_safe};

use super::ProviderHealthRegistry;
use crate::agents::providers::js_value::{is_nullish, prop, to_number, to_text, truthy};

/// One entry as it is held, fields nobody knows included.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderHealthEntry(pub Value);

impl ProviderHealthEntry {
    pub fn status(&self) -> String {
        to_text(&prop(Some(&self.0), "status")).to_string_lossy()
    }

    pub fn consecutive_failures(&self) -> f64 {
        to_number(&prop(Some(&self.0), "consecutiveFailures"))
    }

    pub fn last_failure_at(&self) -> f64 {
        to_number(&prop(Some(&self.0), "lastFailureAt"))
    }

    pub fn last_error(&self) -> Option<JsString> {
        self.0.get("lastError").and_then(Value::as_str).cloned()
    }

    pub fn cooldown_until(&self) -> f64 {
        to_number(&prop(Some(&self.0), "cooldownUntil"))
    }

    pub fn identity(&self) -> Option<JsString> {
        self.0.get("identity").and_then(Value::as_str).cloned()
    }
}

/// Why a file could not be read: the message the original logs.
struct Unreadable(String);

fn not_iterable(what: &str) -> Unreadable {
    Unreadable(format!("{what} is not iterable"))
}

/// What `for (const x of value)` visits.
fn iterate(value: &Value, what: &str) -> Result<Vec<Value>, Unreadable> {
    match value {
        Value::Array(items) => Ok(items.clone()),
        Value::String(text) => Ok(code_points(text)),
        _ => Err(not_iterable(what)),
    }
}

fn code_points(text: &JsString) -> Vec<Value> {
    char::decode_utf16(text.units().iter().copied())
        .map(|c| {
            let units = match c {
                Ok(c) => c.encode_utf16(&mut [0; 2]).to_vec(),
                Err(lone) => vec![lone.unpaired_surrogate()],
            };
            Value::String(JsString::from_units(units))
        })
        .collect()
}

/// `const [k, v] = item`.
fn pair(item: &Value) -> Result<(Value, Value), Unreadable> {
    let parts = match item {
        Value::Array(items) => items.clone(),
        Value::String(text) => code_points(text),
        _ => return Err(not_iterable(".for")),
    };
    let mut parts = parts.into_iter();
    let mut next = || parts.next().unwrap_or(Value::Undefined);
    Ok((next(), next()))
}

/// `providerRecordKey(name)` on whatever the file holds as a name.
fn record_key(registry: &ProviderHealthRegistry, name: &Value) -> Result<String, Unreadable> {
    match name {
        Value::String(text) => {
            let text = text.to_string_lossy();
            Ok(if trim(&to_lower_case(&text)).is_empty() {
                String::new()
            } else {
                registry.norm(&text)
            })
        }
        Value::Undefined | Value::Null => Err(Unreadable(format!(
            "Cannot read properties of {} (reading 'trim')",
            to_text(name).to_string_lossy()
        ))),
        _ => Err(Unreadable("name.trim is not a function".to_owned())),
    }
}

impl ProviderHealthRegistry {
    fn snapshot(&self) -> Value {
        let state = self.0.state.borrow();
        let pair = |k: Value, v: Value| Value::Array(vec![k, v]);
        let mut data = Object::new();
        data.insert(
            "entries",
            Value::Array(
                state
                    .entries
                    .iter()
                    .map(|(k, v)| pair(Value::from(k.as_str()), v.clone()))
                    .collect(),
            ),
        );
        data.insert(
            "thinkingDisabled",
            Value::Array(state.thinking_disabled.clone()),
        );
        data.insert(
            "thinkingCounters",
            Value::Array(
                state
                    .thinking_re_enable_counters
                    .iter()
                    .map(|(k, v)| pair(k.clone(), v.clone()))
                    .collect(),
            ),
        );
        data.insert(
            "downEpisodes",
            Value::Array(
                state
                    .down_episodes
                    .iter()
                    .map(|(k, v)| pair(Value::from(k.as_str()), Value::Number(*v)))
                    .collect(),
            ),
        );
        Value::Object(data)
    }

    /// Writes beside and renames. Best effort: a failure is silent.
    pub fn save(&self, path: &str) {
        let Ok(text) = json::stringify_pretty(&self.snapshot(), "  ") else {
            return;
        };
        let tmp = format!("{path}.{}.tmp", std::process::id());
        if std::fs::write(&tmp, text).is_ok() {
            // Persistence is best-effort.
            let _ = sb_log::node_fs::rename(&tmp, path);
        }
    }

    pub(super) fn persist_now(&self) {
        let path = self.0.state.borrow().persist_path.clone();
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            self.save(&path);
        }
    }

    fn restore(&self, text: &str) -> Result<(), Unreadable> {
        let raw = json::parse(text).map_err(|e| Unreadable(e.message))?;
        if raw == Value::Null {
            return Err(Unreadable(
                "Cannot read properties of null (reading 'entries')".to_owned(),
            ));
        }
        // An array's `entries` is its method, which cannot be iterated.
        if matches!(raw, Value::Array(_)) {
            return Err(Unreadable("raw.entries is not iterable".to_owned()));
        }
        let field = |name: &str| prop(Some(&raw), name);
        let entries = field("entries");
        if truthy(&entries) {
            for item in iterate(&entries, "raw.entries")? {
                let (k, v) = pair(&item)?;
                // Re-keyed: old files hold the display name.
                let key = record_key(self, &k)?;
                self.0.state.borrow_mut().entries.set(key, v);
            }
        }
        let episodes = field("downEpisodes");
        if truthy(&episodes) {
            for item in iterate(&episodes, "raw.downEpisodes")? {
                let (k, v) = pair(&item)?;
                if let Value::Number(n) = v
                    && n.is_finite()
                    && n > 0.0
                {
                    let key = record_key(self, &k)?;
                    self.0.state.borrow_mut().down_episodes.set(key, n);
                }
            }
        }
        let disabled = field("thinkingDisabled");
        if truthy(&disabled) {
            for p in iterate(&disabled, "raw.thinkingDisabled")? {
                let mut state = self.0.state.borrow_mut();
                let held = !is_container(&p) && state.thinking_disabled.contains(&p);
                if !held {
                    state.thinking_disabled.push(p);
                }
            }
        }
        let counters = field("thinkingCounters");
        if truthy(&counters) {
            for item in iterate(&counters, "raw.thinkingCounters")? {
                let (k, v) = pair(&item)?;
                let mut state = self.0.state.borrow_mut();
                let list = &mut state.thinking_re_enable_counters;
                match list
                    .iter_mut()
                    .find(|(have, _)| *have == k && !is_container(&k))
                {
                    Some(slot) => slot.1 = v,
                    None => list.push((k, v)),
                }
            }
        }
        Ok(())
    }

    /// Loads `path` and persists there from now on. A second call reads again.
    pub fn load(&self, path: &str) {
        self.0.state.borrow_mut().persist_path = Some(path.to_owned());
        if !Path::new(path).exists() {
            return;
        }
        let read = std::fs::read(path)
            .map_err(|e| {
                let reason = sb_log::node_fs::reason(&e);
                Unreadable(if Path::new(path).is_dir() {
                    format!("{reason}, read")
                } else {
                    format!("{reason}, open '{path}'")
                })
            })
            .and_then(|bytes| self.restore(&String::from_utf8_lossy(&bytes)));
        if let Err(Unreadable(error)) = read
            && Path::new(path).exists()
        {
            let mut meta = Meta::new();
            meta.insert("path", path);
            meta.insert("error", error);
            let _ = get_logger_safe().warn(
                "Provider health file could not be read — every recorded cooldown is lost for this boot",
                Some(meta),
            );
        }
    }
}

/// An object or an array: a `Set` or `Map` holds each one apart.
fn is_container(value: &Value) -> bool {
    !is_nullish(value) && matches!(value, Value::Array(_) | Value::Object(_))
}
