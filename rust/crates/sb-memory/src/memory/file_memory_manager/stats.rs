//! `getStats` and `getHealth`.

use sb_contracts::AppError;
use sb_contracts::memory::memory_interface::{IndexHealth, MemoryHealth, MemoryStats};
use sb_js::json::{self, Object, Value};

use super::FileMemoryManager;
use super::entry::get;
use crate::memory::js_values::template;
use crate::memory::unified::agentdb_sqlite::truthy;
use crate::memory::unified::memory_store::js_thrown;

/// `counts[key] = (counts[key] || 0) + 1` of a plain object, whose prototype has members.
fn count_into(counts: &mut Object, key: &str) {
    let inherited = match key {
        "constructor" => Some("Object"),
        "hasOwnProperty"
        | "isPrototypeOf"
        | "propertyIsEnumerable"
        | "toLocaleString"
        | "toString"
        | "valueOf"
        | "__defineGetter__"
        | "__defineSetter__"
        | "__lookupGetter__"
        | "__lookupSetter__" => Some(key),
        // Assigning a text to `__proto__` does nothing.
        "__proto__" => return,
        _ => None,
    };
    let next = match (counts.get(key), inherited) {
        (Some(Value::Number(n)), _) => Value::Number(n + 1.0),
        (Some(Value::String(text)), _) => {
            let mut text = text.clone();
            text.push_str("1");
            Value::String(text)
        }
        (None, Some(function)) => {
            Value::String(format!("function {function}() {{ [native code] }}1").into())
        }
        _ => Value::Number(1.0),
    };
    counts.insert(key, next);
}

impl FileMemoryManager {
    pub(super) fn stats(&self) -> Result<MemoryStats, AppError> {
        let entries = self.0.entries.borrow();
        let (mut conversations, mut notes, mut errors, mut archived) = (0.0, 0.0, 0.0, 0.0);
        let mut by_type = Object::new();
        let mut by_importance: Object = ["low", "medium", "high", "critical"]
            .into_iter()
            .map(|level| (level, Value::Number(0.0)))
            .collect();
        for entry in entries.iter() {
            let kind = get(entry, "type");
            count_into(&mut by_type, &template(&kind)?);
            count_into(&mut by_importance, &template(&get(entry, "importance"))?);
            match kind.as_str().map(|s| s.to_string_lossy()).as_deref() {
                Some("conversation") => conversations += 1.0,
                Some("note") => notes += 1.0,
                Some("error") => errors += 1.0,
                _ => {}
            }
            if truthy(&get(entry, "archived")) {
                archived += 1.0;
            }
        }
        let all = Value::Array(entries.iter().cloned().map(Value::Object).collect());
        let size = sb_js::len16(&json::stringify(&all).map_err(js_thrown)?);
        Ok(MemoryStats {
            total_entries: entries.len() as f64,
            entries_by_type: by_type,
            entries_by_importance: by_importance,
            conversation_count: conversations,
            note_count: notes,
            error_count: errors,
            archived_count: archived,
            has_analysis_cache: self.0.cached_analysis.borrow().is_some(),
            storage_size_bytes: size as f64,
            last_compacted_at: None,
            average_query_time_ms: 0.0,
        })
    }

    pub(super) fn health(&self) -> MemoryHealth {
        let count = self.0.entries.borrow().len() as f64;
        let mut issues = Vec::new();
        if count > self.0.max_entries * 0.9 {
            issues.push("Memory near capacity".into());
        }
        MemoryHealth {
            healthy: issues.is_empty(),
            issues,
            storage_usage_percent: count / self.0.max_entries,
            index_health: IndexHealth::Healthy,
        }
    }
}
