//! `agent-core/control/iteration-health-core-adapter.ts`: the health tracker as the ledger's
//! [`HealthCore`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::failure_ledger::HealthCore;
use crate::agents::iteration_health_tracker::{
    ASK_USER_CONSECUTIVE, ASK_USER_FAILURE_RATE, FailureAction, IterationHealthTracker,
    MIN_WINDOW_FOR_RATE, SLIDING_WINDOW_SIZE,
};

pub struct IterationHealthCoreAdapter {
    tracker: Rc<IterationHealthTracker>,
    provider: RefCell<String>,
    /// The delay of the latest failure, read before the tracker moved up its schedule.
    last_backoff_ms: Cell<f64>,
}

impl IterationHealthCoreAdapter {
    pub fn new(tracker: Rc<IterationHealthTracker>, provider: impl Into<String>) -> Self {
        Self {
            tracker,
            provider: RefCell::new(provider.into()),
            last_backoff_ms: Cell::new(0.0),
        }
    }

    /// The label of the tracker's later results.
    pub fn set_provider(&self, provider: impl Into<String>) {
        self.provider.replace(provider.into());
    }
}

impl HealthCore for IterationHealthCoreAdapter {
    fn record_success(&self) {
        self.tracker.record_success();
        self.last_backoff_ms.set(0.0);
    }

    fn record_failure(&self) {
        let action = self.tracker.record_failure(&self.provider.borrow());
        self.last_backoff_ms.set(match action {
            FailureAction::Abort { .. } => 0.0,
            FailureAction::Retry { backoff_ms } | FailureAction::AskUser { backoff_ms } => {
                backoff_ms
            }
        });
    }

    fn should_abort(&self) -> bool {
        self.tracker.should_abort()
    }

    fn should_ask_user(&self) -> bool {
        if self.tracker.get_consecutive_failures() >= ASK_USER_CONSECUTIVE {
            return true;
        }
        let window_filled =
            self.tracker.get_total_results().min(SLIDING_WINDOW_SIZE) >= MIN_WINDOW_FOR_RATE;
        window_filled && self.tracker.get_failure_rate() >= ASK_USER_FAILURE_RATE
    }

    fn backoff_ms(&self) -> f64 {
        self.last_backoff_ms.get()
    }

    fn consecutive(&self) -> f64 {
        self.tracker.get_consecutive_failures()
    }
}
