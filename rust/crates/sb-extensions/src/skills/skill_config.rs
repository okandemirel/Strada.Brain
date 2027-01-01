//! `skills/skill-config.ts`: `<app home>/skills.json`, a file left at `~/.strada` while the app
//! home is elsewhere staying the one read and written.
//!
//! A file that exists but cannot be read or parsed is not an empty one: it may hold
//! `enabled: false` entries, so the result says `unreadable` and callers fail closed.

use std::future::ready;

use sb_contracts::skills::types::{SkillConfig, SkillConfigEntry};
use sb_js::json::{Object, Value, parse, stringify_pretty};
use sb_js::{ErrorKind, JsError, JsString, path};
use sb_rt::{set_immediate, start};

use super::skill_gating::truthy;
use super::{World, make_dirs_async, read_text, write_text};
use crate::error::SkillError;

fn skills_json_path(world: &World) -> String {
    world.strada_home_entry("skills.json")
}

/// The file's text, or `None` when it does not exist; any other failure throws.
async fn read_if_present(path: &str) -> Result<Option<String>, SkillError> {
    let read = read_text(path);
    // `await readFile` is answered in a later turn of the loop: what else waits goes on first.
    set_immediate().await;
    match read {
        Ok(text) => Ok(Some(text)),
        Err(SkillError::Fs { code, .. }) if code == "ENOENT" => Ok(None),
        Err(e) => Err(e),
    }
}

fn unreadable(why: impl Into<JsString>) -> SkillConfig {
    SkillConfig {
        unreadable: Some(why.into()),
        ..SkillConfig::default()
    }
}

/// The user's skill configuration; empty when the file does not exist.
pub async fn read_skill_config(world: World) -> SkillConfig {
    let path = skills_json_path(&world);
    let raw = match start(async move { read_if_present(&path).await }).await {
        Ok(Some(raw)) => raw,
        Ok(None) => return SkillConfig::default(),
        Err(e) => return unreadable(e.to_string().as_str()),
    };
    let parsed = match parse(&raw) {
        Ok(parsed) => parsed,
        Err(e) => return unreadable(format!("invalid JSON: {}", e.message).as_str()),
    };
    config_from(parsed)
}

/// The members a JavaScript object has: an array's are its indices.
fn members(value: &Value) -> Vec<(JsString, Value)> {
    match value {
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(i, v)| (JsString::from(i.to_string().as_str()), v.clone()))
            .collect(),
        _ => Vec::new(),
    }
}

/// The checks of a parsed file.
pub(crate) fn config_from(parsed: Value) -> SkillConfig {
    if !matches!(parsed, Value::Object(_) | Value::Array(_)) {
        return unreadable("not a JSON object");
    }
    let mut top = match &parsed {
        Value::Object(o) => o.clone(),
        _ => Object::new(),
    };
    let listed = match top.get("entries") {
        Some(entries @ (Value::Object(_) | Value::Array(_))) => members(entries),
        _ => return SkillConfig::default(),
    };
    top.remove("unreadable");
    let is_array = matches!(top.get("entries"), Some(Value::Array(_)));
    let mut entries = Vec::new();
    let mut kept = Object::new();
    for (key, entry) in listed {
        if !matches!(entry, Value::Object(_) | Value::Array(_)) {
            continue;
        }
        let mut read_from = match &entry {
            Value::Object(o) => o.clone(),
            _ => Object::new(),
        };
        let enabled = match read_from.get("enabled") {
            Some(Value::Bool(b)) => *b,
            _ => true,
        };
        if let Value::Object(_) = entry {
            read_from.insert("enabled", enabled);
            kept.insert(key.clone(), Value::Object(read_from.clone()));
        } else {
            kept.insert(key.clone(), entry.clone());
        }
        let object = |name: &str| read_from.get(name).and_then(Value::as_object).cloned();
        entries.push((
            key.to_string_lossy(),
            SkillConfigEntry {
                enabled,
                env: object("env"),
                config: object("config"),
                read_from,
            },
        ));
    }
    if is_array {
        // A deleted element leaves a hole, which JSON writes as `null`.
        if let Some(Value::Array(items)) = top.get_mut("entries") {
            for item in items.iter_mut() {
                if !matches!(item, Value::Object(_) | Value::Array(_)) {
                    *item = Value::Null;
                } else if let Value::Object(o) = item
                    && !matches!(o.get("enabled"), Some(Value::Bool(_)))
                {
                    o.insert("enabled", true);
                }
            }
        }
    } else {
        top.insert("entries", kept);
    }
    SkillConfig {
        unreadable: None,
        entries,
        read_from: top,
    }
}

/// The object `writeSkillConfig` turns into JSON: what was read, without the marker, and each
/// entry as it now is.
fn persisted(config: &SkillConfig) -> Value {
    let mut top = config.read_from.clone();
    top.remove("unreadable");
    if matches!(top.get("entries"), Some(Value::Array(_))) {
        return Value::Object(top);
    }
    let before = top.get("entries").and_then(Value::as_object).cloned();
    let mut entries = Object::new();
    for (name, entry) in &config.entries {
        let original = before.as_ref().and_then(|b| b.get(name.as_str()));
        if let Some(array @ Value::Array(_)) = original
            && entry.read_from.is_empty()
        {
            entries.insert(name.as_str(), array.clone());
            continue;
        }
        let mut object = entry.read_from.clone();
        object.insert("enabled", entry.enabled);
        for (key, value) in [("env", &entry.env), ("config", &entry.config)] {
            if let Some(value) = value
                && !object.contains_key(key)
            {
                object.insert(key, value.clone());
            }
        }
        entries.insert(name.as_str(), object);
    }
    top.insert("entries", entries);
    Value::Object(top)
}

/// Replaces the file atomically (temp file and rename), creating its directory.
pub async fn write_skill_config(world: World, config: SkillConfig) -> Result<(), SkillError> {
    let value = persisted(&config);
    let target = skills_json_path(&world);
    ready(make_dirs_async(&path::dirname(&target))).await?;
    let mut random = [0_u8; 4];
    getrandom::fill(&mut random).map_err(|e| SkillError::Refused(e.to_string()))?;
    let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let temp = format!("{target}.{}.{hex}.tmp", std::process::id());
    let text = format!("{}\n", stringify_pretty(&value, "  ")?);
    ready(write_text(&temp, &text)).await?;
    let renamed = sb_log::node_fs::rename(&temp, &target).map_err(|e| {
        let reason = sb_log::node_fs::reason(&e);
        SkillError::Fs {
            code: reason.split(':').next().unwrap_or_default().to_owned(),
            message: format!("{reason}, rename '{temp}' -> '{target}'"),
        }
    });
    if let Err(error) = ready(renamed).await {
        let _ = ready(std::fs::remove_file(&temp)).await;
        return Err(error);
    }
    Ok(())
}

/// `{ ...existing, enabled }`.
fn spread(existing: &Value, enabled: bool) -> Object {
    let mut object: Object = members(existing).into_iter().collect();
    object.insert("enabled", enabled);
    object
}

/// The longest string V8 makes.
const MAX_STRING_LENGTH: usize = (1 << 29) - 24;

/// `entries[name] = { ...entries[name], enabled }` where `entries` is an array: only an index is
/// written, the places before it that were not there as `null`.
fn set_in_list(items: &mut Vec<Value>, name: &str, enabled: bool) -> Result<(), SkillError> {
    let range_error = |message: &str| {
        Err(SkillError::Js(JsError {
            kind: ErrorKind::RangeError,
            message: message.to_owned(),
        }))
    };
    if name == "length" {
        return range_error("Invalid array length");
    }
    let index = name.parse::<u32>().ok().filter(|i| i.to_string() == name);
    let Some(index) = index.filter(|i| *i != u32::MAX).map(|i| i as usize) else {
        return Ok(());
    };
    // Each place takes a line of ten characters.
    if index.saturating_mul(10) > MAX_STRING_LENGTH {
        return range_error("Invalid string length");
    }
    if items.len() <= index {
        items.resize(index + 1, Value::Null);
    }
    if let Some(item) = items.get_mut(index) {
        *item = Value::Object(spread(item, enabled));
    }
    Ok(())
}

/// Enables or disables a skill by name, keeping the entry's other fields. Refuses to rewrite a
/// file it cannot read, which would drop every other entry.
pub async fn set_skill_enabled(
    world: World,
    name: String,
    enabled: bool,
) -> Result<(), SkillError> {
    let mut config = start(read_skill_config(world.clone())).await;
    if let Some(why) = config
        .unreadable
        .as_ref()
        .filter(|w| truthy(&Value::String((*w).clone())))
    {
        return Err(SkillError::Refused(format!(
            "{} could not be read ({}); repair or remove it first",
            skills_json_path(&world),
            why.to_string_lossy()
        )));
    }
    if !matches!(
        config.read_from.get("entries"),
        Some(Value::Object(_) | Value::Array(_))
    ) {
        config.read_from.insert("entries", Object::new());
    }
    let listed = config.read_from.get_mut("entries");
    if let Some(Value::Array(items)) = listed {
        set_in_list(items, &name, enabled)?;
        return start(write_skill_config(world, config)).await;
    }
    let original = listed.and_then(|entries| entries.get(name.as_str()).cloned());
    match config.entries.iter_mut().find(|(n, _)| *n == name) {
        Some((_, entry)) => {
            entry.enabled = enabled;
            if let Some(array @ Value::Array(_)) = original {
                entry.read_from = spread(&array, enabled);
            }
        }
        // Assigning it sets the prototype of `entries`, which is not written.
        None if name == "__proto__" => {}
        None => config.entries.push((
            name,
            SkillConfigEntry {
                enabled,
                ..SkillConfigEntry::default()
            },
        )),
    }
    start(write_skill_config(world, config)).await
}
