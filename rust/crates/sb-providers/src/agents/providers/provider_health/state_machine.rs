//! How an entry changes: the one place it does, and the generic ladder.

use std::cell::RefCell;

use sb_js::JsString;
use sb_js::json::{Object, Value};
use sb_rt::date_now;

use super::{ProviderHealthRegistry, policy};
use crate::agents::providers::js_value::{
    greater, is_nullish, max, min, plus_one, prop, strict_equals, to_number, to_text,
};

const FAILURE_LOG_LIMIT: usize = 500;

thread_local! {
    /// Every failure this process has recorded, newest last.
    static FAILURE_LOG: RefCell<Vec<(f64, String)>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuccessKind {
    Real,
    /// A probe: it downgrades the severity and does not fully reset.
    Probe,
}

/// An entry literal, in the original's key order.
pub(super) fn entry(
    status: &str,
    failures: Value,
    last_failure_at: Value,
    last_error: Value,
    cooldown_until: Value,
) -> Value {
    let mut entry = Object::new();
    entry.insert("status", status);
    entry.insert("consecutiveFailures", failures);
    entry.insert("lastFailureAt", last_failure_at);
    entry.insert("lastError", last_error);
    entry.insert("cooldownUntil", cooldown_until);
    Value::Object(entry)
}

/// `error.slice(0, 200)`.
pub(super) fn kept_error(error: &str) -> Value {
    Value::String(JsString::from(error).slice(0, Some(200)))
}

/// `{ ...entry, key: value }`.
pub(super) fn with(entry: &Value, key: &str, value: Value) -> Value {
    let mut copy = entry.as_object().cloned().unwrap_or_default();
    copy.insert(key, value);
    Value::Object(copy)
}

impl ProviderHealthRegistry {
    /// How many provider failures were recorded at or after `since`, by any registry.
    pub fn failures_since(since: f64) -> usize {
        FAILURE_LOG.with_borrow(|log| log.iter().filter(|(at, _)| *at >= since).count())
    }

    /// For tests: forget the failure log.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn clear_failure_log() {
        FAILURE_LOG.with_borrow_mut(Vec::clear);
    }

    pub(super) fn entry_of(&self, normalized: &str) -> Option<Value> {
        self.0.state.borrow().entries.get(normalized).cloned()
    }

    /// The one place an entry changes, and therefore the one that persists it.
    pub(super) fn set_entry(&self, normalized: &str, entry: Value) {
        let previous = self.entry_of(normalized);
        let identity = {
            let own = prop(Some(&entry), "identity");
            let kept = if is_nullish(&own) {
                prop(previous.as_ref(), "identity")
            } else {
                own
            };
            if is_nullish(&kept) {
                self.0
                    .state
                    .borrow()
                    .seat_identities
                    .get(normalized)
                    .map_or(Value::Undefined, |s| Value::from(s.as_str()))
            } else {
                kept
            }
        };
        let stored = if identity == Value::Undefined {
            entry.clone()
        } else {
            with(&entry, "identity", identity)
        };
        self.0
            .state
            .borrow_mut()
            .entries
            .set(normalized.to_owned(), stored);
        // A log of when failures happened, which a later success does not erase.
        let before = prop(previous.as_ref(), "consecutiveFailures");
        let before = if is_nullish(&before) {
            Value::Number(0.0)
        } else {
            before
        };
        if greater(&prop(Some(&entry), "consecutiveFailures"), &before) {
            let at = date_now();
            FAILURE_LOG.with_borrow_mut(|log| {
                log.push((at, normalized.to_owned()));
                let over = log.len().saturating_sub(FAILURE_LOG_LIMIT);
                log.drain(..over);
            });
        }
        let changed = |key| !strict_equals(&prop(previous.as_ref(), key), &prop(Some(&entry), key));
        if changed("status") || changed("cooldownUntil") {
            self.persist_now();
        }
    }

    pub fn record_success(&self, provider_name: &str, kind: SuccessKind) {
        let normalized = self.norm(provider_name);
        let Some(existing) = self.entry_of(&normalized) else {
            return;
        };
        let existing = Some(&existing);
        if existing.is_some_and(|e| !crate::agents::providers::js_value::truthy(e))
            || strict_equals(&prop(existing, "consecutiveFailures"), &Value::Number(0.0))
        {
            return;
        }
        if kind == SuccessKind::Probe {
            // The down episodes stay: a probe is no proof of health.
            let failures = max(1.0, to_number(&prop(existing, "consecutiveFailures")) - 1.0);
            self.set_entry(
                &normalized,
                entry(
                    "degraded",
                    Value::Number(failures),
                    prop(existing, "lastFailureAt"),
                    prop(existing, "lastError"),
                    Value::Number(0.0),
                ),
            );
        } else {
            self.set_entry(
                &normalized,
                entry(
                    "healthy",
                    Value::Number(0.0),
                    prop(existing, "lastFailureAt"),
                    Value::from(""),
                    Value::Number(0.0),
                ),
            );
            self.0.state.borrow_mut().down_episodes.delete(&normalized);
        }
    }

    pub fn record_failure(&self, provider_name: &str, error: &str) {
        let normalized = self.norm(provider_name);
        let failures = self.next_failure_count(&normalized);
        let config = self.0.config;
        if to_number(&failures) >= config.down_threshold {
            self.mark_down(&normalized, config.down_cooldown_ms, error, true);
            return;
        }
        let now = date_now();
        let (status, cooldown) = if to_number(&failures) >= config.degraded_threshold {
            ("degraded", now + config.degraded_cooldown_ms)
        } else {
            ("healthy", 0.0)
        };
        let fresh = entry(
            status,
            failures,
            Value::Number(now),
            kept_error(error),
            Value::Number(cooldown),
        );
        let held = self.hold_active_bench(&normalized, fresh);
        self.set_entry(&normalized, held);
    }

    /// A later, shorter failure never shortens an active bench.
    pub(super) fn hold_active_bench(&self, normalized: &str, fresh: Value) -> Value {
        let Some(existing) = self.entry_of(normalized) else {
            return fresh;
        };
        let existing = Some(&existing);
        if to_text(&prop(existing, "status")) != "down"
            || !matches!(prop(existing, "status"), Value::String(_))
        {
            return fresh;
        }
        let until = max(date_now(), to_number(&prop(Some(&fresh), "cooldownUntil")));
        if to_number(&prop(existing, "cooldownUntil")) <= until {
            return fresh;
        }
        let held = with(&fresh, "status", Value::from("down"));
        let held = with(&held, "cooldownUntil", prop(existing, "cooldownUntil"));
        with(&held, "lastError", prop(existing, "lastError"))
    }

    /// A "down" bench with an escalating cooldown.
    pub(super) fn mark_down(&self, normalized: &str, base_ms: f64, error: &str, escalate: bool) {
        let now = date_now();
        let episodes = self
            .0
            .state
            .borrow()
            .down_episodes
            .get(normalized)
            .copied()
            .unwrap_or(0.0);
        let cooldown = if escalate {
            now + min(
                base_ms * 2f64.powf(episodes),
                policy::MAX_ADAPTIVE_COOLDOWN_MS,
            )
        } else {
            now + base_ms
        };
        // Before the write below, which persists.
        if escalate {
            self.0
                .state
                .borrow_mut()
                .down_episodes
                .set(normalized.to_owned(), episodes + 1.0);
        }
        let fresh = entry(
            "down",
            self.next_failure_count(normalized),
            Value::Number(now),
            kept_error(error),
            Value::Number(cooldown),
        );
        let held = self.hold_active_bench(normalized, fresh);
        self.set_entry(normalized, held);
    }

    pub(super) fn next_failure_count(&self, normalized: &str) -> Value {
        let count = prop(self.entry_of(normalized).as_ref(), "consecutiveFailures");
        if is_nullish(&count) {
            Value::Number(1.0)
        } else {
            plus_one(&count)
        }
    }
}
