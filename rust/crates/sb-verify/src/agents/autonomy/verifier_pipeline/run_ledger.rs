//! What is kept of a run between verdicts: maps keyed `chatId:taskStartedAtMs`, the oldest key
//! dropped past 512.

use std::cell::RefCell;
use std::thread::LocalKey;

/// A JavaScript `Map` of run keys, in insertion order.
pub(crate) struct RunMap<T>(Vec<(String, T)>);

impl<T: Clone> RunMap<T> {
    pub(crate) const fn new() -> Self {
        Self(Vec::new())
    }

    pub(crate) fn get(&self, key: &str) -> Option<&T> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// `map.set(key, value)`, then the first key out if there are more than 512.
    pub(crate) fn set(&mut self, key: &str, value: T) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.0.push((key.to_owned(), value)),
        }
        if self.0.len() > 512 {
            self.0.remove(0);
        }
    }

    pub(crate) fn remove(&mut self, key: &str) -> Option<T> {
        let at = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(at).1)
    }

    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

pub(crate) type Counts = LocalKey<RefCell<RunMap<u32>>>;

/// One more ask for this run; the new count.
pub(crate) fn count_ask(counts: &'static Counts, key: &str) -> u32 {
    counts.with_borrow_mut(|counts| {
        let asked = counts.get(key).copied().unwrap_or(0) + 1;
        counts.set(key, asked);
        asked
    })
}

/// `` `${chatId}:${taskStartedAtMs}` ``.
pub(crate) fn run_key(chat_id: &str, task_started_at_ms: f64) -> String {
    format!(
        "{chat_id}:{}",
        sb_js::number::number_to_string(task_started_at_ms)
    )
}
