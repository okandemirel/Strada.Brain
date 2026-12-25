//! The helpers the ported test files share.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use sb_kernel::agent_core::control::*;

/// `toBeCloseTo` at its default precision.
#[track_caller]
pub fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 0.005,
        "{actual} is not close to {expected}"
    );
}

/// The `HealthCore` double of the test files; the counters are its spies.
#[derive(Default)]
pub struct FakeHealth {
    pub abort: bool,
    pub ask: bool,
    pub consecutive: f64,
    pub successes: Cell<u32>,
    pub failures: Cell<u32>,
}

impl HealthCore for FakeHealth {
    fn record_success(&self) {
        self.successes.set(self.successes.get() + 1);
    }
    fn record_failure(&self) {
        self.failures.set(self.failures.get() + 1);
    }
    fn should_abort(&self) -> bool {
        self.abort
    }
    fn should_ask_user(&self) -> bool {
        self.ask
    }
    fn backoff_ms(&self) -> f64 {
        1000.0
    }
    fn consecutive(&self) -> f64 {
        self.consecutive
    }
}

pub fn ledger_over(health: FakeHealth) -> Rc<dyn FailureLedger> {
    create_failure_ledger(Rc::new(health))
}

pub fn vin() -> VerdictInput {
    VerdictInput {
        task_cancel_reason: None,
        hard_timeout_blown: false,
        hard_timeout_scope: ScopeLevel::Task,
        resource_exhausted: None,
        task_inactivity_exceeded: false,
        last_step_failed: true,
        model_proposed_done: false,
        reflection_wants_extend: false,
        loop_detection_blocked: false,
    }
}

pub fn graceful(reason: CancelReason) -> RunVerdict {
    RunVerdict::Stop {
        reason,
        finalize: Finalize::Graceful,
    }
}

pub const HARD_TASK: CancelReason = CancelReason::HardTimeout {
    scope: ScopeLevel::Task,
};

pub const STALL_CALL: CancelReason = CancelReason::ProviderStall {
    scope: ScopeLevel::Call,
};

/// Everything a `Vec` of lines needs to be shared with closures.
pub type Seen = Rc<RefCell<Vec<String>>>;
