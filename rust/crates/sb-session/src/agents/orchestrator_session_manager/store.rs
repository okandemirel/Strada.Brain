//! The sessions in memory: creation, restore, eviction, trimming and cleanup.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_js::json::Value;
use sb_rt::{Task, Thrown, date_now, set_interval, start, uncaught};

use crate::SessionError;
use crate::agents::log::{self, field};
use crate::agents::message::Message;
use crate::agents::orchestrator_session_manager_trim::{TrimmableSession, trim_session_messages};

use super::{Session, SessionManager, SessionManagerDeps, SessionRef};

const MAX_SESSIONS: usize = 100;
const CLEANUP_EVERY_MS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;

/// One startup notice per process, not one per manager.
static PERSISTENCE_OFF_LOGGED: AtomicBool = AtomicBool::new(false);
/// Likewise one notice that session files already on disk are left unread.
pub(super) static IGNORED_FILES_LOGGED: AtomicBool = AtomicBool::new(false);

/// Forget the once-per-process notices.
#[cfg(any(test, feature = "test-hooks"))]
pub fn reset_session_persistence_notices() {
    PERSISTENCE_OFF_LOGGED.store(false, Ordering::Relaxed);
    IGNORED_FILES_LOGGED.store(false, Ordering::Relaxed);
}

/// The key `session.conversationScope ?? key` names, when it can name one.
fn goal_key<'a>(session: &'a Session, key: &'a str) -> Option<String> {
    match &session.conversation_scope {
        None | Some(Value::Null | Value::Undefined) => Some(key.to_owned()),
        Some(scope) => scope.as_str().map(sb_js::JsString::to_string_lossy),
    }
}

impl SessionManager {
    /// The directory session files live in; an empty string is none.
    pub(super) fn sessions_dir(&self) -> Option<&str> {
        self.deps.sessions_dir.as_deref().filter(|d| !d.is_empty())
    }

    /// Throws only what the cleanup of the session directory throws: its failure needs a logger.
    pub fn new(deps: SessionManagerDeps) -> Result<Rc<Self>, SessionError> {
        let manager = Rc::new(Self {
            sessions: RefCell::default(),
            session_locks: RefCell::default(),
            last_persist_time: RefCell::default(),
            pending_writes: RefCell::new(LinkedHashSet::new()),
            writes: RefCell::new(LinkedHashMap::new()),
            next_write: Cell::new(0),
            deps,
            cleanup_timer: RefCell::default(),
        });

        if let Some(dir) = manager.sessions_dir()
            && manager.deps.memory_manager.is_none()
            && !PERSISTENCE_OFF_LOGGED.load(Ordering::Relaxed)
        {
            // Without a process logger yet, a later manager announces it.
            let said = log::info(
                "Session persistence is off because memory is disabled; conversations are not saved to disk",
                [field("sessionsDir", dir)],
            );
            if said.is_ok() {
                PERSISTENCE_OFF_LOGGED.store(true, Ordering::Relaxed);
            }
        }

        // Clean up stale sessions on startup and every 6 hours. The timer holds the manager only
        // weakly, stops itself once the manager is gone and never keeps the process alive.
        manager.cleanup_stale_sessions()?;
        let weak = Rc::downgrade(&manager);
        let slot = Rc::new(RefCell::new(None::<sb_rt::TimerHandle>));
        let own = slot.clone();
        let timer = set_interval(CLEANUP_EVERY_MS, move || match weak.upgrade() {
            Some(manager) => {
                if let Err(error) = manager.cleanup_stale_sessions() {
                    uncaught(Thrown(error.to_string()));
                }
            }
            None => {
                if let Some(timer) = own.borrow().as_ref() {
                    timer.clear();
                }
            }
        });
        timer.unref();
        *slot.borrow_mut() = Some(timer.clone());
        *manager.cleanup_timer.borrow_mut() = Some(timer);
        Ok(manager)
    }

    /// Stop the periodic cleanup. Settles once every session write started so far has, so the
    /// caller can shut the memory down or remove the directory next.
    pub fn dispose(self: &Rc<Self>) -> Task<()> {
        if let Some(timer) = self.cleanup_timer.borrow_mut().take() {
            timer.clear();
        }
        let manager = self.clone();
        start(async move { manager.flush_pending_writes().await })
    }

    pub fn get_or_create_session(&self, chat_id: &str) -> Result<SessionRef, SessionError> {
        let held = self.sessions.borrow_mut().remove(chat_id);
        if let Some(session) = held {
            // Moved to the end for the LRU order.
            self.sessions
                .borrow_mut()
                .insert(chat_id.to_owned(), session.clone());
            return Ok(session);
        }

        // Try disk before a fresh session.
        if self.sessions_dir().is_some()
            && let Some(restored) = self.restore_session_from_disk(chat_id)
        {
            // A restored session takes a slot like any other.
            self.evict_for_capacity();
            let restored = Rc::new(RefCell::new(restored));
            self.sessions
                .borrow_mut()
                .insert(chat_id.to_owned(), restored.clone());
            return Ok(restored);
        }

        self.evict_for_capacity();
        let session = Rc::new(RefCell::new(Session {
            visible_messages: Some(Vec::new()),
            last_activity: date_now(),
            mixed_participants: Some(false),
            ..Session::default()
        }));
        self.sessions
            .borrow_mut()
            .insert(chat_id.to_owned(), session.clone());
        Ok(session)
    }

    /// Evict the least recently used session when at capacity. A locked chat is mid-run and is
    /// skipped; if every chat is locked the map briefly exceeds the cap.
    fn evict_for_capacity(&self) {
        let mut sessions = self.sessions.borrow_mut();
        if sessions.len() < MAX_SESSIONS {
            return;
        }
        let locks = self.session_locks.borrow();
        let Some(key) = sessions.keys().find(|k| !locks.contains_key(*k)).cloned() else {
            return;
        };
        if let Some(evicted) = sessions.remove(&key)
            && let Some(scope) = goal_key(&evicted.borrow(), &key)
        {
            self.deps.active_goal_trees.borrow_mut().remove(&scope);
        }
    }

    /// Trim at safe boundaries, keeping the run's task turn. Returns the removed messages.
    pub fn trim_session(
        &self,
        session: &SessionRef,
        max_messages: usize,
    ) -> Result<Vec<Message>, SessionError> {
        let session = &mut *session.borrow_mut();
        trim_session_messages(
            &mut TrimmableSession {
                messages: &mut session.messages,
                visible_messages: session.visible_messages.as_mut(),
            },
            max_messages,
        )
    }

    /// The session's visible transcript, made when it has none.
    pub(super) fn ensure_visible_messages(session: &mut Session) -> &mut Vec<Message> {
        session.visible_messages.get_or_insert_default()
    }

    /// Drop the sessions idle for longer than `max_age_ms` (default an hour), summarizing and
    /// persisting each. Returns their chat ids.
    pub fn cleanup_sessions(
        self: &Rc<Self>,
        max_age_ms: Option<f64>,
    ) -> Result<Vec<String>, SessionError> {
        let max_age_ms = max_age_ms.unwrap_or(3_600_000.0);
        let now = date_now();
        let mut expired = Vec::new();
        let held: Vec<(String, SessionRef)> = self
            .sessions
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        for (chat_id, session) in held {
            // A locked session is being processed now.
            if now - session.borrow().last_activity <= max_age_ms
                || session.borrow().last_activity.is_nan()
                || self.session_locks.borrow().contains_key(&chat_id)
            {
                continue;
            }

            // Session-end summary, not awaited; its failure is not fatal.
            let visible = self.get_visible_transcript(&session);
            if let Some(summarizer) = &self.deps.session_summarizer
                && visible.len() >= 2
            {
                let profile = match &session.borrow().profile_key {
                    None | Some(Value::Null | Value::Undefined) => chat_id.clone(),
                    Some(key) => {
                        super::js(crate::agents::message::interpolated(key))?.to_string_lossy()
                    }
                };
                start(
                    summarizer
                        .summarize_and_update_profile(profile, super::contract_messages(&visible)),
                );
            }
            // Persist before the session goes (forced).
            let last = visible.len().saturating_sub(10);
            let _ = self.persist_session_to_memory(
                &chat_id,
                visible.get(last..).unwrap_or_default(),
                true,
                Some(session.clone()),
                None,
            );
            self.last_persist_time.borrow_mut().remove(&chat_id);
            self.sessions.borrow_mut().remove(&chat_id);
            if let Some(scope) = goal_key(&session.borrow(), &chat_id) {
                self.deps.active_goal_trees.borrow_mut().remove(&scope);
            }
            expired.push(chat_id);
        }
        Ok(expired)
    }
}
