//! Who hears that a seat was benched for a refused key.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_js::JsString;
use sb_log::{Meta, get_logger_safe};

use super::ProviderHealthRegistry;

#[derive(Clone, Debug, PartialEq)]
pub struct CredentialBenchEvent {
    /// The seat, by the name the chain knows it under.
    pub provider: String,
    /// The refusal, first line, secrets masked.
    pub reason: JsString,
    pub benched_for_ms: f64,
    /// `Some(Some(seat))` takes the work over, `Some(None)` nobody does, `None` cannot be told.
    pub continuing_on: Option<Option<String>>,
}

pub type CredentialBenchListener = Rc<dyn Fn(&CredentialBenchEvent) -> Result<(), AppError>>;

#[derive(Default)]
pub(super) struct Listeners {
    list: RefCell<Vec<(u64, CredentialBenchListener)>>,
    next: Cell<u64>,
}

/// `String(error)`.
fn thrown_text(error: &AppError) -> String {
    match (error.name.as_str(), error.message.as_str()) {
        ("", message) => message.to_owned(),
        (name, "") => name.to_owned(),
        (name, message) => format!("{name}: {message}"),
    }
}

impl ProviderHealthRegistry {
    /// Hear every seat benched for a refused key. Returns the unsubscribe.
    pub fn on_credential_bench(&self, listener: CredentialBenchListener) -> Box<dyn Fn()> {
        let listeners = &self.0.listeners;
        let known = listeners
            .list
            .borrow()
            .iter()
            .find(|(_, have)| Rc::ptr_eq(have, &listener))
            .map(|(id, _)| *id);
        // A `Set`: the same listener is kept once.
        let id = known.unwrap_or_else(|| {
            let id = listeners.next.get() + 1;
            listeners.next.set(id);
            listeners.list.borrow_mut().push((id, listener.clone()));
            id
        });
        let registry = self.clone();
        Box::new(move || {
            let removed: Vec<_> = {
                let mut list = registry.0.listeners.list.borrow_mut();
                list.extract_if(.., |(have, l)| *have == id || Rc::ptr_eq(l, &listener))
                    .collect()
            };
            drop(removed);
        })
    }

    /// A listener that fails never stops the chain from failing over.
    pub(super) fn announce_credential_bench(&self, event: &CredentialBenchEvent) {
        // By ascending id, so one added while this runs is heard too.
        let mut last = 0;
        loop {
            let next = self
                .0
                .listeners
                .list
                .borrow()
                .iter()
                .find(|(id, _)| *id > last)
                .cloned();
            let Some((id, listener)) = next else { break };
            last = id;
            if let Err(error) = listener(event) {
                let mut meta = Meta::new();
                meta.insert("error", thrown_text(&error));
                let _ = get_logger_safe().warn("A credential-bench listener threw", Some(meta));
            }
        }
    }
}
