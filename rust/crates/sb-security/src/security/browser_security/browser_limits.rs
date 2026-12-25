//! The per-session rate limit and session slots of the browser (`browser-security.ts`).

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_log::logger::Logger;
use sb_log::{Meta, MetaValue, get_logger};
use sb_rt::{TimerHandle, date_now, set_interval};

use crate::Error;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LimitDecision {
    pub allowed: bool,
    pub retry_after_ms: Option<f64>,
}

type Sessions = Rc<RefCell<LinkedHashMap<String, Vec<f64>>>>;

pub struct BrowserRateLimiter {
    max_operations_per_minute: f64,
    sessions: Sessions,
    cleanup_interval: Option<TimerHandle>,
}

impl BrowserRateLimiter {
    /// `new BrowserRateLimiter(maxOperationsPerMinute = 60)`; it arms its cleanup timer, so it
    /// is made on the runtime.
    pub fn new(max_operations_per_minute: Option<f64>) -> Self {
        let sessions = Sessions::default();
        Self {
            max_operations_per_minute: max_operations_per_minute.unwrap_or(60.0),
            cleanup_interval: Some(start_cleanup_interval(sessions.clone())),
            sessions,
        }
    }

    /// Whether an operation is allowed for the session, and records it if so.
    pub fn check_limit(&self, session_id: &str) -> LimitDecision {
        let now = date_now();
        let one_minute_ago = now - 60_000.0;
        let mut sessions = self.sessions.borrow_mut();
        if !sessions.contains_key(session_id) {
            sessions.insert(session_id.to_owned(), Vec::new());
        }
        let Some(timestamps) = sessions.get_mut(session_id) else {
            unreachable!("inserted above");
        };
        timestamps.retain(|&t| t > one_minute_ago);

        if timestamps.len() as f64 >= self.max_operations_per_minute {
            // With a limit of zero or less the list is empty and `oldest` is undefined.
            let oldest = timestamps.first().copied().unwrap_or(f64::NAN);
            let retry = oldest + 60_000.0 - now;
            let retry = if retry.is_nan() {
                retry
            } else {
                retry.max(1000.0)
            };
            return LimitDecision {
                allowed: false,
                retry_after_ms: Some(retry),
            };
        }
        timestamps.push(now);
        LimitDecision {
            allowed: true,
            retry_after_ms: None,
        }
    }

    pub fn get_operation_count(&self, session_id: &str) -> usize {
        let one_minute_ago = date_now() - 60_000.0;
        self.sessions
            .borrow()
            .get(session_id)
            .map_or(0, |all| all.iter().filter(|&&t| t > one_minute_ago).count())
    }

    pub fn reset_session(&self, session_id: &str) {
        self.sessions.borrow_mut().remove(session_id);
    }

    pub fn dispose(&mut self) {
        if let Some(interval) = self.cleanup_interval.take() {
            interval.clear();
        }
        self.sessions.borrow_mut().clear();
    }
}

/// Empties sessions every 5 minutes.
fn start_cleanup_interval(sessions: Sessions) -> TimerHandle {
    let timer = set_interval(300_000.0, move || {
        let one_hour_ago = date_now() - 3_600_000.0;
        let mut sessions = sessions.borrow_mut();
        let ids: Vec<String> = sessions.keys().cloned().collect();
        for id in ids {
            let Some(timestamps) = sessions.get_mut(&id) else {
                continue;
            };
            timestamps.retain(|&t| t > one_hour_ago);
            if timestamps.is_empty() {
                sessions.remove(&id);
            }
        }
    });
    timer.unref();
    timer
}

pub struct BrowserSessionManager {
    max_concurrent_sessions: f64,
    active_sessions: LinkedHashSet<String>,
    logger: &'static Logger,
}

impl BrowserSessionManager {
    /// `new BrowserSessionManager(maxConcurrentSessions = 5)`.
    pub fn new(max_concurrent_sessions: Option<f64>) -> Result<Self, Error> {
        Ok(Self {
            max_concurrent_sessions: max_concurrent_sessions.unwrap_or(5.0),
            active_sessions: LinkedHashSet::new(),
            logger: get_logger()?,
        })
    }

    /// Tries to take a session slot.
    pub fn acquire_session(&mut self, session_id: &str) -> Result<bool, Error> {
        if self.active_sessions.contains(session_id) {
            return Ok(true);
        }
        let size = self.active_sessions.len() as f64;
        if size >= self.max_concurrent_sessions {
            let meta: Meta = [
                ("max", MetaValue::from(self.max_concurrent_sessions)),
                ("current", MetaValue::from(size)),
            ]
            .into_iter()
            .collect();
            self.logger
                .warn("Max concurrent browser sessions reached", Some(meta))?;
            return Ok(false);
        }
        self.active_sessions.insert(session_id.to_owned());
        Ok(true)
    }

    pub fn release_session(&mut self, session_id: &str) {
        self.active_sessions.remove(session_id);
    }

    pub fn is_active(&self, session_id: &str) -> bool {
        self.active_sessions.contains(session_id)
    }

    pub fn get_active_count(&self) -> usize {
        self.active_sessions.len()
    }
}
