//! What earlier runs stored: the completion marker and the progress of a run with failures.

use std::collections::HashSet;

use sb_contracts::AppError;
use sb_js::json::{self, Object, Value};
use sb_js::{JsString, date};
use sb_log::log;

use super::super::memory_store::js_thrown;
use super::legacy_format::{MIGRATION_MARKER, MIGRATION_PROGRESS, read_json};
use crate::memory::js_values::{date_parse, member};
use crate::memory::node_files;

/// What a `Set` compares ids by. An object or a list is the one of its entry.
#[derive(Clone, PartialEq, Eq, Hash)]
enum IdKey {
    Undefined,
    Null,
    Bool(bool),
    Number(u64),
    Text(JsString),
    OfEntry(usize),
}

fn key(id: &Value, entry: usize) -> IdKey {
    match id {
        Value::Undefined => IdKey::Undefined,
        Value::Null => IdKey::Null,
        Value::Bool(b) => IdKey::Bool(*b),
        // -0 and 0 are one.
        Value::Number(n) => IdKey::Number((*n + 0.0).to_bits()),
        Value::String(s) => IdKey::Text(s.clone()),
        Value::Array(_) | Value::Object(_) => IdKey::OfEntry(entry),
    }
}

/// A `Set` of ids, in the order they were added.
#[derive(Default)]
pub(super) struct IdSet {
    keys: HashSet<IdKey>,
    values: Vec<Value>,
}

impl IdSet {
    /// `entry` is the place of the entry the id came from.
    pub(super) fn add(&mut self, id: &Value, entry: usize) {
        if self.keys.insert(key(id, entry)) {
            self.values.push(id.clone());
        }
    }

    pub(super) fn has(&self, id: &Value, entry: usize) -> bool {
        self.keys.contains(&key(id, entry))
    }

    /// Adds every member of `other`, in its order.
    pub(super) fn add_all(&mut self, other: Covered) {
        for (value, key) in other.order {
            if self.keys.insert(key) {
                self.values.push(value);
            }
        }
    }
}

/// The ids a completion marker covers, in the marker's order.
#[derive(Default)]
pub(super) struct Covered {
    keys: HashSet<IdKey>,
    order: Vec<(Value, IdKey)>,
}

impl Covered {
    fn add(&mut self, id: Value, key: IdKey) {
        if self.keys.insert(key.clone()) {
            self.order.push((id, key));
        }
    }

    pub(super) fn has(&self, id: &Value, entry: usize) -> bool {
        self.keys.contains(&key(id, entry))
    }
}

/// The ids the marker covers; `None` without a readable marker. A marker from before ids were
/// recorded covers the entries created up to its `completedAt` (all of them when it has none).
pub(super) fn ids_covered_by_marker(
    source_path: &str,
    entries: &[Value],
) -> Result<Option<Covered>, AppError> {
    let Ok(marker) = read_json(&node_files::join(source_path, MIGRATION_MARKER)) else {
        return Ok(None);
    };
    let of = |name: &str| marker.get(name).cloned().unwrap_or(Value::Undefined);
    let mut covered = Covered::default();
    if let Value::Array(handled) = &of("handledIds") {
        for id in handled {
            if let Value::String(text) = id {
                covered.add(id.clone(), IdKey::Text(text.clone()));
            }
        }
        return Ok(Some(covered));
    }
    let completed_at = of("completedAt");
    let marked_at = match &completed_at {
        Value::String(_) => date_parse(&completed_at)?,
        _ => f64::NAN,
    };
    let mut kept = Vec::new();
    for (place, entry) in entries.iter().enumerate() {
        let created = date_parse(&member(entry, "createdAt")?)?;
        // `!(created > markedAt)`: a time that is none passes.
        if created.partial_cmp(&marked_at) != Some(std::cmp::Ordering::Greater) {
            kept.push(place);
        }
    }
    for place in kept {
        if let Some(entry) = entries.get(place) {
            let id = member(entry, "id")?;
            let key = key(&id, place);
            covered.add(id, key);
        }
    }
    Ok(Some(covered))
}

/// The ids of the progress file, when it can be read.
pub(super) fn read_migrated_ids(source_path: &str) -> IdSet {
    let mut ids = IdSet::default();
    let Ok(progress) = read_json(&node_files::join(source_path, MIGRATION_PROGRESS)) else {
        return ids;
    };
    if let Some(Value::Array(migrated)) = progress.get("migratedIds") {
        for id in migrated {
            if matches!(id, Value::String(_)) {
                ids.add(id, 0);
            }
        }
    }
    ids
}

/// `writeFileSync` to `<path>.tmp`, then a rename over `path`.
fn replace(path: &str, value: &Value, indent: Option<&str>) -> Result<(), AppError> {
    let text = match indent {
        Some(indent) => json::stringify_pretty(value, indent),
        None => json::stringify(value),
    }
    .map_err(js_thrown)?;
    let tmp = format!("{path}.tmp");
    node_files::write(&tmp, &text).map_err(node_files::fs_error)?;
    node_files::rename(&tmp, path).map_err(node_files::fs_error)
}

pub(super) fn write_migrated_ids(source_path: &str, ids: &IdSet) {
    let path = node_files::join(source_path, MIGRATION_PROGRESS);
    let mut progress = Object::new();
    progress.insert("migratedIds", Value::Array(ids.values.clone()));
    if let Err(error) = replace(&path, &Value::Object(progress), None) {
        log!(
            Warn,
            "[MemoryMigrator] Failed to record migration progress",
            "error" => error.message.as_str()
        );
    }
}

/// What the marker records.
pub(super) struct Marker<'a> {
    pub entries_migrated: f64,
    pub entries_failed: f64,
    pub source_system: &'a str,
    pub version: f64,
    /// Stored now or by an earlier run, or left out by `maxEntries`.
    pub handled_ids: &'a [Value],
}

pub(super) fn write_marker_file(source_path: &str, marker: &Marker<'_>) {
    let path = node_files::join(source_path, MIGRATION_MARKER);
    let written = date::to_iso_string(date::time_clip(sb_rt::date_now()))
        .ok_or_else(|| AppError {
            name: "RangeError".to_owned(),
            ..AppError::new("Invalid time value")
        })
        .and_then(|completed_at| {
            let mut data = Object::new();
            data.insert("completedAt", completed_at.as_str());
            data.insert("entriesMigrated", Value::Number(marker.entries_migrated));
            data.insert("entriesFailed", Value::Number(marker.entries_failed));
            data.insert("sourceSystem", marker.source_system);
            data.insert("version", Value::Number(marker.version));
            data.insert("handledIds", Value::Array(marker.handled_ids.to_vec()));
            replace(&path, &Value::Object(data), Some("  "))
        });
    match written {
        Ok(()) => log!(
            Info,
            "[MemoryMigrator] Migration marker written",
            "markerPath" => path.as_str()
        ),
        Err(error) => log!(
            Warn,
            "[MemoryMigrator] Failed to write migration marker",
            "error" => error.message.as_str()
        ),
    }
}
