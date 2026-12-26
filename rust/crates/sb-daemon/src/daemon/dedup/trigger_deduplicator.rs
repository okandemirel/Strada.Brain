//! `daemon/dedup/trigger-deduplicator.ts`: a trigger does not fire again within its cooldown,
//! and the same work is not fired twice within a window, whoever asks.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use sb_js::JsString;
use sb_js::number::js_max;
use sha2::{Digest, Sha256};

pub use sb_contracts::daemon::daemon_events::DeduplicationReason as SuppressionReason;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DedupStats {
    pub total_suppressed: u64,
    pub by_cooldown: u64,
    pub by_content_dupe: u64,
}

#[derive(Default)]
struct State {
    /// By trigger: when it fired, and its own cooldown, so that cleanup evicts each record on
    /// its window and not on the caller's.
    last_fired: HashMap<String, (f64, f64)>,
    /// Content hash to when it was fired.
    content_hashes: HashMap<[u8; 32], f64>,
    /// The content the last check hashed, so that recording the same content hashes it once.
    last_checked: Option<(JsString, [u8; 32])>,
}

pub struct TriggerDeduplicator {
    global_window_ms: f64,
    state: RefCell<State>,
    last_reason: Cell<Option<SuppressionReason>>,
    stats: Cell<DedupStats>,
}

impl Default for TriggerDeduplicator {
    fn default() -> Self {
        Self::new(300_000.0)
    }
}

fn hash_content(content: &JsString) -> [u8; 32] {
    // A lone surrogate hashes as U+FFFD, as `update(string)` encodes it.
    Sha256::digest(content.to_string_lossy().as_bytes()).into()
}

impl TriggerDeduplicator {
    pub fn new(global_window_ms: f64) -> Self {
        TriggerDeduplicator {
            global_window_ms,
            state: RefCell::default(),
            last_reason: Cell::new(None),
            stats: Cell::default(),
        }
    }

    pub fn should_suppress(
        &self,
        trigger_name: &str,
        action_content: &JsString,
        now: f64,
        cooldown_ms: f64,
    ) -> bool {
        self.cleanup(now, cooldown_ms);
        self.last_reason.set(None);
        let mut state = self.state.borrow_mut();

        if cooldown_ms > 0.0 {
            let last = state.last_fired.get(trigger_name);
            if last.is_some_and(|(ts, _)| now - ts < cooldown_ms) {
                return self.suppressed(SuppressionReason::Cooldown);
            }
        }

        if self.global_window_ms > 0.0 {
            let hash = hash_content(action_content);
            state.last_checked = Some((action_content.clone(), hash));
            let last = state.content_hashes.get(&hash);
            if last.is_some_and(|ts| now - ts < self.global_window_ms) {
                return self.suppressed(SuppressionReason::ContentDuplicate);
            }
        }
        false
    }

    fn suppressed(&self, reason: SuppressionReason) -> bool {
        self.last_reason.set(Some(reason));
        let mut stats = self.stats.get();
        stats.total_suppressed += 1;
        match reason {
            SuppressionReason::Cooldown => stats.by_cooldown += 1,
            SuppressionReason::ContentDuplicate => stats.by_content_dupe += 1,
        }
        self.stats.set(stats);
        true
    }

    pub fn record_fired(
        &self,
        trigger_name: &str,
        action_content: &JsString,
        now: f64,
        cooldown_ms: f64,
    ) {
        let mut state = self.state.borrow_mut();
        state
            .last_fired
            .insert(trigger_name.to_owned(), (now, cooldown_ms));
        let hash = match state.last_checked.take() {
            Some((content, hash)) if content == *action_content => hash,
            _ => hash_content(action_content),
        };
        state.content_hashes.insert(hash, now);
    }

    pub fn get_suppression_reason(&self) -> Option<SuppressionReason> {
        self.last_reason.get()
    }

    pub fn get_stats(&self) -> DedupStats {
        self.stats.get()
    }

    fn cleanup(&self, now: f64, cooldown_ms: f64) {
        let max_window = js_max(self.global_window_ms, cooldown_ms);
        if max_window <= 0.0 {
            return;
        }
        let content_window = if self.global_window_ms > 0.0 {
            self.global_window_ms
        } else {
            max_window
        };
        let mut state = self.state.borrow_mut();
        state.last_fired.retain(|_, (ts, own)| {
            let expired = now - *ts >= js_max(max_window, *own);
            !expired
        });
        state.content_hashes.retain(|_, ts| {
            let expired = now - *ts >= content_window;
            !expired
        });
    }
}
