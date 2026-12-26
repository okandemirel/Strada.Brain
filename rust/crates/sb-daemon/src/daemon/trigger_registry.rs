//! `daemon/trigger-registry.ts`: the registered triggers, in the order they came.

use std::cell::RefCell;
use std::rc::Rc;

use sb_contracts::daemon::daemon_types::{ITrigger, TriggerState};

use super::error::DaemonError;

#[derive(Default)]
pub struct TriggerRegistry {
    triggers: RefCell<Vec<(String, Rc<dyn ITrigger>)>>,
}

impl TriggerRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, trigger: Rc<dyn ITrigger>) -> Result<(), DaemonError> {
        let name = trigger.metadata().name;
        if self.get_by_name(&name).is_some() {
            return Err(DaemonError::AlreadyRegistered(name));
        }
        self.triggers.borrow_mut().push((name, trigger));
        Ok(())
    }

    pub fn get_by_name(&self, name: &str) -> Option<Rc<dyn ITrigger>> {
        let triggers = self.triggers.borrow();
        let found = triggers.iter().find(|(known, _)| known == name);
        found.map(|(_, trigger)| Rc::clone(trigger))
    }

    pub fn get_all(&self) -> Vec<Rc<dyn ITrigger>> {
        let triggers = self.triggers.borrow();
        triggers.iter().map(|(_, t)| Rc::clone(t)).collect()
    }

    /// All but the disabled ones.
    pub fn get_active(&self) -> Vec<Rc<dyn ITrigger>> {
        let mut active = self.get_all();
        active.retain(|t| t.get_state() != TriggerState::Disabled);
        active
    }

    pub fn count(&self) -> usize {
        self.triggers.borrow().len()
    }
}
