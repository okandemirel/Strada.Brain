//! `evictIfNeeded`.

use std::collections::HashSet;

use sb_js::json::{Object, Value};
use sb_js::sort_by;

use super::FileMemoryManager;
use super::entry::{content_of, get, id_of};
use crate::memory::text_index::extract_terms;
use crate::memory::unified::agentdb_retrieval::slice_to;
use crate::memory::unified::agentdb_sqlite::{numeric, truthy};

/// `getImportanceValue`, which gives `undefined` for a level that is none.
fn importance_value(importance: &Value) -> f64 {
    let text = importance.as_str().map(|s| s.to_string_lossy());
    match text.as_deref() {
        Some("low") => 1.0,
        Some("medium") => 2.0,
        Some("high") => 3.0,
        Some("critical") => 4.0,
        _ => f64::NAN,
    }
}

struct Candidate {
    place: usize,
    live: f64,
    importance: f64,
    last_access: f64,
}

impl FileMemoryManager {
    /// Drops what goes first: archived entries, then the less important, then the least
    /// recently used.
    pub(super) fn evict_if_needed(&self) {
        let mut entries = self.0.entries.borrow_mut();
        let overflow = entries.len() as f64 - self.0.max_entries;
        if overflow <= 0.0 {
            return;
        }
        let mut access = self.0.access.borrow_mut();
        let mut candidates: Vec<Candidate> = entries
            .iter()
            .enumerate()
            .map(|(place, entry)| Candidate {
                place,
                live: if truthy(&get(entry, "archived")) {
                    0.0
                } else {
                    1.0
                },
                importance: importance_value(&get(entry, "importance")),
                last_access: access
                    .get(&id_of(entry))
                    .copied()
                    .unwrap_or_else(|| numeric(&get(entry, "createdAt"))),
            })
            .collect();
        sort_by(&mut candidates, |a, b| {
            let archived = a.live - b.live;
            if archived != 0.0 {
                return archived;
            }
            let importance = a.importance - b.importance;
            if importance != 0.0 {
                return importance;
            }
            a.last_access - b.last_access
        });
        let victims: Vec<Object> = slice_to(candidates, Some(overflow))
            .iter()
            .filter_map(|c| entries.get(c.place).cloned())
            .collect();
        let ids: HashSet<String> = victims.iter().map(id_of).collect();
        entries.retain(|entry| !ids.contains(&id_of(entry)));
        let mut index = self.0.index.borrow_mut();
        for victim in &victims {
            index.remove_document(&extract_terms(&content_of(victim).to_string_lossy()));
            access.delete(&id_of(victim));
        }
    }
}
