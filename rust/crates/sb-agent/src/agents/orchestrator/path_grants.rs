//! The absolute paths a person named in a channel message, per chat.

use std::cell::RefCell;
use std::rc::Rc;

use sb_security::security::user_authorized_paths::{
    AuthorizedStore, remember_user_authorized_paths,
};

use super::Orchestrator;

impl Orchestrator {
    pub(crate) fn user_authorized_paths_for(&self, chat_id: &str) -> Vec<String> {
        self.user_authorized_paths_snapshot(chat_id)
    }

    /// The store itself, so sub-agent orchestrators share one.
    pub fn authorization_store(&self) -> Rc<RefCell<AuthorizedStore>> {
        self.authorized_paths_by_chat.clone()
    }

    /// Records paths the user authorized for a chat: the channel wiring and delegation.
    pub fn seed_user_authorized_paths(&self, chat_id: &str, paths: &[String]) {
        remember_user_authorized_paths(
            &mut self.authorized_paths_by_chat.borrow_mut(),
            chat_id,
            paths,
        );
    }

    /// Paths this run may read on the user's authority.
    pub fn user_authorized_paths_snapshot(&self, chat_id: &str) -> Vec<String> {
        self.authorized_paths_by_chat
            .borrow()
            .get(chat_id)
            .map(|paths| paths.to_vec())
            .unwrap_or_default()
    }
}
