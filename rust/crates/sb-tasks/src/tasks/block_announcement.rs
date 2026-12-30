//! `tasks/block-announcement.ts`: holds the `task:blocked` announcements of a block-plus-notice
//! sequence so the channel hears it once.

use std::cell::RefCell;
use std::collections::HashMap;

use sb_contracts::AppError;
use sb_contracts::tasks::orchestrator_contract::ITaskManager;
use sb_js::JsString;

use crate::Error;

type Announce = Box<dyn Fn(&str, &JsString) -> Result<(), Error>>;

pub struct BlockAnnouncementHold {
    /// Per task in a scope: the text waiting to be announced (`None` = nothing yet).
    held: RefCell<HashMap<String, Option<JsString>>>,
    emit: Announce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnouncementKind {
    Block,
    Notice,
}

impl BlockAnnouncementHold {
    pub fn new(emit: impl Fn(&str, &JsString) -> Result<(), Error> + 'static) -> Self {
        Self {
            held: RefCell::default(),
            emit: Box::new(emit),
        }
    }

    /// Announce `text` now, or hold it when the task is inside a scope. A notice REPLACES the held
    /// text; a second, separate block flushes the held one first.
    pub fn announce(
        &self,
        task_id: &str,
        text: &JsString,
        kind: AnnouncementKind,
    ) -> Result<(), Error> {
        let held = self.held.borrow().get(task_id).cloned();
        let Some(waiting) = held else {
            return (self.emit)(task_id, text);
        };
        if let Some(waiting) = waiting.filter(|_| kind == AnnouncementKind::Block) {
            (self.emit)(task_id, &waiting)?;
        }
        self.held
            .borrow_mut()
            .insert(task_id.to_owned(), Some(text.clone()));
        Ok(())
    }

    /// Run synchronous `f`, then announce what it left held, once. Nested scopes defer to the
    /// outer one.
    pub fn once<T, E: From<Error>>(
        &self,
        task_id: &str,
        f: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        if self.held.borrow().contains_key(task_id) {
            return f();
        }
        self.held.borrow_mut().insert(task_id.to_owned(), None);
        let result = f();
        let waiting = self.held.borrow_mut().remove(task_id).flatten();
        if let Some(waiting) = waiting {
            // As a throw in `finally` does, this one replaces what `f` threw.
            (self.emit)(task_id, &waiting)?;
        }
        result
    }
}

/// Announce a block and the notices written with it once, on a manager that can; one that cannot
/// announces each write.
pub fn announce_blocked_once(
    manager: Option<&dyn ITaskManager>,
    task_id: &str,
    f: &mut dyn FnMut() -> Result<(), AppError>,
) -> Result<(), AppError> {
    match manager {
        Some(manager) => manager.announce_blocked_once(task_id, f),
        None => f(),
    }
}
