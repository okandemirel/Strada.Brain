//! `SessionManager`: the sessions of each user, and their expiry.

use std::cell::RefCell;
use std::rc::Rc;

use hashlink::{LinkedHashMap, LinkedHashSet};
use sb_log::{Logger, Meta, MetaValue, get_logger};

use super::config::{AuthConfig, AuthConfigPatch, resolve_auth_config};
use super::hex;
use super::rbac::User;
use crate::Error;
use crate::security::entropy::{now, random_bytes};

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub user_id: String,
    pub token: String,
    pub refresh_token: String,
    pub created_at: f64,
    pub expires_at: f64,
    pub refresh_expires_at: f64,
    pub last_activity_at: f64,
    pub ip_address: String,
    pub user_agent: String,
    pub is_valid: bool,
}

/// A session as its callers hold it: the manager changes it under their hands.
pub type SessionHandle = Rc<RefCell<Session>>;

/// What `validateSession` answers.
#[derive(Clone, Debug)]
pub struct Validation {
    pub valid: bool,
    pub session: Option<SessionHandle>,
    pub error: Option<&'static str>,
}

fn invalid(error: &'static str) -> Validation {
    Validation {
        valid: false,
        session: None,
        error: Some(error),
    }
}

pub struct SessionManager {
    sessions: LinkedHashMap<String, SessionHandle>,
    user_sessions: LinkedHashMap<String, LinkedHashSet<String>>,
    config: AuthConfig,
    logger: &'static Logger,
}

impl SessionManager {
    pub fn new(config: AuthConfigPatch) -> Result<Self, Error> {
        let logger = get_logger()?;
        Ok(Self {
            sessions: LinkedHashMap::new(),
            user_sessions: LinkedHashMap::new(),
            config: resolve_auth_config(&config),
            logger,
        })
    }

    /// Create a new session.
    pub fn create_session(
        &mut self,
        user: &User,
        token: &str,
        refresh_token: &str,
        ip_address: &str,
        user_agent: &str,
    ) -> Result<SessionHandle, Error> {
        let now = now();
        let id = hex(&random_bytes(16)?);
        let session = Rc::new(RefCell::new(Session {
            id: id.clone(),
            user_id: user.id.clone(),
            token: token.to_owned(),
            refresh_token: refresh_token.to_owned(),
            created_at: now,
            expires_at: now + self.config.session_timeout,
            refresh_expires_at: now + self.config.jwt_refresh_expires_in * 1000.0,
            last_activity_at: now,
            ip_address: ip_address.to_owned(),
            user_agent: user_agent.to_owned(),
            is_valid: true,
        }));

        self.sessions.replace(id.clone(), Rc::clone(&session));

        if !self.user_sessions.contains_key(&user.id) {
            self.user_sessions
                .insert(user.id.clone(), LinkedHashSet::new());
        }
        if let Some(ids) = self.user_sessions.get_mut(&user.id)
            && !ids.contains(&id)
        {
            ids.insert(id.clone());
        }

        self.log(
            "Session created",
            [
                ("sessionId", id.as_str()),
                ("userId", user.id.as_str()),
                ("ipAddress", ip_address),
            ],
        );

        Ok(session)
    }

    fn log<const N: usize>(&self, message: &str, meta: [(&str, &str); N]) {
        let meta: Meta = meta
            .into_iter()
            .map(|(key, value)| (key, MetaValue::from(value)))
            .collect();
        // A transport that fails to take the line fails nothing here.
        let _ = self.logger.info(message, Some(meta));
    }

    /// Get session by ID.
    pub fn get_session(&self, session_id: &str) -> Option<SessionHandle> {
        self.sessions.get(session_id).cloned()
    }

    /// Validate and update session activity.
    pub fn validate_session(&mut self, session_id: &str) -> Validation {
        let Some(session) = self.get_session(session_id) else {
            return invalid("Session not found");
        };

        if !session.borrow().is_valid {
            return invalid("Session invalidated");
        }

        let now = now();

        if now > session.borrow().expires_at {
            self.invalidate_session(session_id);
            return invalid("Session expired");
        }

        {
            let mut session = session.borrow_mut();
            session.last_activity_at = now;
            session.expires_at = now + self.config.session_timeout;
        }

        Validation {
            valid: true,
            session: Some(session),
            error: None,
        }
    }

    fn forget_for_user(&mut self, user_id: &str, session_id: &str) {
        if let Some(ids) = self.user_sessions.get_mut(user_id) {
            ids.remove(session_id);
            if ids.is_empty() {
                self.user_sessions.remove(user_id);
            }
        }
    }

    /// Invalidate a session.
    pub fn invalidate_session(&mut self, session_id: &str) {
        let Some(session) = self.get_session(session_id) else {
            return;
        };
        session.borrow_mut().is_valid = false;
        let user_id = session.borrow().user_id.clone();
        self.forget_for_user(&user_id, session_id);
        self.sessions.remove(session_id);
        self.log(
            "Session invalidated",
            [("sessionId", session_id), ("userId", user_id.as_str())],
        );
    }

    fn ids_of(&self, user_id: &str) -> Option<Vec<String>> {
        self.user_sessions
            .get(user_id)
            .map(|ids| ids.iter().cloned().collect())
    }

    /// Invalidate all sessions for a user.
    pub fn invalidate_user_sessions(&mut self, user_id: &str) -> usize {
        let Some(ids) = self.ids_of(user_id) else {
            return 0;
        };

        let mut count = 0;
        for session_id in ids {
            self.invalidate_session(&session_id);
            count += 1;
        }

        self.user_sessions.remove(user_id);
        count
    }

    /// Clean up expired sessions.
    pub fn cleanup_expired_sessions(&mut self) -> usize {
        let now = now();
        let gone: Vec<(String, String)> = self
            .sessions
            .iter()
            .filter_map(|(id, session)| {
                let session = session.borrow();
                (now > session.expires_at || !session.is_valid)
                    .then(|| (id.clone(), session.user_id.clone()))
            })
            .collect();

        for (session_id, user_id) in &gone {
            self.sessions.remove(session_id);
            self.forget_for_user(user_id, session_id);
        }

        gone.len()
    }

    /// Get active sessions for a user.
    pub fn get_user_sessions(&self, user_id: &str) -> Vec<SessionHandle> {
        self.ids_of(user_id)
            .unwrap_or_default()
            .iter()
            .filter_map(|id| self.get_session(id))
            .filter(|s| s.borrow().is_valid)
            .collect()
    }
}
