//! Providers whose thinking is suppressed after a reasoning timeout.

use sb_js::json::Value;

use super::ProviderHealthRegistry;
use crate::agents::providers::js_value::{is_nullish, plus_one, to_number};

const THINKING_RE_ENABLE_THRESHOLD: f64 = 3.0;

fn set_counter(counters: &mut Vec<(Value, Value)>, key: Value, count: Value) {
    match counters.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = count,
        None => counters.push((key, count)),
    }
}

impl ProviderHealthRegistry {
    pub fn disable_thinking(&self, provider_name: &str) {
        let key = Value::from(self.norm(provider_name).as_str());
        let mut state = self.0.state.borrow_mut();
        if !state.thinking_disabled.contains(&key) {
            state.thinking_disabled.push(key.clone());
        }
        set_counter(
            &mut state.thinking_re_enable_counters,
            key,
            Value::Number(0.0),
        );
    }

    pub fn is_thinking_disabled(&self, provider_name: &str) -> bool {
        let key = Value::from(self.norm(provider_name).as_str());
        self.0.state.borrow().thinking_disabled.contains(&key)
    }

    pub fn enable_thinking(&self, provider_name: &str) {
        let key = Value::from(self.norm(provider_name).as_str());
        let mut state = self.0.state.borrow_mut();
        state.thinking_disabled.retain(|k| *k != key);
        state.thinking_re_enable_counters.retain(|(k, _)| *k != key);
    }

    /// True once the consecutive successes reach the threshold of 3.
    pub fn record_thinking_success(&self, provider_name: &str) -> bool {
        let key = Value::from(self.norm(provider_name).as_str());
        let mut state = self.0.state.borrow_mut();
        let before = state
            .thinking_re_enable_counters
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
            .filter(|v| !is_nullish(v))
            .unwrap_or(Value::Number(0.0));
        let count = plus_one(&before);
        let reached = to_number(&count) >= THINKING_RE_ENABLE_THRESHOLD;
        set_counter(&mut state.thinking_re_enable_counters, key, count);
        reached
    }

    pub fn reset_thinking_success_counter(&self, provider_name: &str) {
        let key = Value::from(self.norm(provider_name).as_str());
        let mut state = self.0.state.borrow_mut();
        set_counter(
            &mut state.thinking_re_enable_counters,
            key,
            Value::Number(0.0),
        );
    }
}
