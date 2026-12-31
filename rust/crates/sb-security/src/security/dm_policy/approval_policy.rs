//! `DMPolicy`: per session, whether the person has switched confirmation off.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_rt::date_now;

/// What a stored profile says about autonomous mode.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AutonomousPreferences {
    pub autonomous_mode: bool,
    pub autonomous_expires_at: Option<f64>,
}

#[derive(Debug, Default)]
struct State {
    /// Three states a key: no entry, off (`false`), on (`true`).
    sessions: HashMap<String, bool>,
    autonomous_expiry: HashMap<String, f64>,
}

#[derive(Debug, Default)]
pub struct DMPolicy {
    state: RefCell<State>,
}

fn session_key(user_id: &str, chat_id: &str) -> String {
    format!("{user_id}:{chat_id}")
}

impl State {
    /// The user's own key if it holds an entry, else the chat's if that one does.
    fn stored_key(&self, user_id: &str, chat_id: &str) -> String {
        let primary = session_key(user_id, chat_id);
        if !self.sessions.contains_key(&primary) && user_id != chat_id {
            let fallback = session_key(chat_id, chat_id);
            if self.sessions.contains_key(&fallback) {
                return fallback;
            }
        }
        primary
    }
}

impl DMPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    /// The keys that hold an entry, sorted: what a test reads of the private `sessionPrefs`.
    #[cfg(any(test, feature = "test-hooks"))]
    pub fn session_keys_for_tests(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.state.borrow().sessions.keys().cloned().collect();
        keys.sort();
        keys
    }

    pub fn init_from_profile(
        &self,
        chat_id: &str,
        preferences: AutonomousPreferences,
        user_id: Option<&str>,
    ) -> bool {
        let key = session_key(user_id.unwrap_or(chat_id), chat_id);
        let mut state = self.state.borrow_mut();
        if !preferences.autonomous_mode {
            state.sessions.insert(key.clone(), false);
            state.autonomous_expiry.remove(&key);
            return false;
        }
        // Set and already passed: nothing is enabled, and nothing is changed.
        if preferences
            .autonomous_expires_at
            .is_some_and(|at| at <= date_now())
        {
            return false;
        }
        state.sessions.insert(key.clone(), true);
        if let Some(at) = preferences.autonomous_expires_at {
            state.autonomous_expiry.insert(key, at);
        }
        true
    }

    pub fn is_autonomous_active(&self, chat_id: &str, user_id: Option<&str>) -> bool {
        let mut state = self.state.borrow_mut();
        let key = state.stored_key(user_id.unwrap_or(chat_id), chat_id);
        if state.sessions.get(&key) != Some(&true) {
            return false;
        }
        if state
            .autonomous_expiry
            .get(&key)
            .is_some_and(|&at| at <= date_now())
        {
            state.sessions.insert(key.clone(), false);
            state.autonomous_expiry.remove(&key);
            return false;
        }
        true
    }
}
