//! `daemon/triggers/cron-trigger.ts`: fires once for each occurrence that fell since the
//! previous look, never twice in one minute.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_contracts::AppError;
use sb_contracts::daemon::daemon_types::{
    ITrigger, TriggerMetadata, TriggerState, TriggerStateStore,
};
use sb_js::number::{number_to_string, to_number};
use sb_rt::date_now;

use super::trigger_utils::{CATCH_UP_WINDOW_MS, floor_to_minute, is_occurrence_due};
use crate::croner::{Cron, CronError};

pub fn cron_thrown(error: CronError) -> AppError {
    let mut thrown = AppError::new(error.message);
    thrown.name = error.name.to_owned();
    thrown
}

pub struct CronTrigger {
    metadata: TriggerMetadata,
    cron: Cron,
    last_fired: Cell<Option<f64>>,
    /// The last time it was asked, from its construction on, so a missed occurrence shows.
    last_checked: Cell<f64>,
    /// `last_checked` before the look that made the last fire due.
    checked_before_last_look: Cell<f64>,
    state_store: RefCell<Option<Rc<dyn TriggerStateStore>>>,
}

impl CronTrigger {
    pub fn new(
        metadata: TriggerMetadata,
        cron_expression: &str,
        timezone: Option<&str>,
    ) -> Result<Self, AppError> {
        let constructed = date_now();
        // `timezone ?? Intl.DateTimeFormat().resolvedOptions().timeZone`
        let timezone = timezone.or(sb_js::date::system_zone().0);
        let cron = Cron::new(cron_expression, timezone).map_err(cron_thrown)?;
        Ok(CronTrigger {
            metadata,
            cron,
            last_fired: Cell::new(None),
            last_checked: Cell::new(constructed),
            checked_before_last_look: Cell::new(constructed),
            state_store: RefCell::new(None),
        })
    }

    fn set_last_checked(&self, at: f64) -> Result<(), AppError> {
        self.last_checked.set(at);
        let store = self.state_store.borrow().clone();
        match store {
            Some(store) => store.set("lastChecked", &number_to_string(at)),
            None => Ok(()),
        }
    }
}

impl ITrigger for CronTrigger {
    fn metadata(&self) -> TriggerMetadata {
        self.metadata.clone()
    }

    fn should_fire(&self, now: f64) -> Result<bool, AppError> {
        if self
            .last_fired
            .get()
            .is_some_and(|at| floor_to_minute(at) == floor_to_minute(now))
        {
            return Ok(false);
        }
        // Every look advances `last_checked`, one that matched too, so that an occurrence is
        // due exactly once.
        let since = self.last_checked.get();
        self.checked_before_last_look.set(since);
        self.set_last_checked(now)?;
        is_occurrence_due(&self.cron, since, now, CATCH_UP_WINDOW_MS).map_err(cron_thrown)
    }

    fn on_submit_failed(&self, _now: f64) -> Result<(), AppError> {
        self.set_last_checked(self.checked_before_last_look.get())?;
        self.last_fired.set(None);
        Ok(())
    }

    fn attach_state_store(&self, store: Rc<dyn TriggerStateStore>) -> Result<(), AppError> {
        *self.state_store.borrow_mut() = Some(Rc::clone(&store));
        let saved = store.get("lastChecked")?;
        let saved = saved.map_or(f64::NAN, |text| to_number(&text));
        if saved.is_finite() && saved > 0.0 && saved < self.last_checked.get() {
            // `new Date(saved)` holds a whole number of milliseconds.
            let saved = sb_js::date::time_clip(saved);
            self.last_checked.set(saved);
            self.checked_before_last_look.set(saved);
        }
        Ok(())
    }

    fn on_fired(&self, now: f64) -> Result<(), AppError> {
        self.last_fired.set(Some(now));
        Ok(())
    }

    fn get_next_run(&self) -> Result<Option<f64>, AppError> {
        self.cron.next_run(date_now()).map_err(cron_thrown)
    }

    fn get_state(&self) -> TriggerState {
        TriggerState::Active
    }
}
